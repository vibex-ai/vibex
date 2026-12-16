//! Operator Access contracts: service principals, fine-grained scopes,
//! approval policy rules, durable event envelopes, audit records, and
//! unified tool descriptors + request/response DTOs.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent::{
    AgentGoalControlRequest, AgentSession, AgentTimelineDisplaySettings, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, FetchTimelineRequest, ForkAgentSessionRequest,
    MessageSubmissionState, RenameAgentSessionRequest, ResolveElicitationRequest,
    ResolvePermissionRequest, SendAgentMessageRequest,
};
use crate::agent_auth::{
    AgentAuthCallbackForwardRequest, AgentAuthCatalog, AgentAuthContext,
    AgentAuthenticationOperation,
};
use crate::agent_config::{
    AgentCatalogListResponse, AgentSnapshotEntry, AgentUpdateConfigRequest,
    CustomAgentCreateRequest,
};
use crate::agent_model_source::{AgentModelSourceDefault, AgentModelSourceRef};
use crate::automation_graph::{
    AutomationGraphCreateRequest, AutomationGraphListRequest, AutomationGraphUpdateRequest,
    AutomationRunCancelRequest, AutomationRunListRequest, AutomationRunStartRequest,
};
use crate::elicitation::{
    ElicitationAnswerValue, ElicitationRequest, ElicitationResolution, ElicitationResolutionAction,
};
use crate::file::{
    FileMutationRequest, FileReadRequest, FileSearchRequest, FileTreeRequest, FileWriteRequest,
};
use crate::git::{
    GitBranchCheckoutRequest, GitBranchCreateRequest, GitCommitRequest, GitDiffRequest,
    GitHistoryRequest, GitMergeRequest, GitRebaseRequest, GitRemoteActionRequest, GitStageRequest,
    GitStashRequest,
};
use crate::ids::{
    AgentAuthContextId, AgentAuthenticationOperationId, AutomationGraphId, DeviceId, ImBindingId,
    ImChannelId, ImPrincipalId, McpServerId, ModelProviderProfileId, ModelRouteId, OperatorAuditId,
    OperatorPrincipalId, OperatorTokenId, PromptId, ProviderProfileId, RequestId, ScheduledTaskId,
    SkillId, VibexSessionId, WorkspaceId,
};
use crate::im::{ImChannelDraft, ImPairingScope, ImSessionDefaults};
use crate::model_route::{AgentModelRouteBinding, ModelRoute, ModelRouteUpdateRequest};
use crate::permission::{
    ApprovalResponder, PermissionRequest, PermissionResolution, PermissionResponseKind,
    PermissionRiskCategory,
};
use crate::provider::{
    McpServerAgentMatrix, McpServerCreateRequest, McpServerImportRequest, McpServerUpdateRequest,
    McpServerValidateRequest, PromptCreateRequest, PromptUpdateRequest, PromptValidateRequest,
    ProviderProfile, ProviderProfileCreateRequest, ProviderProfileDefaultScope,
    ProviderProfileUpdateRequest, SkillAgentMatrix, SkillCreateRequest, SkillImportRequest,
    SkillUpdateRequest, SkillValidateRequest,
};
use crate::provider_projection::{
    AgentModelProviderBinding, AgentModelProviderBindingCreateRequest,
    AgentModelProviderBindingUpdateRequest, ModelProviderCatalogEntry,
    ModelProviderCredentialReference, ModelProviderEndpoint, ModelProviderHeaderReference,
    ModelProviderMetadata, ModelProviderProfile, ModelProviderProfileCreateRequest,
    ModelProviderProfileStatus, ModelProviderProfileUpdateRequest, ModelProviderProxyPolicy,
    ProviderCredentialSecretMutationRequest,
};
use crate::remote::{
    RemoteDevicePermissionLevel, RemoteDeviceStatus, RemoteSidebarDropPosition,
    RemoteSidebarItemRef,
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
use crate::{AgentId, VibexError, VibexResult};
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
    #[serde(rename = "git.write")]
    GitWrite,
    #[serde(rename = "providers.manage")]
    ProvidersManage,
    #[serde(rename = "agents.manage")]
    AgentsManage,
    #[serde(rename = "operator.admin")]
    OperatorAdmin,
    #[serde(rename = "remote.manage")]
    RemoteManage,
    #[serde(rename = "terminals.manage")]
    TerminalsManage,
    #[serde(rename = "im.manage")]
    ImManage,
    #[serde(rename = "projects.manage")]
    ProjectsManage,
    #[serde(rename = "resources.manage")]
    ResourcesManage,
    #[serde(rename = "system.manage")]
    SystemManage,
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
        Self::GitWrite,
        Self::ProvidersManage,
        Self::AgentsManage,
        Self::OperatorAdmin,
        Self::RemoteManage,
        Self::TerminalsManage,
        Self::ImManage,
        Self::ProjectsManage,
        Self::ResourcesManage,
        Self::SystemManage,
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
            Self::GitWrite => "git.write",
            Self::ProvidersManage => "providers.manage",
            Self::AgentsManage => "agents.manage",
            Self::OperatorAdmin => "operator.admin",
            Self::RemoteManage => "remote.manage",
            Self::TerminalsManage => "terminals.manage",
            Self::ImManage => "im.manage",
            Self::ProjectsManage => "projects.manage",
            Self::ResourcesManage => "resources.manage",
            Self::SystemManage => "system.manage",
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
            "git.write" => Self::GitWrite,
            "providers.manage" => Self::ProvidersManage,
            "agents.manage" => Self::AgentsManage,
            "operator.admin" => Self::OperatorAdmin,
            "remote.manage" => Self::RemoteManage,
            "terminals.manage" => Self::TerminalsManage,
            "im.manage" => Self::ImManage,
            "projects.manage" => Self::ProjectsManage,
            "resources.manage" => Self::ResourcesManage,
            "system.manage" => Self::SystemManage,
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
    pub const LIST_MESSAGE_QUEUE: &str = "vibex_list_message_queue";
    pub const MANAGE_MESSAGE_QUEUE: &str = "vibex_manage_message_queue";
    pub const LIST_SCHEDULED_MESSAGES: &str = "vibex_list_scheduled_messages";
    pub const CREATE_SCHEDULED_MESSAGE: &str = "vibex_create_scheduled_message";
    pub const MANAGE_SCHEDULED_MESSAGE: &str = "vibex_manage_scheduled_message";
    pub const CONTINUE_TURN: &str = "vibex_continue_turn";
    pub const INTERRUPT: &str = "vibex_interrupt";
    pub const FORK_SESSION: &str = "vibex_fork_session";
    pub const RENAME_SESSION: &str = "vibex_rename_session";
    pub const ARCHIVE_SESSION: &str = "vibex_archive_session";
    pub const UNARCHIVE_SESSION: &str = "vibex_unarchive_session";
    pub const DELETE_SESSION: &str = "vibex_delete_session";

    // Sidebar organization (pins & folders)
    pub const GET_SIDEBAR_ORGANIZATION: &str = "vibex_get_sidebar_organization";
    pub const PIN_SESSION: &str = "vibex_pin_session";
    pub const CREATE_FOLDER: &str = "vibex_create_folder";
    pub const RENAME_FOLDER: &str = "vibex_rename_folder";
    pub const DELETE_FOLDER: &str = "vibex_delete_folder";
    pub const MOVE_SIDEBAR_ITEMS: &str = "vibex_move_sidebar_items";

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
    pub const CREATE_DIRECTORY: &str = "vibex_create_directory";
    pub const RENAME_PATH: &str = "vibex_rename_path";
    pub const DELETE_PATH: &str = "vibex_delete_path";
    pub const GIT_STATUS: &str = "vibex_git_status";
    pub const GIT_DIFF: &str = "vibex_git_diff";
    pub const GIT_LOG: &str = "vibex_git_log";
    pub const GIT_COMMIT_DETAIL: &str = "vibex_git_commit_detail";
    pub const GIT_BLAME: &str = "vibex_git_blame";
    pub const GIT_LIST_BRANCHES: &str = "vibex_git_list_branches";
    pub const GIT_STAGE: &str = "vibex_git_stage";
    pub const GIT_UNSTAGE: &str = "vibex_git_unstage";
    pub const GIT_DISCARD: &str = "vibex_git_discard";
    pub const GIT_COMMIT: &str = "vibex_git_commit";
    pub const GIT_BRANCH_CREATE: &str = "vibex_git_branch_create";
    pub const GIT_BRANCH_CHECKOUT: &str = "vibex_git_branch_checkout";
    pub const GIT_REMOTE_ACTION: &str = "vibex_git_remote_action";
    pub const GIT_MERGE: &str = "vibex_git_merge";
    pub const GIT_REBASE: &str = "vibex_git_rebase";
    pub const GIT_STASH: &str = "vibex_git_stash";

    // Forge / Repo Hub (full §7.4 read-first / write-gated / high-impact toolset)
    pub const FORGE_GET_STATUS: &str = "vibex_forge_get_status";
    pub const FORGE_LIST_PRS: &str = "vibex_forge_list_prs";
    pub const FORGE_GET_PR: &str = "vibex_forge_get_pr";
    pub const FORGE_GET_PR_DIFF: &str = "vibex_forge_get_pr_diff";
    pub const FORGE_LIST_ISSUES: &str = "vibex_forge_list_issues";
    pub const FORGE_GET_ISSUE: &str = "vibex_forge_get_issue";
    pub const FORGE_LIST_CI_RUNS: &str = "vibex_forge_list_ci_runs";
    pub const FORGE_GET_FAILED_LOG: &str = "vibex_forge_get_failed_log";
    pub const FORGE_STAGE_REVIEW_DRAFT: &str = "vibex_forge_stage_review_draft";
    pub const FORGE_LINK_SESSION: &str = "vibex_forge_link_session";
    pub const FORGE_POST_COMMENT: &str = "vibex_forge_post_comment";
    pub const FORGE_CREATE_PR: &str = "vibex_forge_create_pr";
    pub const FORGE_SUBMIT_REVIEW: &str = "vibex_forge_submit_review";
    pub const FORGE_CREATE_ISSUE: &str = "vibex_forge_create_issue";
    pub const FORGE_RERUN_CI: &str = "vibex_forge_rerun_ci";
    pub const FORGE_MERGE_PR: &str = "vibex_forge_merge_pr";
    pub const FORGE_CLOSE_PR: &str = "vibex_forge_close_pr";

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

    // Providers & model routing
    pub const LIST_PROVIDERS: &str = "vibex_list_providers";
    pub const CREATE_MODEL_PROVIDER: &str = "vibex_create_model_provider";
    pub const UPDATE_MODEL_PROVIDER: &str = "vibex_update_model_provider";
    pub const DELETE_MODEL_PROVIDER: &str = "vibex_delete_model_provider";
    pub const MUTATE_PROVIDER_SECRET: &str = "vibex_mutate_provider_secret";
    pub const TEST_MODEL_PROVIDER: &str = "vibex_test_model_provider";
    pub const FETCH_MODEL_PROVIDER_MODELS: &str = "vibex_fetch_model_provider_models";
    pub const BIND_MODEL_PROVIDER: &str = "vibex_bind_model_provider";
    pub const CREATE_PROVIDER_PROFILE: &str = "vibex_create_provider_profile";
    pub const UPDATE_PROVIDER_PROFILE: &str = "vibex_update_provider_profile";
    pub const DELETE_PROVIDER_PROFILE: &str = "vibex_delete_provider_profile";
    pub const CREATE_MODEL_ROUTE: &str = "vibex_create_model_route";
    pub const UPDATE_MODEL_ROUTE: &str = "vibex_update_model_route";
    pub const DELETE_MODEL_ROUTE: &str = "vibex_delete_model_route";
    pub const BIND_MODEL_ROUTE: &str = "vibex_bind_model_route";
    pub const SET_AGENT_MODEL_SOURCE_DEFAULT: &str = "vibex_set_agent_model_source_default";

    // Agent lifecycle & authentication
    pub const LIST_AGENTS: &str = "vibex_list_agents";
    pub const CREATE_CUSTOM_AGENT: &str = "vibex_create_custom_agent";
    pub const DELETE_CUSTOM_AGENT: &str = "vibex_delete_custom_agent";
    pub const UPDATE_AGENT_CONFIG: &str = "vibex_update_agent_config";
    pub const MANAGE_AGENT_INSTALL: &str = "vibex_manage_agent_install";
    pub const AGENT_AUTH_STATUS: &str = "vibex_agent_auth_status";
    pub const AGENT_AUTH_LOGIN: &str = "vibex_agent_auth_login";
    pub const AGENT_AUTH_ACTION: &str = "vibex_agent_auth_action";

    // Operator self-management (gated by high-risk operator.admin scope)
    pub const OPERATOR_STATUS: &str = "vibex_operator_status";
    pub const OPERATOR_UPDATE_CONFIG: &str = "vibex_operator_update_config";
    pub const OPERATOR_LIST_PRINCIPALS: &str = "vibex_operator_list_principals";
    pub const OPERATOR_GET_PRINCIPAL: &str = "vibex_operator_get_principal";
    pub const OPERATOR_ISSUE_TOKEN: &str = "vibex_operator_issue_token";
    pub const OPERATOR_UPDATE_PRINCIPAL: &str = "vibex_operator_update_principal";
    pub const OPERATOR_REVEAL_TOKEN: &str = "vibex_operator_reveal_token";
    pub const OPERATOR_ROTATE_TOKEN: &str = "vibex_operator_rotate_token";
    pub const OPERATOR_REVOKE_PRINCIPAL: &str = "vibex_operator_revoke_principal";
    pub const OPERATOR_DELETE_PRINCIPAL: &str = "vibex_operator_delete_principal";
    pub const OPERATOR_LIST_AUDIT: &str = "vibex_operator_list_audit";

    // Remote instances (paired runtimes, SSH, WSL) & cross-instance session cloning
    pub const LIST_REMOTE_INSTANCES: &str = "vibex_list_remote_instances";
    pub const MANAGE_REMOTE_INSTANCE: &str = "vibex_manage_remote_instance";
    pub const MANAGE_SSH_CONNECTION: &str = "vibex_manage_ssh_connection";
    pub const MANAGE_WSL_CONNECTION: &str = "vibex_manage_wsl_connection";
    pub const CLONE_SESSIONS: &str = "vibex_clone_sessions";
    pub const EXPORT_SESSION_CLONE_BUNDLE: &str = "vibex_export_session_clone_bundle";
    pub const IMPORT_SESSION_CLONE_BUNDLE: &str = "vibex_import_session_clone_bundle";
    pub const TRANSFER_SESSION_CLONE_ARTIFACT: &str = "vibex_transfer_session_clone_artifact";

    // Terminal sessions
    pub const LIST_TERMINALS: &str = "vibex_list_terminals";
    pub const READ_TERMINAL_OUTPUT: &str = "vibex_read_terminal_output";
    pub const CREATE_TERMINAL: &str = "vibex_create_terminal";
    pub const SEND_TERMINAL_INPUT: &str = "vibex_send_terminal_input";
    pub const RESIZE_TERMINAL: &str = "vibex_resize_terminal";
    pub const CLOSE_TERMINAL: &str = "vibex_close_terminal";
    pub const RESTART_TERMINAL: &str = "vibex_restart_terminal";

    // IM channels
    pub const LIST_IM_CHANNELS: &str = "vibex_list_im_channels";
    pub const CREATE_IM_CHANNEL: &str = "vibex_create_im_channel";
    pub const UPDATE_IM_CHANNEL: &str = "vibex_update_im_channel";
    pub const DELETE_IM_CHANNEL: &str = "vibex_delete_im_channel";
    pub const TEST_IM_CHANNEL: &str = "vibex_test_im_channel";
    pub const MANAGE_IM_PAIRING: &str = "vibex_manage_im_pairing";

    // Mobile pairing & paired devices
    pub const REMOTE_PAIRING_STATUS: &str = "vibex_remote_pairing_status";
    pub const MANAGE_REMOTE_PAIRING: &str = "vibex_manage_remote_pairing";
    pub const LIST_PAIRED_DEVICES: &str = "vibex_list_paired_devices";
    pub const MANAGE_PAIRED_DEVICE: &str = "vibex_manage_paired_device";

    // Worktrees & projects
    pub const LIST_WORKTREES: &str = "vibex_list_worktrees";
    pub const WORKTREE_SNAPSHOT: &str = "vibex_worktree_snapshot";
    pub const CREATE_WORKTREE: &str = "vibex_create_worktree";
    pub const MANAGE_WORKTREE: &str = "vibex_manage_worktree";
    pub const OPEN_PROJECT: &str = "vibex_open_project";
    pub const DELETE_PROJECT: &str = "vibex_delete_project";

    // MCP / Skills / Prompts resources & Agent subscription quotas
    pub const LIST_RESOURCES: &str = "vibex_list_resources";
    pub const MANAGE_MCP_SERVER: &str = "vibex_manage_mcp_server";
    pub const MANAGE_SKILL: &str = "vibex_manage_skill";
    pub const MANAGE_PROMPT: &str = "vibex_manage_prompt";
    pub const GET_AGENT_QUOTAS: &str = "vibex_get_agent_quotas";

    // App update, behavior preferences & diagnostics
    pub const MANAGE_APP_UPDATE: &str = "vibex_manage_app_update";
    pub const GET_PREFERENCES: &str = "vibex_get_preferences";
    pub const UPDATE_PREFERENCES: &str = "vibex_update_preferences";
    pub const EXPORT_DIAGNOSTICS: &str = "vibex_export_diagnostics";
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
    /// Explicit delivery mode when the session already has a running turn:
    /// `queue` (default, safe) appends to the session pre-send queue; `steer`
    /// interrupts the active turn and dispatches immediately. Idle sessions
    /// always dispatch immediately.
    #[serde(default)]
    pub delivery_mode: OperatorMessageDeliveryMode,
    /// Optional bounded wait (up to 25,000ms) for the submitted turn to settle or request input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// How `vibex_send_message` handles a session that already has a running turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorMessageDeliveryMode {
    /// Safe default: append to the session's pre-send queue when a turn is
    /// running, or dispatch immediately when the session is idle.
    #[default]
    Queue,
    /// Interrupt the currently running turn and dispatch immediately.
    Steer,
}

/// How `vibex_send_message` actually disposed of the submitted message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorMessageDeliveryDisposition {
    /// Dispatched immediately to an idle session.
    Dispatched,
    /// Enqueued in the session's pre-send queue to run after the active turn.
    Queued,
    /// Interrupted the active turn and dispatched immediately.
    Steered,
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
    pub disposition: OperatorMessageDeliveryDisposition,
    #[serde(default)]
    pub interrupted_previous_turn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_message_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_position: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission: Option<MessageSubmissionState>,
    pub session: AgentSession,
}

/// Scheduled delivery mode of a message waiting in a session's pre-send queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorQueuedMessageDeliveryKind {
    /// Dispatches automatically when the active turn completes (or manually when `manualMode` is on).
    AfterTurn,
    /// Waits until `scheduledAtMs`, then obeys pre-send queue rules without interrupting a running turn.
    Scheduled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorMessageQueueItem {
    pub message_id: u64,
    pub session_id: VibexSessionId,
    /// 1-based position within this session's pre-send queue.
    pub position: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<VibexUseMention>,
    pub delivery_kind: OperatorQueuedMessageDeliveryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSessionMessageQueueState {
    pub session_id: VibexSessionId,
    pub paused: bool,
    pub manual_mode: bool,
    pub items: Vec<OperatorMessageQueueItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListMessageQueueRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListMessageQueueResponse {
    pub revision: u64,
    pub sessions: Vec<OperatorSessionMessageQueueState>,
    pub items: Vec<OperatorMessageQueueItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorMessageQueueAction {
    Remove,
    Clear,
    Edit,
    Move,
    SendNow,
    SetPaused,
    SetManual,
}

impl OperatorMessageQueueAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Remove => "remove",
            Self::Clear => "clear",
            Self::Edit => "edit",
            Self::Move => "move",
            Self::SendNow => "send_now",
            Self::SetPaused => "set_paused",
            Self::SetManual => "set_manual",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageMessageQueueRequest {
    pub session_id: VibexSessionId,
    pub action: OperatorMessageQueueAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_message_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub mentions: Vec<VibexUseMention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageMessageQueueResponse {
    pub action: OperatorMessageQueueAction,
    pub revision: u64,
    pub removed_count: usize,
    pub queue: OperatorSessionMessageQueueState,
}

/// A pending scheduled message targeting an existing session's pre-send queue.
///
/// Distinct from automations and scheduled tasks (which start new runs); a scheduled
/// message delivers one prompt into an existing session at `scheduledAtMs` following
/// pre-send queue rules (queuing without interrupting if a turn is already running).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorScheduledMessageItem {
    pub message_id: u64,
    pub session_id: VibexSessionId,
    /// 1-based position within the session's pre-send queue.
    pub queue_position: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<VibexUseMention>,
    /// Unix epoch timestamp in milliseconds when the message becomes due for queue delivery.
    pub scheduled_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListScheduledMessagesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListScheduledMessagesResponse {
    pub revision: u64,
    pub items: Vec<OperatorScheduledMessageItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateScheduledMessageRequest {
    pub session_id: VibexSessionId,
    pub text: String,
    /// Future Unix epoch timestamp in milliseconds when the message becomes due.
    pub scheduled_at_ms: i64,
    /// Optional explicit runtime selection matching `vibex_send_message`'s `desiredRuntime`.
    /// When omitted, the session's active runtime selection is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub mentions: Vec<VibexUseMention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateScheduledMessageResponse {
    pub revision: u64,
    pub message: OperatorScheduledMessageItem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorScheduledMessageAction {
    Reschedule,
    Edit,
    Cancel,
    ClearSchedule,
    SendNow,
}

impl OperatorScheduledMessageAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reschedule => "reschedule",
            Self::Edit => "edit",
            Self::Cancel => "cancel",
            Self::ClearSchedule => "clear_schedule",
            Self::SendNow => "send_now",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageScheduledMessageRequest {
    pub session_id: VibexSessionId,
    pub message_id: u64,
    pub action: OperatorScheduledMessageAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub mentions: Vec<VibexUseMention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageScheduledMessageResponse {
    pub action: OperatorScheduledMessageAction,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<OperatorScheduledMessageItem>,
    pub cancelled: bool,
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
pub struct OperatorPinSessionToolRequest {
    pub session_id: VibexSessionId,
    pub pinned: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateFolderToolRequest {
    pub name: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRenameFolderToolRequest {
    pub folder_id: String,
    pub name: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteFolderToolRequest {
    pub folder_id: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorMoveSidebarItemsToolRequest {
    pub items: Vec<RemoteSidebarItemRef>,
    #[serde(default)]
    pub anchor: Option<RemoteSidebarItemRef>,
    pub position: RemoteSidebarDropPosition,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateDirectoryToolRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl OperatorCreateDirectoryToolRequest {
    pub fn into_mutation_request(self) -> FileMutationRequest {
        FileMutationRequest {
            workspace_id: self.workspace_id,
            path: self.path,
            new_path: None,
            recursive: true,
            overwrite: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRenamePathToolRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub new_path: String,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl OperatorRenamePathToolRequest {
    pub fn into_mutation_request(self) -> FileMutationRequest {
        FileMutationRequest {
            workspace_id: self.workspace_id,
            path: self.path,
            new_path: Some(self.new_path),
            recursive: false,
            overwrite: self.overwrite,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeletePathToolRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl OperatorDeletePathToolRequest {
    pub fn into_mutation_request(self) -> FileMutationRequest {
        FileMutationRequest {
            workspace_id: self.workspace_id,
            path: self.path,
            new_path: None,
            recursive: self.recursive,
            overwrite: false,
        }
    }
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
pub struct OperatorGitStageToolRequest {
    #[serde(flatten)]
    pub stage: GitStageRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitCommitToolRequest {
    #[serde(flatten)]
    pub commit: GitCommitRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitBranchCreateToolRequest {
    #[serde(flatten)]
    pub branch: GitBranchCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitBranchCheckoutToolRequest {
    #[serde(flatten)]
    pub branch: GitBranchCheckoutRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitRemoteActionToolRequest {
    #[serde(flatten)]
    pub remote_action: GitRemoteActionRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitMergeToolRequest {
    #[serde(flatten)]
    pub merge: GitMergeRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitRebaseToolRequest {
    #[serde(flatten)]
    pub rebase: GitRebaseRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitStashToolRequest {
    #[serde(flatten)]
    pub stash: GitStashRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListProvidersToolRequest {
    #[serde(default)]
    pub include_hidden: bool,
    #[serde(default)]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorProvidersSnapshot {
    pub model_provider_profiles: Vec<ModelProviderProfile>,
    pub provider_profiles: Vec<ProviderProfile>,
    pub agent_model_provider_bindings: Vec<AgentModelProviderBinding>,
    pub model_routes: Vec<ModelRoute>,
    pub agent_model_route_bindings: Vec<AgentModelRouteBinding>,
    pub agent_model_source_defaults: Vec<AgentModelSourceDefault>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateModelProviderToolRequest {
    pub create: ModelProviderProfileCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorModelProviderProfileUpdatePatch {
    #[serde(alias = "modelProviderProfileId")]
    pub id: ModelProviderProfileId,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub vendor_hint: Option<Option<String>>,
    #[serde(default)]
    pub endpoints: Option<Vec<ModelProviderEndpoint>>,
    #[serde(default)]
    pub proxy_policy: Option<ModelProviderProxyPolicy>,
    #[serde(default)]
    pub credentials: Option<Vec<ModelProviderCredentialReference>>,
    #[serde(default)]
    pub configured_models: Option<Vec<ModelProviderCatalogEntry>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub default_model_id: Option<Option<String>>,
    #[serde(default)]
    pub headers: Option<Vec<ModelProviderHeaderReference>>,
    #[serde(default)]
    pub metadata: Option<ModelProviderMetadata>,
    #[serde(default)]
    pub status: Option<ModelProviderProfileStatus>,
}

impl OperatorModelProviderProfileUpdatePatch {
    pub fn apply_to_profile(
        self,
        mut existing: ModelProviderProfile,
        expected_revision: i64,
    ) -> ModelProviderProfileUpdateRequest {
        if let Some(display_name) = self.display_name {
            existing.display_name = display_name;
        }
        if let Some(vendor_hint) = self.vendor_hint {
            existing.vendor_hint = vendor_hint;
        }
        if let Some(endpoints) = self.endpoints {
            existing.endpoints = endpoints;
        }
        if let Some(proxy_policy) = self.proxy_policy {
            existing.proxy_policy = proxy_policy;
        }
        if let Some(credentials) = self.credentials {
            existing.credentials = credentials;
        }
        if let Some(configured_models) = self.configured_models {
            existing.configured_models = configured_models;
        }
        if let Some(default_model_id) = self.default_model_id {
            existing.default_model_id = default_model_id;
        }
        if let Some(headers) = self.headers {
            existing.headers = headers;
        }
        if let Some(metadata) = self.metadata {
            existing.metadata = metadata;
        }
        if let Some(status) = self.status {
            existing.status = status;
        }
        ModelProviderProfileUpdateRequest {
            profile: existing,
            expected_revision,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorModelProviderLegacyUpdateWrapper {
    pub profile: OperatorModelProviderProfileUpdatePatch,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateModelProviderToolRequest {
    #[serde(default, alias = "modelProviderProfileId")]
    pub id: Option<ModelProviderProfileId>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub vendor_hint: Option<Option<String>>,
    #[serde(default)]
    pub endpoints: Option<Vec<ModelProviderEndpoint>>,
    #[serde(default)]
    pub proxy_policy: Option<ModelProviderProxyPolicy>,
    #[serde(default)]
    pub credentials: Option<Vec<ModelProviderCredentialReference>>,
    #[serde(default)]
    pub configured_models: Option<Vec<ModelProviderCatalogEntry>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub default_model_id: Option<Option<String>>,
    #[serde(default)]
    pub headers: Option<Vec<ModelProviderHeaderReference>>,
    #[serde(default)]
    pub metadata: Option<ModelProviderMetadata>,
    #[serde(default)]
    pub status: Option<ModelProviderProfileStatus>,
    #[serde(default)]
    pub update: Option<OperatorModelProviderLegacyUpdateWrapper>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl OperatorUpdateModelProviderToolRequest {
    pub fn resolve_patch(self) -> VibexResult<(OperatorModelProviderProfileUpdatePatch, i64)> {
        if let Some(wrapper) = self.update {
            return Ok((wrapper.profile, wrapper.expected_revision));
        }
        let id = self.id.ok_or_else(|| {
            VibexError::validation(
                "invalid_arguments",
                "vibex_update_model_provider requires `id` and `expectedRevision` (or `update: { profile: { id, ... }, expectedRevision }`)",
            )
        })?;
        let expected_revision = self.expected_revision.ok_or_else(|| {
            VibexError::validation(
                "invalid_arguments",
                "vibex_update_model_provider requires `expectedRevision` matching the profile's current `revision`",
            )
        })?;
        Ok((
            OperatorModelProviderProfileUpdatePatch {
                id,
                display_name: self.display_name,
                vendor_hint: self.vendor_hint,
                endpoints: self.endpoints,
                proxy_policy: self.proxy_policy,
                credentials: self.credentials,
                configured_models: self.configured_models,
                default_model_id: self.default_model_id,
                headers: self.headers,
                metadata: self.metadata,
                status: self.status,
            },
            expected_revision,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteModelProviderToolRequest {
    pub model_provider_profile_id: ModelProviderProfileId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorMutateProviderSecretToolRequest {
    pub model_provider_profile_id: ModelProviderProfileId,
    pub credential_id: RequestId,
    #[serde(default = "default_true")]
    pub touched: bool,
    #[serde(default)]
    pub clear: bool,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl std::fmt::Debug for OperatorMutateProviderSecretToolRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OperatorMutateProviderSecretToolRequest")
            .field("model_provider_profile_id", &self.model_provider_profile_id)
            .field("credential_id", &self.credential_id)
            .field("touched", &self.touched)
            .field("clear", &self.clear)
            .field("value", &self.value.as_ref().map(|_| "[redacted]"))
            .field("idempotency_key", &self.idempotency_key)
            .finish()
    }
}

impl OperatorMutateProviderSecretToolRequest {
    pub fn into_mutation_request(self) -> ProviderCredentialSecretMutationRequest {
        ProviderCredentialSecretMutationRequest {
            model_provider_profile_id: self.model_provider_profile_id,
            credential_id: self.credential_id,
            touched: self.touched,
            clear: self.clear,
            value: self.value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorModelProviderRefRequest {
    pub model_provider_profile_id: ModelProviderProfileId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorModelProviderBindingAction {
    Create,
    Update,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorBindModelProviderToolRequest {
    pub action: OperatorModelProviderBindingAction,
    #[serde(default)]
    pub create: Option<AgentModelProviderBindingCreateRequest>,
    #[serde(default)]
    pub update: Option<AgentModelProviderBindingUpdateRequest>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateProviderProfileToolRequest {
    pub create: ProviderProfileCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateProviderProfileToolRequest {
    pub update: ProviderProfileUpdateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteProviderProfileToolRequest {
    pub provider_profile_id: ProviderProfileId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateModelRouteToolRequest {
    pub route: ModelRoute,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateModelRouteToolRequest {
    pub update: ModelRouteUpdateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteModelRouteToolRequest {
    pub model_route_id: ModelRouteId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorModelRouteBindAction {
    Bind,
    Unbind,
    SetDefault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorBindModelRouteToolRequest {
    pub action: OperatorModelRouteBindAction,
    pub agent_id: AgentId,
    pub model_route_id: ModelRouteId,
    #[serde(default)]
    pub make_default: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSetAgentModelSourceDefaultToolRequest {
    pub agent_id: AgentId,
    #[serde(default)]
    pub scope: Option<ProviderProfileDefaultScope>,
    /// Set a unified default source, or omit / pass `null` to clear it.
    #[serde(default)]
    pub source: Option<AgentModelSourceRef>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListAgentsToolRequest {
    #[serde(default = "default_true")]
    pub include_disabled: bool,
    #[serde(default)]
    pub refresh_discovery: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAgentsSnapshot {
    pub agents: Vec<AgentSnapshotEntry>,
    pub catalog: AgentCatalogListResponse,
    pub auth_contexts: Vec<AgentAuthContext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateCustomAgentToolRequest {
    pub create: CustomAgentCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteCustomAgentToolRequest {
    pub agent_id: AgentId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateAgentConfigToolRequest {
    pub update: AgentUpdateConfigRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorAgentInstallAction {
    Install,
    CheckUpdate,
    Rollback,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageAgentInstallToolRequest {
    pub agent_id: AgentId,
    pub action: OperatorAgentInstallAction,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAgentAuthStatusToolRequest {
    pub agent_id: AgentId,
    #[serde(default)]
    pub provider_profile_id: Option<ProviderProfileId>,
    #[serde(default)]
    pub refresh_methods: bool,
    #[serde(default)]
    pub ensure_default_context: bool,
    #[serde(default)]
    pub operation_id: Option<AgentAuthenticationOperationId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAgentAuthStatusResponse {
    pub agent_id: AgentId,
    pub supports_agent_account: bool,
    pub auth_context: Option<AgentAuthContext>,
    pub auth_catalog: AgentAuthCatalog,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<AgentAuthenticationOperation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAgentAuthLoginToolRequest {
    pub agent_id: AgentId,
    pub method_id: String,
    #[serde(default)]
    pub auth_context_id: Option<AgentAuthContextId>,
    #[serde(default)]
    pub expected_context_revision: Option<i64>,
    #[serde(default)]
    pub operation_id: Option<AgentAuthenticationOperationId>,
    #[serde(default)]
    pub client_handles_browser: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorAgentAuthActionKind {
    Verify,
    Cancel,
    RefreshModels,
    LogoutPreview,
    Logout,
    ForwardCallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAgentAuthActionToolRequest {
    pub action: OperatorAgentAuthActionKind,
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    #[serde(default)]
    pub auth_context_id: Option<AgentAuthContextId>,
    #[serde(default)]
    pub expected_context_revision: Option<i64>,
    #[serde(default)]
    pub operation_id: Option<AgentAuthenticationOperationId>,
    #[serde(default)]
    pub confirmed_affected_session_count: Option<usize>,
    #[serde(default)]
    pub force_logout: bool,
    #[serde(default)]
    pub callback: Option<AgentAuthCallbackForwardRequest>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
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
    MessageQueueChanged,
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
            Self::MessageQueueChanged => "message_queue_changed",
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
            "message_queue_changed" => Some(Self::MessageQueueChanged),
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateConfigToolRequest {
    /// Optional full replacement configuration. Individual fields below override `config` (or the current saved config).
    #[serde(default)]
    pub config: Option<OperatorConfig>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub listen_host: Option<String>,
    #[serde(default)]
    pub listen_port: Option<u16>,
    #[serde(default)]
    pub public_mode: Option<bool>,
    #[serde(default)]
    pub allowed_hosts: Option<Vec<String>>,
    #[serde(default)]
    pub allowed_origins: Option<Vec<String>>,
    #[serde(default)]
    pub rate_limit_per_minute: Option<u32>,
    #[serde(default)]
    pub event_retention_days: Option<u32>,
    #[serde(default)]
    pub audit_retention_days: Option<u32>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl OperatorUpdateConfigToolRequest {
    pub fn apply_to(&self, current: &OperatorConfig) -> OperatorConfig {
        let mut next = self.config.clone().unwrap_or_else(|| current.clone());
        if let Some(enabled) = self.enabled {
            next.enabled = enabled;
        }
        if let Some(listen_host) = self.listen_host.as_ref() {
            next.listen_host = listen_host.clone();
        }
        if let Some(listen_port) = self.listen_port {
            next.listen_port = listen_port;
        }
        if let Some(public_mode) = self.public_mode {
            next.public_mode = public_mode;
        }
        if let Some(allowed_hosts) = self.allowed_hosts.as_ref() {
            next.allowed_hosts = allowed_hosts.clone();
        }
        if let Some(allowed_origins) = self.allowed_origins.as_ref() {
            next.allowed_origins = allowed_origins.clone();
        }
        if let Some(rate_limit_per_minute) = self.rate_limit_per_minute {
            next.rate_limit_per_minute = rate_limit_per_minute;
        }
        if let Some(event_retention_days) = self.event_retention_days {
            next.event_retention_days = event_retention_days;
        }
        if let Some(audit_retention_days) = self.audit_retention_days {
            next.audit_retention_days = audit_retention_days;
        }
        next
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorPrincipalIdToolRequest {
    pub principal_id: OperatorPrincipalId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

const fn default_operator_issue_preset() -> OperatorPreset {
    OperatorPreset::Observer
}

const fn default_operator_issue_ttl_days() -> u32 {
    30
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorIssueTokenToolRequest {
    pub display_name: String,
    #[serde(default = "default_operator_issue_preset")]
    pub preset: OperatorPreset,
    #[serde(default)]
    pub extra_scopes: Vec<OperatorScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_scopes: Option<Vec<OperatorScope>>,
    #[serde(default = "default_operator_issue_ttl_days")]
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
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl std::fmt::Debug for OperatorIssueTokenToolRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorIssueTokenToolRequest")
            .field("display_name", &self.display_name)
            .field("preset", &self.preset)
            .field("extra_scopes", &self.extra_scopes)
            .field("custom_scopes", &self.custom_scopes)
            .field("ttl_days", &self.ttl_days)
            .field("workspace_allowlist", &self.workspace_allowlist)
            .field("agent_allowlist", &self.agent_allowlist)
            .field("approval_policy", &self.approval_policy)
            .field("rate_limit_per_minute", &self.rate_limit_per_minute)
            .field("webhook_url", &self.webhook_url)
            .field("has_webhook_secret", &self.webhook_secret.is_some())
            .field("idempotency_key", &self.idempotency_key)
            .finish()
    }
}

impl OperatorIssueTokenToolRequest {
    pub fn into_issue_request(self) -> OperatorIssueTokenRequest {
        OperatorIssueTokenRequest {
            display_name: self.display_name,
            preset: self.preset,
            extra_scopes: self.extra_scopes,
            custom_scopes: self.custom_scopes,
            ttl_days: self.ttl_days,
            workspace_allowlist: self.workspace_allowlist,
            agent_allowlist: self.agent_allowlist,
            approval_policy: self.approval_policy,
            rate_limit_per_minute: self.rate_limit_per_minute,
            webhook_url: self.webhook_url,
            webhook_secret: self.webhook_secret,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorRemoteInstanceAction {
    AddPairingCode,
    Rename,
    Switch,
    Remove,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageRemoteInstanceToolRequest {
    pub action: OperatorRemoteInstanceAction,
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub pairing_input: Option<String>,
    #[serde(default)]
    pub allow_insecure_local_dev: bool,
    #[serde(default)]
    pub activate: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl std::fmt::Debug for OperatorManageRemoteInstanceToolRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorManageRemoteInstanceToolRequest")
            .field("action", &self.action)
            .field("instance_id", &self.instance_id)
            .field("display_name", &self.display_name)
            .field("has_pairing_input", &self.pairing_input.is_some())
            .field("allow_insecure_local_dev", &self.allow_insecure_local_dev)
            .field("activate", &self.activate)
            .field("idempotency_key", &self.idempotency_key)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorSshConnectionAction {
    ListProfiles,
    DiscoverConfig,
    UpsertProfile,
    DeleteProfile,
    Status,
    Connect,
    Disconnect,
    Provision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageSshConnectionToolRequest {
    pub action: OperatorSshConnectionAction,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub ssh_config_path: Option<String>,
    #[serde(default)]
    pub profile: Option<serde_json::Value>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorWslConnectionAction {
    ListProfiles,
    DiscoverDistros,
    UpsertProfile,
    DeleteProfile,
    Status,
    Connect,
    Disconnect,
    Provision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageWslConnectionToolRequest {
    pub action: OperatorWslConnectionAction,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profile: Option<serde_json::Value>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorSessionCloneScope {
    Single,
    Batch,
    Group,
    Folder,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCloneSessionsToolRequest {
    pub scope: OperatorSessionCloneScope,
    #[serde(default)]
    pub session_ids: Vec<VibexSessionId>,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<crate::ProjectId>,
    #[serde(default)]
    pub source_workspace_id: Option<WorkspaceId>,
    /// `"local"` (or omitted) clones onto this runtime; otherwise targets a paired remote instance id.
    #[serde(default)]
    pub target_instance_id: Option<String>,
    #[serde(default)]
    pub target_workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub target_workspace_root: Option<String>,
    #[serde(default)]
    pub target_workspace_mode: Option<crate::WorkspaceMode>,
    #[serde(default = "default_true_bool")]
    pub include_native_artifacts: bool,
    #[serde(default)]
    pub clone_provider_configs: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

const fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorExportSessionCloneBundleToolRequest {
    pub session_ids: Vec<VibexSessionId>,
    #[serde(default = "default_true_bool")]
    pub include_native_artifacts: bool,
    #[serde(default)]
    pub max_inline_artifact_bytes: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorImportSessionCloneBundleToolRequest {
    /// Either a direct `SessionCloneImportRequest`, OR `bundle` + `targetWorkspaceId`/`targetWorkspaceRoot`.
    #[serde(default)]
    pub import: Option<crate::SessionCloneImportRequest>,
    #[serde(default)]
    pub bundle: Option<crate::SessionCloneBundle>,
    #[serde(default)]
    pub target_workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub target_workspace_root: Option<String>,
    #[serde(default)]
    pub workspace_mode: Option<crate::WorkspaceMode>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorSessionCloneArtifactAction {
    DownloadChunk,
    UploadChunk,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorTransferSessionCloneArtifactToolRequest {
    pub action: OperatorSessionCloneArtifactAction,
    pub transfer_id: String,
    pub chunk_index: u32,
    #[serde(default)]
    pub total_chunks: Option<u32>,
    #[serde(default)]
    pub data_base64: Option<String>,
}

impl std::fmt::Debug for OperatorTransferSessionCloneArtifactToolRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorTransferSessionCloneArtifactToolRequest")
            .field("action", &self.action)
            .field("transfer_id", &self.transfer_id)
            .field("chunk_index", &self.chunk_index)
            .field("total_chunks", &self.total_chunks)
            .field(
                "data_base64_len",
                &self.data_base64.as_ref().map(String::len),
            )
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListTerminalsToolRequest {
    /// Optional workspace ID. When omitted, lists terminals across all allowlisted workspaces.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorReadTerminalOutputToolRequest {
    pub terminal_id: crate::TerminalId,
    /// Only return chunks with `sequence >= sinceSequence`.
    #[serde(default)]
    pub since_sequence: Option<i64>,
    /// Maximum number of most-recent chunks to return (capped at 500).
    #[serde(default)]
    pub max_chunks: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateTerminalToolRequest {
    pub workspace_id: WorkspaceId,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSendTerminalInputToolRequest {
    pub terminal_id: crate::TerminalId,
    pub data: String,
    /// When true, appends `\r` if `data` does not already end with `\r` or `\n`.
    #[serde(default)]
    pub append_newline: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl std::fmt::Debug for OperatorSendTerminalInputToolRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorSendTerminalInputToolRequest")
            .field("terminal_id", &self.terminal_id)
            .field("data_len", &self.data.len())
            .field("append_newline", &self.append_newline)
            .field("idempotency_key", &self.idempotency_key)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorResizeTerminalToolRequest {
    pub terminal_id: crate::TerminalId,
    pub rows: u16,
    pub cols: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCloseTerminalToolRequest {
    pub terminal_id: crate::TerminalId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRestartTerminalToolRequest {
    pub terminal_id: crate::TerminalId,
    /// Optional new shell path/name; when omitted, restarts the terminal with its current shell.
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

// ---------------------------------------------------------------------------
// IM Channel & Mobile Pairing / Device Management DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListImChannelsToolRequest {
    /// When true, also include paired principals and active/revoked bindings for each channel.
    #[serde(default)]
    pub include_details: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateImChannelToolRequest {
    pub draft: ImChannelDraft,
    /// Optional Telegram bot token stored immediately after creation.
    #[serde(default)]
    pub bot_token: Option<String>,
    /// Optional Lark app secret stored immediately after creation.
    #[serde(default)]
    pub app_secret: Option<String>,
    /// Optional enabled toggle applied after secret storage.
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl std::fmt::Debug for OperatorCreateImChannelToolRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorCreateImChannelToolRequest")
            .field("draft", &self.draft)
            .field("has_bot_token", &self.bot_token.is_some())
            .field("has_app_secret", &self.app_secret.is_some())
            .field("enabled", &self.enabled)
            .field("idempotency_key", &self.idempotency_key)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateImChannelToolRequest {
    pub channel_id: ImChannelId,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub bot_token: Option<String>,
    #[serde(default)]
    pub app_secret: Option<String>,
    #[serde(default)]
    pub default_session: Option<ImSessionDefaults>,
    #[serde(default)]
    pub clear_default_session: bool,
    #[serde(default)]
    pub event_filter: Option<Vec<String>>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub clear_locale: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl std::fmt::Debug for OperatorUpdateImChannelToolRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorUpdateImChannelToolRequest")
            .field("channel_id", &self.channel_id)
            .field("enabled", &self.enabled)
            .field("has_bot_token", &self.bot_token.is_some())
            .field("has_app_secret", &self.app_secret.is_some())
            .field("default_session", &self.default_session)
            .field("clear_default_session", &self.clear_default_session)
            .field("event_filter", &self.event_filter)
            .field("locale", &self.locale)
            .field("clear_locale", &self.clear_locale)
            .field("idempotency_key", &self.idempotency_key)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteImChannelToolRequest {
    pub channel_id: ImChannelId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorTestImChannelToolRequest {
    pub channel_id: ImChannelId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorImPairingAction {
    CreatePairingCode,
    ListPrincipals,
    RevokePrincipal,
    ListBindings,
    RevokeBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageImPairingToolRequest {
    pub action: OperatorImPairingAction,
    #[serde(default)]
    pub channel_id: Option<ImChannelId>,
    #[serde(default)]
    pub ttl_ms: Option<u32>,
    #[serde(default)]
    pub scope: Option<ImPairingScope>,
    #[serde(default)]
    pub target_chat_id: Option<String>,
    #[serde(default)]
    pub principal_id: Option<ImPrincipalId>,
    #[serde(default)]
    pub binding_id: Option<ImBindingId>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRemotePairingStatusToolRequest {
    /// Optional pairing offer ID to inspect status for.
    #[serde(default)]
    pub offer_id: Option<RequestId>,
    /// When true, include recent remote trust audit entries.
    #[serde(default)]
    pub include_audit: bool,
    #[serde(default)]
    pub audit_limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorRemoteConnectivityMethod {
    TailscaleServe,
    Direct,
    SelfHostedRelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorRemotePairingAction {
    CreatePairingCode,
    CreatePairingOffer,
    CancelPairingOffer,
    StartLanPairing,
    DecideLanPairing,
    CancelLanPairing,
    EnableDirect,
    EnableRelay,
    EnableTailscale,
    DisableMethod,
    RepairMethod,
    DisableAll,
    SetLocalClientsEnabled,
    RenameRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageRemotePairingToolRequest {
    pub action: OperatorRemotePairingAction,
    #[serde(default)]
    pub permission_level: Option<RemoteDevicePermissionLevel>,
    #[serde(default)]
    pub ttl_ms: Option<u32>,
    #[serde(default)]
    pub offer_id: Option<RequestId>,
    /// For `start_lan_pairing`: true (default) uses zero-config local LAN pairing; false uses Direct-origin LAN pairing.
    #[serde(default)]
    pub zero_config: Option<bool>,
    #[serde(default)]
    pub request_id: Option<RequestId>,
    #[serde(default)]
    pub approve: Option<bool>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub confirmed_port: Option<u16>,
    #[serde(default)]
    pub method: Option<OperatorRemoteConnectivityMethod>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListPairedDevicesToolRequest {
    #[serde(default)]
    pub status: Option<RemoteDeviceStatus>,
    #[serde(default)]
    pub include_audit: bool,
    #[serde(default)]
    pub audit_limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorPairedDeviceAction {
    Rename,
    Revoke,
    Restore,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManagePairedDeviceToolRequest {
    pub action: OperatorPairedDeviceAction,
    pub device_id: DeviceId,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

// ---------------------------------------------------------------------------
// Worktree Lifecycle & Project Management DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListWorktreesToolRequest {
    pub workspace_id: WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorWorktreeSnapshotToolRequest {
    pub workspace_id: WorkspaceId,
    #[serde(default)]
    pub include_readiness: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateWorktreeToolRequest {
    pub create: crate::git::GitWorktreeCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorWorktreeAction {
    RenameBranch,
    SetReadiness,
    MergePreflight,
    MergePlan,
    Merge,
    ResolveConflict,
    StageConflicts,
    ContinueMerge,
    AbortMerge,
    ArchivePreflight,
    Archive,
    RestorePreflight,
    Restore,
    DiscardPreflight,
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageWorktreeToolRequest {
    pub action: OperatorWorktreeAction,
    pub workspace_id: WorkspaceId,
    #[serde(default)]
    pub new_branch: Option<String>,
    #[serde(default)]
    pub readiness: Option<crate::git::GitWorktreeReadinessRequest>,
    #[serde(default)]
    pub merge: Option<crate::git::GitWorktreeMergeRequest>,
    #[serde(default)]
    pub operation: Option<crate::git::GitWorktreeOperationRequest>,
    #[serde(default)]
    pub resolve_conflict: Option<crate::git::GitWorktreeConflictResolveRequest>,
    #[serde(default)]
    pub stage_conflicts: Option<crate::git::GitWorktreeConflictStageRequest>,
    #[serde(default)]
    pub archive: Option<crate::git::GitWorktreeArchiveRequest>,
    #[serde(default)]
    pub restore: Option<crate::git::GitWorktreeRestoreRequest>,
    #[serde(default)]
    pub discard: Option<crate::git::GitWorktreeDiscardRequest>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorOpenProjectToolRequest {
    pub root_path: String,
    #[serde(default)]
    pub mode: Option<crate::workspace::WorkspaceMode>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDeleteProjectToolRequest {
    #[serde(default)]
    pub project_id: Option<crate::ids::ProjectId>,
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorResourceKind {
    #[default]
    All,
    Mcp,
    Skills,
    Prompts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListResourcesToolRequest {
    #[serde(default)]
    pub kind: OperatorResourceKind,
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorMcpServerAction {
    Create,
    Update,
    Delete,
    Validate,
    SetAgentMatrix,
    Discover,
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageMcpServerToolRequest {
    pub action: OperatorMcpServerAction,
    #[serde(default)]
    pub create: Option<McpServerCreateRequest>,
    #[serde(default)]
    pub update: Option<McpServerUpdateRequest>,
    #[serde(default)]
    pub mcp_server_id: Option<McpServerId>,
    #[serde(default)]
    pub agent_matrix: Option<Vec<McpServerAgentMatrix>>,
    #[serde(default)]
    pub validate: Option<McpServerValidateRequest>,
    #[serde(default)]
    pub source_agent_id: Option<AgentId>,
    #[serde(default)]
    pub import: Option<McpServerImportRequest>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorSkillAction {
    Create,
    Update,
    Delete,
    Validate,
    SetAgentMatrix,
    Discover,
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageSkillToolRequest {
    pub action: OperatorSkillAction,
    #[serde(default)]
    pub create: Option<SkillCreateRequest>,
    #[serde(default)]
    pub update: Option<SkillUpdateRequest>,
    #[serde(default)]
    pub skill_id: Option<SkillId>,
    #[serde(default)]
    pub agent_matrix: Option<Vec<SkillAgentMatrix>>,
    #[serde(default)]
    pub validate: Option<SkillValidateRequest>,
    #[serde(default)]
    pub source_agent_id: Option<AgentId>,
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub import: Option<SkillImportRequest>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorPromptAction {
    Create,
    Update,
    Delete,
    Validate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManagePromptToolRequest {
    pub action: OperatorPromptAction,
    #[serde(default)]
    pub create: Option<PromptCreateRequest>,
    #[serde(default)]
    pub update: Option<PromptUpdateRequest>,
    #[serde(default)]
    pub prompt_id: Option<PromptId>,
    #[serde(default)]
    pub validate: Option<PromptValidateRequest>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGetAgentQuotasToolRequest {
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    #[serde(default)]
    pub force_refresh: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorAppUpdateAction {
    Snapshot,
    Check,
    Download,
    Install,
    Restart,
    RestartRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorManageAppUpdateToolRequest {
    pub action: OperatorAppUpdateAction,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorPreferencesSection {
    #[default]
    All,
    Behavior,
    Timeline,
    Session,
    Composer,
    Reactions,
    Terminal,
    Developer,
    NetworkProxy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGetPreferencesToolRequest {
    #[serde(default)]
    pub section: OperatorPreferencesSection,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdatePreferencesToolRequest {
    #[serde(default)]
    pub timeline_display: Option<AgentTimelineDisplaySettings>,
    #[serde(default)]
    pub desktop_behavior: Option<serde_json::Value>,
    #[serde(default)]
    pub session: Option<serde_json::Value>,
    #[serde(default)]
    pub composer: Option<serde_json::Value>,
    #[serde(default)]
    pub message_reactions_enabled: Option<bool>,
    #[serde(default)]
    pub terminal_preferences: Option<serde_json::Value>,
    #[serde(default)]
    pub developer: Option<serde_json::Value>,
    #[serde(default)]
    pub network_proxy: Option<serde_json::Value>,
    #[serde(default)]
    pub test_network_proxy: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

const fn default_operator_diagnostics_write_to_disk() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorExportDiagnosticsToolRequest {
    #[serde(default)]
    pub record_limit: Option<u32>,
    #[serde(default)]
    pub include_smoke_references: Option<bool>,
    #[serde(default)]
    pub destination_path: Option<String>,
    #[serde(default = "default_operator_diagnostics_write_to_disk")]
    pub write_to_disk: bool,
    #[serde(default)]
    pub include_bundle: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

// ---------------------------------------------------------------------------
// Unified Tool Registry & Input Schemas
// ---------------------------------------------------------------------------

fn runtime_selection_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "Runtime selection matching a catalog option from vibex_list_runtime_options.",
        "required": ["agentId", "authSource", "model"],
        "properties": {
            "agentId": { "type": "string", "description": "Agent identifier (e.g. codex, claude-code, antigravity)" },
            "authSource": {
                "type": "object",
                "description": "Set kind='provider_profile' with providerProfileId, kind='agent_account' with authContextId, or kind='model_route' with modelRouteId.",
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
                "description": "Set kind='explicit' with non-empty modelId, or kind='agent_default' without modelId.",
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
            "permissionMode": { "type": "string", "enum": ["workspace_write", "ask_on_risk", "bypass_all"] },
            "askOnRisk": { "type": "boolean" },
            "bypassAllPermissions": { "type": "boolean" }
        }
    })
}

fn sidebar_item_ref_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["kind", "id"],
        "properties": {
            "kind": { "type": "string", "enum": ["folder", "project", "session", "group"] },
            "id": { "type": "string" }
        }
    })
}

fn automation_trigger_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "Adjacently tagged trigger: {\"type\":\"manual\"} or {\"type\":\"scheduled_task\",\"data\":{\"scheduledTaskId\":\"...\"}}.",
        "required": ["type"],
        "properties": {
            "type": { "type": "string", "enum": ["manual", "scheduled_task"] },
            "data": {
                "type": "object",
                "properties": {
                    "scheduledTaskId": { "type": "string" }
                }
            }
        }
    })
}

fn automation_node_schema(safety: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["kind", "title", "config"],
        "properties": {
            "id": { "type": ["string", "null"] },
            "kind": {
                "type": "string",
                "enum": ["agent_prompt", "approval_gate", "file_check", "git_check", "terminal_check"]
            },
            "title": { "type": "string" },
            "config": {
                "type": "object",
                "description": "Adjacently tagged node config matching `kind`: {\"type\": <kind>, \"data\": {...}}. For agent_prompt: {promptTemplate, providerKind?, providerProfileId?, safety?, workspaceRoot?, workspaceMode?}. For approval_gate: {title, details, riskCategory, allowedResponses}. For file_check: {pathPattern, condition}. For git_check: {condition, pathPattern?}. For terminal_check: {commandPreview, condition}.",
                "required": ["type", "data"],
                "properties": {
                    "type": {
                        "type": "string",
                        "enum": ["agent_prompt", "approval_gate", "file_check", "git_check", "terminal_check"]
                    },
                    "data": {
                        "type": "object",
                        "properties": {
                            "promptTemplate": { "type": "string" },
                            "providerKind": { "type": ["string", "null"], "enum": ["codex", "claude", "acp", null] },
                            "providerProfileId": { "type": ["string", "null"] },
                            "safety": safety,
                            "workspaceRoot": { "type": ["string", "null"] },
                            "workspaceMode": { "type": ["string", "null"], "enum": ["current_checkout", "managed_worktree", null] },
                            "title": { "type": "string" },
                            "details": { "type": "array", "items": { "type": "object" } },
                            "riskCategory": { "type": "string" },
                            "allowedResponses": { "type": "array", "items": { "type": "string", "enum": ["approve", "deny", "always_allow_for_session"] } },
                            "pathPattern": { "type": ["string", "null"] },
                            "commandPreview": { "type": "string" },
                            "condition": { "type": "string" }
                        }
                    }
                }
            },
            "position": {
                "type": ["object", "null"],
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" }
                }
            }
        }
    })
}

fn automation_edge_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["sourceNodeId", "targetNodeId", "condition"],
        "properties": {
            "sourceNodeId": { "type": "string" },
            "targetNodeId": { "type": "string" },
            "condition": {
                "type": "object",
                "required": ["kind"],
                "properties": {
                    "kind": { "type": "string", "enum": ["always", "on_success", "on_failure", "on_approval"] },
                    "expression": { "type": ["string", "null"] }
                }
            }
        }
    })
}

fn scheduled_task_schedule_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "Adjacently tagged schedule: {\"type\":\"one_shot\",\"data\":{\"runAtMs\":...}}, {\"type\":\"interval\",\"data\":{\"everySeconds\":...,\"startAtMs\":...,\"endAtMs\":null}}, or {\"type\":\"daily\",\"data\":{\"localTimeMinutes\":...,\"timezone\":\"UTC\",\"startAtMs\":...,\"endAtMs\":null}}.",
        "required": ["type", "data"],
        "properties": {
            "type": { "type": "string", "enum": ["one_shot", "interval", "daily"] },
            "data": {
                "type": "object",
                "properties": {
                    "runAtMs": { "type": "integer" },
                    "everySeconds": { "type": "integer", "minimum": 1 },
                    "localTimeMinutes": { "type": "integer", "minimum": 0, "maximum": 1439 },
                    "timezone": { "type": "string" },
                    "startAtMs": { "type": "integer" },
                    "endAtMs": { "type": ["integer", "null"] }
                }
            }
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

fn resource_provider_matrix_item_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["providerKind", "enabled", "updatedAtMs"],
        "properties": {
            "providerKind": { "type": "string", "enum": ["codex", "claude", "acp"] },
            "enabled": { "type": "boolean" },
            "updatedAtMs": { "type": "integer", "description": "Epoch timestamp in milliseconds." }
        }
    })
}

fn resource_agent_matrix_item_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["agentId", "enabled", "sourceKind", "updatedAtMs"],
        "properties": {
            "agentId": { "type": "string", "description": "Target Agent ID (e.g. `codex`, `claude`, or a custom ACP Agent ID)." },
            "enabled": { "type": "boolean" },
            "sourceKind": { "type": "string", "enum": ["manual", "native_import", "legacy_backfill"] },
            "updatedAtMs": { "type": "integer", "description": "Epoch timestamp in milliseconds." }
        }
    })
}

fn mcp_server_create_schema(nullable: bool, description: &str) -> serde_json::Value {
    let type_val = if nullable {
        serde_json::json!(["object", "null"])
    } else {
        serde_json::json!("object")
    };
    let name_value_entry = serde_json::json!({
        "type": "object",
        "required": ["name", "value"],
        "properties": {
            "name": { "type": "string" },
            "value": { "type": "string" }
        }
    });
    serde_json::json!({
        "type": type_val,
        "description": description,
        "required": ["displayName", "transportKind", "status", "scopeKind"],
        "properties": {
            "displayName": { "type": "string", "description": "Non-empty display name for the MCP server." },
            "transportKind": { "type": "string", "enum": ["stdio", "http", "sse"] },
            "status": { "type": "string", "enum": ["enabled", "disabled"] },
            "scopeKind": { "type": "string", "enum": ["global", "user", "project", "workspace"] },
            "projectId": { "type": ["string", "null"], "description": "Optional project ID when `scopeKind` is `project` or `workspace`." },
            "workspaceId": { "type": ["string", "null"], "description": "Optional workspace ID when `scopeKind` is `workspace`." },
            "command": { "type": ["string", "null"], "description": "Executable command (required when `transportKind` is `stdio`)." },
            "args": { "type": "array", "items": { "type": "string" }, "default": [], "description": "CLI arguments passed to a `stdio` MCP server." },
            "env": { "type": "array", "items": name_value_entry, "default": [], "description": "Environment variables (`{ name, value }`) passed to a `stdio` MCP server." },
            "url": { "type": ["string", "null"], "description": "Endpoint URL (required when `transportKind` is `http` or `sse`)." },
            "headers": { "type": "array", "items": name_value_entry, "default": [], "description": "HTTP headers (`{ name, value }`) sent to an `http` or `sse` MCP server." },
            "description": { "type": ["string", "null"] },
            "tags": { "type": "array", "items": { "type": "string" }, "default": [] },
            "secretReferences": {
                "type": "array",
                "default": [],
                "items": {
                    "type": "object",
                    "required": ["secretKind", "backend", "setupState", "lookupKey", "displayLabel", "redactedHint", "target"],
                    "properties": {
                        "secretKind": { "type": "string", "enum": ["api_key", "auth_token", "o_auth_account", "private_key", "header", "environment"] },
                        "backend": { "type": "string", "enum": ["placeholder", "os_keychain", "host_file", "environment", "external"] },
                        "setupState": { "type": "string", "enum": ["missing", "referenced", "available", "unsupported"] },
                        "lookupKey": { "type": "string" },
                        "displayLabel": { "type": "string" },
                        "redactedHint": { "type": "string" },
                        "target": { "type": "string", "enum": ["environment", "header"] }
                    }
                }
            },
            "providerMatrix": {
                "type": "array",
                "default": [],
                "items": resource_provider_matrix_item_schema()
            }
        }
    })
}

fn skill_create_schema(nullable: bool, description: &str) -> serde_json::Value {
    let type_val = if nullable {
        serde_json::json!(["object", "null"])
    } else {
        serde_json::json!("object")
    };
    serde_json::json!({
        "type": type_val,
        "description": description,
        "required": ["displayName", "sourceKind", "status", "scopeKind"],
        "properties": {
            "displayName": { "type": "string", "description": "Non-empty display name for the Skill." },
            "sourceKind": { "type": "string", "enum": ["manual", "git_repo", "local_folder", "marketplace"] },
            "status": { "type": "string", "enum": ["enabled", "disabled"] },
            "scopeKind": { "type": "string", "enum": ["global", "user", "project", "workspace"] },
            "projectId": { "type": ["string", "null"] },
            "workspaceId": { "type": ["string", "null"] },
            "sourceUri": { "type": ["string", "null"], "description": "Source URI or path (required for `git_repo`, `local_folder`, or `marketplace` skills)." },
            "description": { "type": ["string", "null"] },
            "tags": { "type": "array", "items": { "type": "string" }, "default": [] },
            "contentPreview": { "type": ["string", "null"], "description": "Short preview summary of the Skill instructions." },
            "body": { "type": ["string", "null"], "description": "Full Skill instructions text (for `manual` skills, at least one of `body`, `contentPreview`, or `description` must be non-empty)." },
            "providerMatrix": {
                "type": "array",
                "default": [],
                "items": resource_provider_matrix_item_schema()
            }
        }
    })
}

fn prompt_create_schema(nullable: bool, description: &str) -> serde_json::Value {
    let type_val = if nullable {
        serde_json::json!(["object", "null"])
    } else {
        serde_json::json!("object")
    };
    serde_json::json!({
        "type": type_val,
        "description": description,
        "required": ["displayName", "kind", "status", "scopeKind", "body"],
        "properties": {
            "displayName": { "type": "string", "description": "Non-empty display name for the Prompt." },
            "kind": { "type": "string", "enum": ["reusable_prompt", "slash_command", "system_snippet"] },
            "status": { "type": "string", "enum": ["enabled", "disabled", "archived"] },
            "scopeKind": { "type": "string", "enum": ["global", "user", "project", "workspace"] },
            "projectId": { "type": ["string", "null"] },
            "workspaceId": { "type": ["string", "null"] },
            "body": { "type": "string", "description": "Non-empty prompt text body." },
            "description": { "type": ["string", "null"] },
            "tags": { "type": "array", "items": { "type": "string" }, "default": [] }
        }
    })
}

fn agent_command_config_schema(nullable: bool, description: &str) -> serde_json::Value {
    let type_val = if nullable {
        serde_json::json!(["object", "null"])
    } else {
        serde_json::json!("object")
    };
    serde_json::json!({
        "type": type_val,
        "description": description,
        "required": ["command"],
        "properties": {
            "command": {
                "type": "string",
                "description": "Executable name or absolute path to launch (e.g. `my-acp-agent` or `/usr/local/bin/my-agent`). Field name is `command`, not `program`."
            },
            "args": {
                "type": "array",
                "items": { "type": "string" },
                "default": [],
                "description": "CLI arguments passed to the executable."
            }
        }
    })
}

fn model_provider_endpoint_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["id", "kind", "url"],
        "properties": {
            "id": { "type": "string", "description": "Unique non-empty endpoint ID within this provider." },
            "kind": { "type": "string", "enum": ["api", "auth", "model_catalog", "proxy"] },
            "url": { "type": "string", "description": "Endpoint base URL." },
            "wireProtocolId": {
                "type": ["string", "null"],
                "enum": [
                    "openai_responses",
                    "openai_chat_completions",
                    "anthropic_messages",
                    "mistral_conversations",
                    "google_generative_ai",
                    "google_vertex",
                    "aws_bedrock_converse",
                    null
                ],
                "description": "Optional wire protocol ID; null acts as provider-wide fallback."
            }
        }
    })
}

fn model_provider_proxy_policy_schema(nullable: bool) -> serde_json::Value {
    let type_val = if nullable {
        serde_json::json!(["object", "null"])
    } else {
        serde_json::json!("object")
    };
    serde_json::json!({
        "type": type_val,
        "required": ["kind"],
        "description": "Proxy policy tagged by `kind`: `{ \"kind\": \"inherit_system\" }`, `{ \"kind\": \"disabled\" }`, or `{ \"kind\": \"endpoint\", \"endpoint\": \"https://...\" }`.",
        "properties": {
            "kind": { "type": "string", "enum": ["inherit_system", "disabled", "endpoint"] },
            "endpoint": { "type": ["string", "null"], "description": "Proxy URL (required when `kind` is `endpoint`)." }
        }
    })
}

fn model_provider_catalog_entry_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["id", "enabled"],
        "properties": {
            "id": { "type": "string", "description": "Model ID served by this provider." },
            "displayName": { "type": ["string", "null"] },
            "enabled": { "type": "boolean" },
            "metadata": { "type": "array", "items": { "type": "object" }, "default": [] },
            "capabilities": { "type": "object", "default": {} }
        }
    })
}

fn model_provider_header_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["name", "value", "redactedHint"],
        "properties": {
            "name": { "type": "string" },
            "value": {
                "type": "object",
                "required": ["type", "value"],
                "description": "Header value tagged by `type`: `non_secret_literal` (string), `secret_reference` (request ID), or `dynamic_variable` (`session_id`).",
                "properties": {
                    "type": { "type": "string", "enum": ["non_secret_literal", "secret_reference", "dynamic_variable"] },
                    "value": { "type": "string" }
                }
            },
            "redactedHint": { "type": "string" }
        }
    })
}

fn model_provider_metadata_schema(nullable: bool) -> serde_json::Value {
    let type_val = if nullable {
        serde_json::json!(["object", "null"])
    } else {
        serde_json::json!("object")
    };
    serde_json::json!({
        "type": type_val,
        "description": "Optional advisory ModelProviderMetadata (all fields optional).",
        "properties": {
            "note": { "type": ["string", "null"] },
            "websiteUrl": { "type": ["string", "null"] },
            "catalogId": { "type": ["string", "null"] },
            "onlyThroughRouteGroups": { "type": "boolean", "default": false },
            "icon": { "type": ["string", "null"] },
            "category": { "type": ["string", "null"] },
            "tags": { "type": "array", "items": { "type": "string" }, "default": [] },
            "authHeaderMode": { "type": ["string", "null"] },
            "extraBodyJson": { "type": ["string", "null"] },
            "userAgentMode": { "type": ["string", "null"] },
            "tlsAcceptInvalid": { "type": "boolean", "default": false },
            "connectTimeoutMs": { "type": ["integer", "null"] },
            "requestTimeoutMs": { "type": ["integer", "null"] },
            "streamIdleTimeoutMs": { "type": ["integer", "null"] },
            "autoRefreshModels": { "type": "boolean", "default": false },
            "modelAliases": {
                "type": "array",
                "default": [],
                "items": {
                    "type": "object",
                    "required": ["alias", "upstream"],
                    "properties": {
                        "alias": { "type": "string" },
                        "upstream": { "type": "string" }
                    }
                }
            },
            "presetSourceProviderId": { "type": ["string", "null"] }
        }
    })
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
            description: "Create a new agent session and optionally enqueue an initial prompt. Wrap session parameters under `create` (`runtime`, `workspaceRoot`, `workspaceMode`).",
            required_scope: OperatorScope::SessionsWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "description": "Required wrapper for new session parameters.",
                        "required": ["runtime", "workspaceRoot", "workspaceMode"],
                        "properties": {
                            "runtime": rt_sel.clone(),
                            "workspaceRoot": { "type": "string", "description": "Absolute workspace directory path permitted for this principal." },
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
            description: "Send a prompt to an existing session with optional @mentions, deliveryMode (`queue` safe default when running, or `steer` to interrupt and dispatch immediately), and bounded wait. Idle sessions always dispatch immediately. Returns explicit delivery disposition (`dispatched` | `queued` | `steered`), `interruptedPreviousTurn`, and queue position when queued.",
            required_scope: OperatorScope::SessionsPrompt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string", "description": "Shorthand target session ID (use with top-level `text`)." },
                    "text": { "type": "string", "description": "Shorthand prompt text (use with top-level `sessionId`)." },
                    "desiredRuntime": rt_sel.clone(),
                    "attachments": { "type": "array", "items": { "type": "object" } },
                    "reasoningEffort": { "type": "string" },
                    "mentions": { "type": "array", "items": { "type": "object" } },
                    "deliveryMode": {
                        "type": "string",
                        "enum": ["queue", "steer"],
                        "default": "queue",
                        "description": "Delivery policy when the session already has a running turn: `queue` (default) appends to the session pre-send queue and dispatches when the turn completes; `steer` interrupts the active turn and dispatches immediately. For idle sessions, both modes dispatch immediately."
                    },
                    "send": {
                        "type": "object",
                        "description": "Full message envelope alternative to top-level `sessionId`/`text`.",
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
            name: LIST_MESSAGE_QUEUE,
            description: "Inspect a session's pre-send message queue (or all allowed sessions' queues when `sessionId` is omitted), including 1-based queue order, message content, scheduled delivery kind (`after_turn` | `scheduled`), `scheduledAtMs`, `desiredRuntime`, and per-session `paused`/`manualMode` flags.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": ["string", "null"], "description": "Optional target session ID. Omit to list queues across all allowed sessions." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_MESSAGE_QUEUE,
            description: "Control a session's pre-send message queue: remove one queued message, clear all queued messages for the session, edit a queued message in place, reorder (`move`), promote and send immediately (`send_now`), pause/resume queue advancement (`set_paused`), or toggle manual send mode (`set_manual`). Emits `message_queue_changed` operator events.",
            required_scope: OperatorScope::SessionsPrompt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "action"],
                "properties": {
                    "sessionId": { "type": "string", "description": "Target session ID." },
                    "action": {
                        "type": "string",
                        "enum": ["remove", "clear", "edit", "move", "send_now", "set_paused", "set_manual"],
                        "description": "Queue control action."
                    },
                    "messageId": { "type": ["integer", "null"], "minimum": 1, "description": "Queued message ID (required for `remove`, `edit`, `move`, `send_now`)." },
                    "beforeMessageId": { "type": ["integer", "null"], "minimum": 1, "description": "For `move`: place `messageId` before this message ID, or omit/null to move to the end of the session's queue." },
                    "text": { "type": ["string", "null"], "description": "For `edit`: replacement prompt text." },
                    "attachments": { "type": "array", "items": { "type": "object" }, "description": "For `edit`: replacement attachments." },
                    "mentions": { "type": "array", "items": { "type": "object" }, "description": "For `edit`: replacement @mentions." },
                    "paused": { "type": ["boolean", "null"], "description": "For `set_paused`: true to pause queue advancement, false to resume." },
                    "manual": { "type": ["boolean", "null"], "description": "For `set_manual`: true for manual send mode, false for automatic queue release." },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0, "description": "Optional sidebar/queue revision for optimistic concurrency." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_SCHEDULED_MESSAGES,
            description: "List pending scheduled messages queued for future delivery into existing sessions (or a single session when `sessionId` is provided). Distinct from `vibex_list_scheduled_tasks` / `vibex_list_automations`, which schedule new runs instead of delivering a message into an existing session.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": ["string", "null"], "description": "Optional target session ID. Omit to list pending scheduled messages across all allowed sessions." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_SCHEDULED_MESSAGE,
            description: "Schedule a one-shot message to be delivered into an existing session at `scheduledAtMs` (future Unix epoch milliseconds). Reuses `desiredRuntime` from `vibex_send_message`. When due, delivery obeys the session's pre-send queue rules (if a turn is running, it waits in queue without interrupting). Distinct from `vibex_create_scheduled_task` and `vibex_create_automation`.",
            required_scope: OperatorScope::SessionsPrompt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "text", "scheduledAtMs"],
                "properties": {
                    "sessionId": { "type": "string", "description": "Target existing session ID." },
                    "text": { "type": "string", "description": "Prompt text to deliver when the scheduled time arrives." },
                    "scheduledAtMs": { "type": "integer", "minimum": 1, "description": "Future Unix epoch timestamp in milliseconds when the message becomes due." },
                    "desiredRuntime": rt_sel.clone(),
                    "reasoningEffort": { "type": ["string", "null"], "description": "Optional reasoning effort override (applied to `desiredRuntime` or the session's active runtime selection)." },
                    "attachments": { "type": "array", "items": { "type": "object" }, "description": "Optional message attachments." },
                    "mentions": { "type": "array", "items": { "type": "object" }, "description": "Optional @mentions." },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0, "description": "Optional sidebar/queue revision for optimistic concurrency." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_SCHEDULED_MESSAGE,
            description: "Manage a pending scheduled message on an existing session: `reschedule` (change `scheduledAtMs`, optionally also updating content), `edit` (update text/attachments/mentions, optionally also updating `scheduledAtMs`), `cancel` (remove before sending), `clear_schedule` (convert to an ordinary after-turn queued message), or `send_now` (promote and send immediately). Distinct from scheduled tasks and automations.",
            required_scope: OperatorScope::SessionsPrompt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "messageId", "action"],
                "properties": {
                    "sessionId": { "type": "string", "description": "Target session ID." },
                    "messageId": { "type": "integer", "minimum": 1, "description": "Pending scheduled message ID." },
                    "action": {
                        "type": "string",
                        "enum": ["reschedule", "edit", "cancel", "clear_schedule", "send_now"],
                        "description": "Scheduled message management action."
                    },
                    "scheduledAtMs": { "type": ["integer", "null"], "minimum": 1, "description": "Future Unix epoch timestamp in milliseconds (required for `reschedule`; optional for `edit`)." },
                    "text": { "type": ["string", "null"], "description": "Replacement prompt text (for `edit`, or optionally alongside `reschedule`)." },
                    "attachments": { "type": "array", "items": { "type": "object" }, "description": "Replacement attachments (for `edit`, or optionally alongside `reschedule`)." },
                    "mentions": { "type": "array", "items": { "type": "object" }, "description": "Replacement @mentions (for `edit`, or optionally alongside `reschedule`)." },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0, "description": "Optional sidebar/queue revision for optimistic concurrency." },
                    "idempotencyKey": { "type": ["string", "null"] }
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
            name: GET_SIDEBAR_ORGANIZATION,
            description: "Read the sidebar organization snapshot (pinned sessions, folders, and item placements).",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        OperatorToolDescriptor {
            name: PIN_SESSION,
            description: "Pin or unpin an authorized session in the sidebar.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "pinned"],
                "properties": {
                    "sessionId": { "type": "string" },
                    "pinned": { "type": "boolean" },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0 },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_FOLDER,
            description: "Create a sidebar organization folder (optionally scoped to a project, workspace, or parent folder).",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string", "minLength": 1 },
                    "projectId": { "type": ["string", "null"] },
                    "workspaceId": { "type": ["string", "null"] },
                    "parentFolderId": { "type": ["string", "null"] },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0 },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RENAME_FOLDER,
            description: "Rename a sidebar organization folder.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["folderId", "name"],
                "properties": {
                    "folderId": { "type": "string", "minLength": 1 },
                    "name": { "type": "string", "minLength": 1 },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0 },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_FOLDER,
            description: "Delete a sidebar organization folder.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["folderId"],
                "properties": {
                    "folderId": { "type": "string", "minLength": 1 },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0 },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MOVE_SIDEBAR_ITEMS,
            description: "Move or reorder sidebar items (sessions, folders, projects, groups) relative to an optional anchor item.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["items", "position"],
                "properties": {
                    "items": {
                        "type": "array",
                        "minItems": 1,
                        "items": sidebar_item_ref_schema()
                    },
                    "anchor": {
                        "oneOf": [
                            sidebar_item_ref_schema(),
                            { "type": "null" }
                        ]
                    },
                    "position": { "type": "string", "enum": ["before", "after", "into"] },
                    "projectId": { "type": ["string", "null"] },
                    "expectedRevision": { "type": ["integer", "null"], "minimum": 0 },
                    "idempotencyKey": { "type": "string" }
                }
            }),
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
                    "statistics": {
                        "type": "object",
                        "description": "Optional aggregated usage statistics filter.",
                        "properties": {
                            "range": { "type": "string", "enum": ["today", "last7_days", "last30_days", "all_time"] },
                            "agentIds": { "type": "array", "items": { "type": "string" } },
                            "projectIds": { "type": "array", "items": { "type": "string" } },
                            "providerProfileIds": { "type": "array", "items": { "type": "string" } },
                            "modelIds": { "type": "array", "items": { "type": "string" } },
                            "sessionIds": { "type": "array", "items": { "type": "string" } },
                            "dimension": { "type": "string", "enum": ["time", "agent", "project", "model_provider", "model"] },
                            "trendMetric": { "type": "string", "enum": ["requests", "total_tokens", "input_tokens", "output_tokens", "cached_tokens"] },
                            "sortMetric": { "type": "string", "enum": ["requests", "total_tokens", "input_tokens", "output_tokens", "cached_tokens", "cache_hit_rate", "last_activity"] },
                            "sortDirection": { "type": "string", "enum": ["ascending", "descending"] },
                            "timeZone": {
                                "type": "object",
                                "required": ["kind"],
                                "properties": {
                                    "kind": { "type": "string", "enum": ["system", "fixed_offset"] },
                                    "offset_minutes": { "type": "integer" }
                                }
                            }
                        }
                    },
                    "sessionId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELEGATE_SESSION,
            description: "Delegate a subtask from a parent session to a child or existing session. Wrap parameters under `delegate`.",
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
                            "completionPolicy": { "type": "string", "enum": ["single_turn_legacy", "owner_review"] },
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
            description: "Mutate or control a session goal (set, edit, pause, resume, clear).",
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
                            "action": { "type": "string", "enum": ["set", "edit", "pause", "resume", "clear"] },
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
            description: "Resolve a pending permission request within the principal's approval policy. Pass either top-level `sessionId`, `requestId`, `response` OR a nested `resolve` object matching `ResolvePermissionRequest` (`{ sessionId, requestId, resolution: PermissionResolution }`).",
            required_scope: OperatorScope::ApprovalsResolve,
            mutating: true,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string", "description": "Shorthand top-level session ID (use with requestId and response)." },
                    "requestId": { "type": "string", "description": "Shorthand top-level permission request ID." },
                    "response": { "type": "string", "enum": ["approve", "always_allow_for_session", "deny"] },
                    "providerResolutionId": { "type": ["string", "null"] },
                    "note": { "type": ["string", "null"] },
                    "resolve": {
                        "type": "object",
                        "description": "Full `ResolvePermissionRequest` payload carrying a `PermissionResolution` under `resolution`.",
                        "required": ["sessionId", "requestId", "resolution"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "requestId": { "type": "string" },
                            "resolution": {
                                "type": "object",
                                "description": "`PermissionResolution` object.",
                                "required": [
                                    "requestId",
                                    "sessionId",
                                    "response",
                                    "responderDeviceId",
                                    "providerResolutionId",
                                    "note",
                                    "resolvedAtMs"
                                ],
                                "properties": {
                                    "requestId": { "type": "string" },
                                    "sessionId": { "type": "string" },
                                    "response": { "type": "string", "enum": ["approve", "always_allow_for_session", "deny"] },
                                    "responderDeviceId": { "type": ["string", "null"] },
                                    "providerResolutionId": { "type": ["string", "null"] },
                                    "note": { "type": ["string", "null"] },
                                    "resolvedAtMs": { "type": "integer", "description": "Unix timestamp in ms; values <= 0 are filled by the server." },
                                    "responder": { "type": ["object", "null"], "description": "Optional responder attribution (overridden by the authenticated operator principal)." }
                                }
                            }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RESOLVE_ELICITATION,
            description: "Resolve a pending elicitation request within the principal's approval policy. Pass either top-level `sessionId`, `requestId`, `action`, `answers` OR a nested `resolve` object matching `ResolveElicitationRequest` (`{ sessionId, requestId, resolution: ElicitationResolution }`).",
            required_scope: OperatorScope::ApprovalsResolve,
            mutating: true,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string", "description": "Shorthand top-level session ID (use with requestId and action)." },
                    "requestId": { "type": "string", "description": "Shorthand top-level elicitation request ID." },
                    "action": { "type": "string", "enum": ["accept", "decline", "cancel"] },
                    "answers": {
                        "type": "object",
                        "description": "Map of fieldId -> tagged `ElicitationAnswerValue` (`{ type: string|integer|number|boolean|string_array, value }`).",
                        "additionalProperties": {
                            "type": "object",
                            "required": ["type", "value"],
                            "properties": {
                                "type": { "type": "string", "enum": ["string", "integer", "number", "boolean", "string_array"] },
                                "value": {}
                            }
                        }
                    },
                    "resolve": {
                        "type": "object",
                        "description": "Full `ResolveElicitationRequest` payload carrying an `ElicitationResolution` under `resolution`.",
                        "required": ["sessionId", "requestId", "resolution"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "requestId": { "type": "string" },
                            "resolution": {
                                "type": "object",
                                "description": "`ElicitationResolution` object.",
                                "required": [
                                    "requestId",
                                    "sessionId",
                                    "action",
                                    "responderDeviceId",
                                    "resolvedAtMs"
                                ],
                                "properties": {
                                    "requestId": { "type": "string" },
                                    "sessionId": { "type": "string" },
                                    "action": { "type": "string", "enum": ["accept", "decline", "cancel"] },
                                    "answers": {
                                        "type": "object",
                                        "description": "Map of fieldId -> tagged `ElicitationAnswerValue` (`{ type, value }`).",
                                        "additionalProperties": {
                                            "type": "object",
                                            "required": ["type", "value"],
                                            "properties": {
                                                "type": { "type": "string", "enum": ["string", "integer", "number", "boolean", "string_array"] },
                                                "value": {}
                                            }
                                        }
                                    },
                                    "responderDeviceId": { "type": ["string", "null"] },
                                    "resolvedAtMs": { "type": "integer", "description": "Unix timestamp in ms; values <= 0 are filled by the server." }
                                }
                            }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_WORKSPACES,
            description: "List projects and workspaces permitted for this operator principal (returns `workspaceId` values required by file and git tools).",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        OperatorToolDescriptor {
            name: LIST_FILES,
            description: "List files in a workspace directory tree. Wrap parameters under `tree` with `workspaceId` (from vibex_list_workspaces) and `includeHidden`.",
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
                            "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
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
            description: "Read file contents from an allowed workspace. Wrap parameters under `read` with `workspaceId` (from vibex_list_workspaces) and workspace-relative `path`.",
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
                            "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                            "path": { "type": "string", "description": "Workspace-relative file path." },
                            "maxBytes": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: SEARCH_FILES,
            description: "Search file names or file contents in an allowed workspace. Wrap parameters under `search` with `workspaceId`, `query`, and `includeContent`.",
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
                            "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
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
            description: "Write file contents inside an allowed workspace. Wrap parameters under `write` with `workspaceId`, `path`, `content`, and `createIfMissing`.",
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
                            "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                            "path": { "type": "string", "description": "Workspace-relative file path." },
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
            name: CREATE_DIRECTORY,
            description: "Create a directory (including missing parent directories) inside an allowed workspace.",
            required_scope: OperatorScope::FilesWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "path"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "path": { "type": "string", "minLength": 1, "description": "Workspace-relative directory path to create." },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RENAME_PATH,
            description: "Rename or move a file or directory inside an allowed workspace.",
            required_scope: OperatorScope::FilesWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "path", "newPath"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "path": { "type": "string", "minLength": 1, "description": "Existing workspace-relative file or directory path." },
                    "newPath": { "type": "string", "minLength": 1, "description": "Target workspace-relative path." },
                    "overwrite": { "type": "boolean" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_PATH,
            description: "Delete a file or directory inside an allowed workspace (pass recursive=true to delete a non-empty directory).",
            required_scope: OperatorScope::FilesWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "path"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "path": { "type": "string", "minLength": 1, "description": "Workspace-relative file or directory path to delete." },
                    "recursive": { "type": "boolean" },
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
                "properties": { "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." } }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_DIFF,
            description: "Get staged or unstaged git diff for a path in an allowed workspace. Wrap parameters under `diff`.",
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
                            "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                            "path": { "type": "string" },
                            "staged": { "type": "boolean" }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_LOG,
            description: "Get git commit history for an allowed workspace. Wrap parameters under `history`.",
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
                            "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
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
            name: GIT_COMMIT_DETAIL,
            description: "Inspect a specific git commit's metadata, changed files, and optional unified patch.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "commitHash"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "commitHash": { "type": "string", "description": "Commit hash or ref to inspect." },
                    "includePatch": { "type": "boolean", "description": "Include unified patch text (default false)." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_BLAME,
            description: "Run git blame on a workspace file, optionally restricted to a 1-based line range.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "path"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "path": { "type": "string", "description": "Repository-relative file path." },
                    "startLine": { "type": ["integer", "null"], "minimum": 1, "description": "1-based inclusive start line." },
                    "endLine": { "type": ["integer", "null"], "minimum": 1, "description": "1-based inclusive end line." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_LIST_BRANCHES,
            description: "List local git branches (with ahead/behind counts) and configured remotes for an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_STAGE,
            description: "Stage one or more repository-relative paths in an allowed workspace (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "paths"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Repository-relative file paths to stage." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_UNSTAGE,
            description: "Unstage one or more staged paths in an allowed workspace (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "paths"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Repository-relative file paths to unstage." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_DISCARD,
            description: "Discard unstaged working-tree changes or delete untracked files for specified paths (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "paths"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Repository-relative paths whose unstaged changes should be discarded." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_COMMIT,
            description: "Create a git commit in an allowed workspace (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "message"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "message": { "type": "string", "description": "Commit message." },
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Optional subset of paths to commit; empty commits staged index." },
                    "amend": { "type": "boolean", "description": "Amend the previous commit (default false)." },
                    "pushAfter": { "type": "boolean", "description": "Push to remote immediately after committing (default false)." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_BRANCH_CREATE,
            description: "Create a new git branch and optionally check it out (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "name"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "name": { "type": "string", "description": "New branch name." },
                    "baseRef": { "type": ["string", "null"], "description": "Optional base commit or branch ref." },
                    "checkout": { "type": "boolean", "description": "Check out the new branch after creation (default false)." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_BRANCH_CHECKOUT,
            description: "Check out an existing git branch in an allowed workspace (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "name"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "name": { "type": "string", "description": "Branch name to check out." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_REMOTE_ACTION,
            description: "Run git fetch, pull, or push against a configured remote in an allowed workspace (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "kind"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "kind": { "type": "string", "enum": ["fetch", "pull", "push"], "description": "Remote action kind." },
                    "remote": { "type": ["string", "null"], "description": "Optional remote name (defaults to upstream or origin)." },
                    "branch": { "type": ["string", "null"], "description": "Optional branch name." },
                    "pullStrategy": {
                        "type": ["string", "null"],
                        "enum": ["fast_forward_only", "rebase", "merge", null],
                        "description": "Optional pull strategy when `kind` is `pull` (defaults to `fast_forward_only`)."
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_MERGE,
            description: "Merge a ref into the current branch, or continue/abort an in-progress merge (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "action": { "type": "string", "enum": ["merge", "continue", "abort"], "description": "Merge action (default `merge`)." },
                    "sourceRef": { "type": ["string", "null"], "description": "Branch or commit ref to merge (required when action is `merge`)." },
                    "noFf": { "type": "boolean", "description": "Force a merge commit even if fast-forward is possible." },
                    "squash": { "type": "boolean", "description": "Squash merged changes into index without committing." },
                    "message": { "type": ["string", "null"], "description": "Optional merge commit message." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_REBASE,
            description: "Rebase the current branch onto a target ref, or continue/skip/abort an in-progress rebase (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "action": { "type": "string", "enum": ["rebase", "continue", "skip", "abort"], "description": "Rebase action (default `rebase`)." },
                    "ontoRef": { "type": ["string", "null"], "description": "Upstream branch or commit ref (required when action is `rebase`)." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_STASH,
            description: "List, push, apply, pop, or drop git stash entries in an allowed workspace (requires `git.write`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "action"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "action": { "type": "string", "enum": ["list", "push", "apply", "pop", "drop"], "description": "Stash action." },
                    "message": { "type": ["string", "null"], "description": "Optional stash message when action is `push`." },
                    "includeUntracked": { "type": "boolean", "description": "Include untracked files when action is `push`." },
                    "stashRef": { "type": ["string", "null"], "description": "Optional stash ref such as `stash@{0}` for apply/pop/drop." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_LIST_PRS,
            description: "List pull requests / merge requests for an allowed workspace or repository.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": ["object", "null"], "description": "Optional explicit ForgeRepoRef override." },
                    "state": { "type": "string", "enum": ["open", "closed", "merged", "all"] },
                    "author": { "type": ["string", "null"] },
                    "label": { "type": ["string", "null"] },
                    "search": { "type": ["string", "null"] },
                    "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 100 },
                    "cursor": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_GET_PR,
            description: "Get pull request / merge request detail, checks, and timeline comments for an allowed workspace or repository.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["number"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": ["object", "null"], "description": "Optional explicit ForgeRepoRef override." },
                    "number": { "type": "integer", "minimum": 1 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_LIST_ISSUES,
            description: "List repository issues for an allowed workspace or repository.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": ["object", "null"], "description": "Optional explicit ForgeRepoRef override." },
                    "state": { "type": "string", "enum": ["open", "closed", "all"] },
                    "assignee": { "type": ["string", "null"] },
                    "label": { "type": ["string", "null"] },
                    "search": { "type": ["string", "null"] },
                    "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 100 },
                    "cursor": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_GET_ISSUE,
            description: "Get issue detail and timeline comments for an allowed workspace or repository.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["number"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": ["object", "null"], "description": "Optional explicit ForgeRepoRef override." },
                    "number": { "type": "integer", "minimum": 1 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_LIST_CI_RUNS,
            description: "List recent CI workflow / pipeline runs for an allowed workspace or repository.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": ["object", "null"], "description": "Optional explicit ForgeRepoRef override." },
                    "branch": { "type": ["string", "null"] },
                    "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 100 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_GET_FAILED_LOG,
            description: "Fetch the secret-redacted tail of failed CI logs for a workflow / pipeline run.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["runId"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": ["object", "null"], "description": "Optional explicit ForgeRepoRef override." },
                    "runId": { "type": "integer", "minimum": 1 },
                    "maxBytes": { "type": ["integer", "null"], "minimum": 256, "maximum": 65536 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_GET_STATUS,
            description: "Inspect Forge readiness, bound repository, and current branch PR/CI status for an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "branch": { "type": ["string", "null"], "description": "Optional branch override." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_GET_PR_DIFF,
            description: "Fetch changed files and bounded unified diff patches for a pull request / merge request.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["number"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repo": { "type": ["object", "null"] },
                    "number": { "type": "integer", "minimum": 1 },
                    "headSha": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_STAGE_REVIEW_DRAFT,
            description: "Stage a local uncommitted PR review comment draft in SQLite without publishing externally.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repoKey", "prNumber", "headSha", "filePath", "body"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repoKey": { "type": "string", "minLength": 1 },
                    "prNumber": { "type": "integer", "minimum": 1 },
                    "headSha": { "type": "string", "minLength": 1 },
                    "filePath": { "type": "string", "minLength": 1 },
                    "lineNumber": { "type": ["integer", "null"], "minimum": 1 },
                    "side": { "type": ["string", "null"], "enum": ["LEFT", "RIGHT", null] },
                    "body": { "type": "string", "minLength": 1 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_LINK_SESSION,
            description: "Bind a coding session to a Forge PR or Issue locally in forge_session_links.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "repoKey", "entityKind", "entityNumber"],
                "properties": {
                    "sessionId": { "type": "string", "minLength": 1 },
                    "repoKey": { "type": "string", "minLength": 1 },
                    "entityKind": { "type": "string", "enum": ["pr", "issue"] },
                    "entityNumber": { "type": "integer", "minimum": 1 },
                    "strength": { "type": ["string", "null"], "enum": ["strong", "suggested", null] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_POST_COMMENT,
            description: "Post a comment to a pull request or issue (requires `git.write`; recorded in `forge_action_ledger`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repo", "entityKind", "number", "body"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Optional workspace ID for allowlist checks." },
                    "repo": { "type": "object", "description": "Target ForgeRepoRef." },
                    "entityKind": { "type": "string", "enum": ["pr", "issue"] },
                    "number": { "type": "integer", "minimum": 1 },
                    "body": { "type": "string", "minLength": 1 },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_CREATE_PR,
            description: "Create a pull request / merge request for an allowed workspace (requires `git.write`; recorded in `forge_action_ledger`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId", "repo", "title", "baseRef", "headRef"],
                "properties": {
                    "workspaceId": { "type": "string", "description": "Workspace ID from vibex_list_workspaces." },
                    "repo": { "type": "object", "description": "Target ForgeRepoRef." },
                    "title": { "type": "string", "minLength": 1 },
                    "body": { "type": "string" },
                    "baseRef": { "type": "string", "minLength": 1 },
                    "headRef": { "type": "string", "minLength": 1 },
                    "draft": { "type": "boolean" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "sessionId": { "type": ["string", "null"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_SUBMIT_REVIEW,
            description: "Submit a pull request review (`comment` or `request_changes`; automated `approve` is forbidden by §5.3 safety invariant unless explicitly confirmed by a human).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repo", "prNumber", "event"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repo": { "type": "object" },
                    "prNumber": { "type": "integer", "minimum": 1 },
                    "event": { "type": "string", "enum": ["comment", "request_changes"] },
                    "body": { "type": "string" },
                    "includeLocalDrafts": { "type": "boolean" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_CREATE_ISSUE,
            description: "Create a Forge issue in an allowed workspace repository (requires `git.write`; recorded in `forge_action_ledger`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repo", "title"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repo": { "type": "object" },
                    "title": { "type": "string", "minLength": 1 },
                    "body": { "type": "string" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "assignees": { "type": "array", "items": { "type": "string" } },
                    "sessionId": { "type": ["string", "null"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_RERUN_CI,
            description: "Rerun failed jobs for a CI workflow run (requires `git.write`; recorded in `forge_action_ledger`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repo", "runId"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repo": { "type": "object" },
                    "runId": { "type": "integer", "minimum": 1 },
                    "failedOnly": { "type": "boolean" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_MERGE_PR,
            description: "Merge a pull request with pinned `expectedHeadSha` and explicit human approval confirmation (requires `git.write`, `expectedHeadSha`, `humanApproved: true`, and `idempotencyKey`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repo", "prNumber", "method", "expectedHeadSha", "humanApproved", "idempotencyKey"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repo": { "type": "object" },
                    "prNumber": { "type": "integer", "minimum": 1 },
                    "method": { "type": "string", "enum": ["merge", "squash", "rebase"] },
                    "expectedHeadSha": { "type": "string", "minLength": 7 },
                    "deleteBranch": { "type": "boolean" },
                    "humanApproved": { "type": "boolean", "description": "Must be true, confirming explicit human approval." },
                    "idempotencyKey": { "type": "string", "minLength": 1 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FORGE_CLOSE_PR,
            description: "Close a pull request / merge request with explicit human approval confirmation (requires `git.write`, `humanApproved: true`, and `idempotencyKey`).",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["repo", "prNumber", "humanApproved", "idempotencyKey"],
                "properties": {
                    "workspaceId": { "type": ["string", "null"] },
                    "repo": { "type": "object" },
                    "prNumber": { "type": "integer", "minimum": 1 },
                    "comment": { "type": ["string", "null"] },
                    "humanApproved": { "type": "boolean", "description": "Must be true, confirming explicit human approval." },
                    "idempotencyKey": { "type": "string", "minLength": 1 }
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
                            "status": { "type": ["string", "null"], "enum": ["active", "paused", "deleted", null] },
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
                            "providerKind": { "type": ["string", "null"], "enum": ["codex", "claude", "acp", null] },
                            "providerProfileId": { "type": ["string", "null"] },
                            "trigger": automation_trigger_schema(),
                            "nodes": { "type": "array", "items": automation_node_schema(&safety) },
                            "edges": { "type": "array", "items": automation_edge_schema() }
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
                    "update": {
                        "type": "object",
                        "required": ["id"],
                        "properties": {
                            "id": { "type": "string" },
                            "title": { "type": ["string", "null"] },
                            "description": { "type": ["string", "null"] },
                            "clearDescription": { "type": "boolean" },
                            "projectId": { "type": ["string", "null"] },
                            "clearProjectId": { "type": "boolean" },
                            "workspaceId": { "type": ["string", "null"] },
                            "clearWorkspaceId": { "type": "boolean" },
                            "workspaceRoot": { "type": ["string", "null"] },
                            "workspaceMode": { "type": ["string", "null"], "enum": ["current_checkout", "managed_worktree", null] },
                            "providerKind": { "type": ["string", "null"], "enum": ["codex", "claude", "acp", null] },
                            "clearProviderKind": { "type": "boolean" },
                            "providerProfileId": { "type": ["string", "null"] },
                            "clearProviderProfileId": { "type": "boolean" },
                            "trigger": automation_trigger_schema(),
                            "status": { "type": ["string", "null"], "enum": ["active", "paused", "deleted", null] }
                        }
                    },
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
                            "status": {
                                "type": ["string", "null"],
                                "enum": [
                                    "queued",
                                    "running",
                                    "waiting_for_approval",
                                    "succeeded",
                                    "failed",
                                    "canceled",
                                    "recovered",
                                    null
                                ]
                            },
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
                            "providerKind": { "type": "string", "enum": ["codex", "claude", "acp"] },
                            "providerProfileId": { "type": ["string", "null"] },
                            "schedule": scheduled_task_schedule_schema(),
                            "safety": safety.clone(),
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
                    "update": {
                        "type": "object",
                        "required": ["id"],
                        "properties": {
                            "id": { "type": "string" },
                            "title": { "type": ["string", "null"] },
                            "prompt": { "type": ["string", "null"] },
                            "projectId": { "type": ["string", "null"] },
                            "clearProjectId": { "type": "boolean" },
                            "workspaceId": { "type": ["string", "null"] },
                            "clearWorkspaceId": { "type": "boolean" },
                            "workspaceRoot": { "type": ["string", "null"] },
                            "workspaceMode": { "type": ["string", "null"], "enum": ["current_checkout", "managed_worktree", null] },
                            "providerKind": { "type": ["string", "null"], "enum": ["codex", "claude", "acp", null] },
                            "providerProfileId": { "type": ["string", "null"] },
                            "clearProviderProfileId": { "type": "boolean" },
                            "schedule": scheduled_task_schedule_schema(),
                            "safety": safety,
                            "nextRunAtMs": { "type": ["integer", "null"] },
                            "clearNextRunAtMs": { "type": "boolean" }
                        }
                    },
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
                            "status": {
                                "type": ["string", "null"],
                                "enum": ["queued", "running", "succeeded", "failed", "skipped", "canceled", null]
                            },
                            "limit": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_PROVIDERS,
            description: "List shared model provider profiles, legacy agent provider profiles, agent provider bindings, model routes/route groups, route bindings, and agent default model sources.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "includeHidden": { "type": "boolean", "description": "Include internal/hidden model provider profiles (default false)." },
                    "agentId": { "type": ["string", "null"], "description": "Optional Agent ID filter for bindings and defaults." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_MODEL_PROVIDER,
            description: "Create a shared ModelProviderProfile (endpoints, proxy policy, credentials metadata, configured models, headers) and refresh the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "required": ["displayName", "endpoints", "proxyPolicy", "credentials", "configuredModels", "headers", "status"],
                        "properties": {
                            "displayName": { "type": "string" },
                            "vendorHint": { "type": ["string", "null"] },
                            "endpoints": { "type": "array", "items": model_provider_endpoint_schema() },
                            "proxyPolicy": model_provider_proxy_policy_schema(false),
                            "credentials": { "type": "array", "items": { "type": "object" }, "description": "List of ModelProviderCredentialReference entries (may be empty `[]` and added later via `vibex_mutate_provider_secret`)." },
                            "configuredModels": { "type": "array", "items": model_provider_catalog_entry_schema() },
                            "defaultModelId": { "type": ["string", "null"] },
                            "headers": { "type": "array", "items": model_provider_header_schema() },
                            "metadata": model_provider_metadata_schema(false),
                            "status": { "type": "string", "enum": ["enabled", "disabled"] }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_MODEL_PROVIDER,
            description: "Partially update an existing shared ModelProviderProfile by `id` + `expectedRevision` (only supplied fields are changed; set `vendorHint` or `defaultModelId` to `null` to clear). Also accepts the legacy `update: { profile, expectedRevision }` wrapper (partial or full `profile`). Refreshes the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "description": "Provide top-level `id` and `expectedRevision` plus any mutable fields to patch, or the backwards-compatible `update` wrapper.",
                "properties": {
                    "id": { "type": ["string", "null"], "description": "Target ModelProviderProfile ID (alias: `modelProviderProfileId`). Required unless `update` is provided." },
                    "expectedRevision": { "type": ["integer", "null"], "description": "Optimistic concurrency revision matching the profile's current `revision`. Required unless `update` is provided." },
                    "displayName": { "type": ["string", "null"], "description": "Optional replacement display name." },
                    "vendorHint": { "type": ["string", "null"], "description": "Optional vendor hint; omit to keep current value, pass `null` to clear." },
                    "endpoints": { "type": ["array", "null"], "items": model_provider_endpoint_schema(), "description": "Optional replacement list of ModelProviderEndpoint objects." },
                    "proxyPolicy": model_provider_proxy_policy_schema(true),
                    "credentials": { "type": ["array", "null"], "items": { "type": "object" }, "description": "Optional replacement list of ModelProviderCredentialReference entries." },
                    "configuredModels": { "type": ["array", "null"], "items": model_provider_catalog_entry_schema(), "description": "Optional replacement list of configured models." },
                    "defaultModelId": { "type": ["string", "null"], "description": "Optional default model ID; omit to keep current value, pass `null` to clear." },
                    "headers": { "type": ["array", "null"], "items": model_provider_header_schema(), "description": "Optional replacement list of ModelProviderHeaderReference entries." },
                    "metadata": model_provider_metadata_schema(true),
                    "status": { "type": ["string", "null"], "enum": ["enabled", "disabled", null], "description": "Optional status (`enabled` or `disabled`)." },
                    "update": {
                        "type": ["object", "null"],
                        "description": "Backwards-compatible wrapper `{ profile, expectedRevision }`; `profile` only requires `id` and any fields to patch (a full ModelProviderProfile is also accepted).",
                        "required": ["profile", "expectedRevision"],
                        "properties": {
                            "profile": {
                                "type": "object",
                                "required": ["id"],
                                "properties": {
                                    "id": { "type": "string" },
                                    "displayName": { "type": ["string", "null"] },
                                    "vendorHint": { "type": ["string", "null"] },
                                    "endpoints": { "type": ["array", "null"], "items": model_provider_endpoint_schema() },
                                    "proxyPolicy": model_provider_proxy_policy_schema(true),
                                    "credentials": { "type": ["array", "null"], "items": { "type": "object" } },
                                    "configuredModels": { "type": ["array", "null"], "items": model_provider_catalog_entry_schema() },
                                    "defaultModelId": { "type": ["string", "null"] },
                                    "headers": { "type": ["array", "null"], "items": model_provider_header_schema() },
                                    "metadata": model_provider_metadata_schema(true),
                                    "status": { "type": ["string", "null"], "enum": ["enabled", "disabled", null] }
                                }
                            },
                            "expectedRevision": { "type": "integer" }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_MODEL_PROVIDER,
            description: "Delete a shared ModelProviderProfile and its bindings, refreshing the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["modelProviderProfileId"],
                "properties": {
                    "modelProviderProfileId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MUTATE_PROVIDER_SECRET,
            description: "Set, rotate, or clear a credential secret value on a shared ModelProviderProfile (secret values are write-only and never returned).",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["modelProviderProfileId", "credentialId", "touched", "clear"],
                "properties": {
                    "modelProviderProfileId": { "type": "string" },
                    "credentialId": { "type": "string" },
                    "touched": { "type": "boolean" },
                    "clear": { "type": "boolean" },
                    "value": { "type": ["string", "null"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: TEST_MODEL_PROVIDER,
            description: "Test connectivity and authentication for a shared ModelProviderProfile.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["modelProviderProfileId"],
                "properties": {
                    "modelProviderProfileId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: FETCH_MODEL_PROVIDER_MODELS,
            description: "Fetch live model catalog entries from a shared ModelProviderProfile endpoint.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["modelProviderProfileId"],
                "properties": {
                    "modelProviderProfileId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: BIND_MODEL_PROVIDER,
            description: "Create or update an AgentModelProviderBinding attaching a shared ModelProviderProfile to an Agent.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "update"] },
                    "create": { "type": ["object", "null"], "description": "AgentModelProviderBindingCreateRequest when action is `create`." },
                    "update": { "type": ["object", "null"], "description": "AgentModelProviderBindingUpdateRequest when action is `update`." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_PROVIDER_PROFILE,
            description: "Create an agent ProviderProfile record (kind, displayName, baseUrl, defaultModel, configuredModels, etc.).",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "required": ["kind", "displayName", "secretReferences"],
                        "properties": {
                            "agentId": { "type": ["string", "null"] },
                            "kind": { "type": "string" },
                            "displayName": { "type": "string" },
                            "accountAlias": { "type": ["string", "null"] },
                            "baseUrl": { "type": ["string", "null"] },
                            "defaultModel": { "type": ["string", "null"] },
                            "smallModel": { "type": ["string", "null"] },
                            "largeModel": { "type": ["string", "null"] },
                            "configuredModels": { "type": "array", "items": { "type": "object" } },
                            "reasoningEffort": { "type": ["string", "null"] },
                            "secretReferences": { "type": "array", "items": { "type": "object" } }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_PROVIDER_PROFILE,
            description: "Update an existing agent ProviderProfile record.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["update"],
                "properties": {
                    "update": {
                        "type": "object",
                        "required": ["providerProfileId"],
                        "properties": {
                            "providerProfileId": { "type": "string" },
                            "displayName": { "type": ["string", "null"] },
                            "status": { "type": ["string", "null"] },
                            "accountAlias": { "type": ["string", "null"] },
                            "baseUrl": { "type": ["string", "null"] },
                            "defaultModel": { "type": ["string", "null"] },
                            "smallModel": { "type": ["string", "null"] },
                            "largeModel": { "type": ["string", "null"] },
                            "configuredModels": { "type": ["array", "null"], "items": { "type": "object" } },
                            "reasoningEffort": { "type": ["string", "null"] }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_PROVIDER_PROFILE,
            description: "Delete an agent ProviderProfile by ID.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["providerProfileId"],
                "properties": {
                    "providerProfileId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_MODEL_ROUTE,
            description: "Create a ModelRoute (either a `provider_group` route group or a `model_group` model route) and refresh the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["route"],
                "properties": {
                    "route": {
                        "type": "object",
                        "description": "ModelRoute object (`id`, `displayName`, `kind`: `provider_group`|`model_group`, `members`, `strategy`, optional `agentModelId`, `rules`, `classifier`, `enabled`)."
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_MODEL_ROUTE,
            description: "Update a ModelRoute or route group with optimistic concurrency (`expectedRevision`) and refresh the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["update"],
                "properties": {
                    "update": {
                        "type": "object",
                        "required": ["route", "expectedRevision"],
                        "properties": {
                            "route": { "type": "object", "description": "Updated ModelRoute object." },
                            "expectedRevision": { "type": "integer" }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_MODEL_ROUTE,
            description: "Delete a ModelRoute or route group and all its Agent bindings, refreshing the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["modelRouteId"],
                "properties": {
                    "modelRouteId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: BIND_MODEL_ROUTE,
            description: "Bind, unbind, or set as default a ModelRoute / route group for an Agent, refreshing the model gateway catalog.",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action", "agentId", "modelRouteId"],
                "properties": {
                    "action": { "type": "string", "enum": ["bind", "unbind", "set_default"] },
                    "agentId": { "type": "string" },
                    "modelRouteId": { "type": "string" },
                    "makeDefault": { "type": "boolean", "description": "When action is `bind`, also make this route the Agent default." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: SET_AGENT_MODEL_SOURCE_DEFAULT,
            description: "Set or clear an Agent's unified default model source (shared provider or route group) for a scope (defaults to global).",
            required_scope: OperatorScope::ProvidersManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["agentId"],
                "properties": {
                    "agentId": { "type": "string" },
                    "scope": { "type": ["object", "null"], "description": "Optional ProviderProfileDefaultScope (defaults to global)." },
                    "source": { "type": ["object", "null"], "description": "AgentModelSourceRef to set, or null/omitted to clear." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_AGENTS,
            description: "List installed/configured Agents, built-in catalog entries, managed install state, and Agent account auth contexts.",
            required_scope: OperatorScope::AgentsManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "includeDisabled": { "type": "boolean" },
                    "refreshDiscovery": { "type": "boolean", "description": "When true, re-probes installed CLIs instead of returning cached discovery." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_CUSTOM_AGENT,
            description: "Register a custom ACP Agent definition. Wrap parameters under `create` (`CustomAgentCreateRequest`).",
            required_scope: OperatorScope::AgentsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "description": "CustomAgentCreateRequest payload.",
                        "required": ["agentId", "label", "command"],
                        "properties": {
                            "agentId": {
                                "type": "string",
                                "description": "Unique custom Agent ID (e.g. `my-acp-agent`; must not collide with built-in or existing custom Agent IDs)."
                            },
                            "label": {
                                "type": "string",
                                "description": "Non-empty display label for the custom Agent."
                            },
                            "description": {
                                "type": ["string", "null"],
                                "description": "Optional human-readable description."
                            },
                            "command": agent_command_config_schema(
                                false,
                                "AgentCommandConfig launch command (`{ command, args }`).",
                            ),
                            "env": {
                                "type": "object",
                                "default": {},
                                "additionalProperties": { "type": "string" },
                                "description": "Environment variables map (`{ KEY: VALUE }`; keys must be non-empty and must not contain `=`)."
                            }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_CUSTOM_AGENT,
            description: "Delete a previously registered custom ACP Agent.",
            required_scope: OperatorScope::AgentsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["agentId"],
                "properties": {
                    "agentId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_AGENT_CONFIG,
            description: "Update an Agent's enablement, display label/description override, ordering, launch command, env vars, or params. Wrap parameters under `update`.",
            required_scope: OperatorScope::AgentsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["update"],
                "properties": {
                    "update": {
                        "type": "object",
                        "description": "AgentUpdateConfigRequest payload. Only supplied fields are updated.",
                        "required": ["agentId"],
                        "properties": {
                            "agentId": { "type": "string", "description": "Target Agent ID." },
                            "added": { "type": ["boolean", "null"] },
                            "enabled": { "type": ["boolean", "null"] },
                            "labelOverride": { "type": ["string", "null"] },
                            "descriptionOverride": { "type": ["string", "null"] },
                            "orderIndex": { "type": ["integer", "null"] },
                            "command": agent_command_config_schema(
                                true,
                                "Optional AgentCommandConfig launch command override (`{ command, args }`).",
                            ),
                            "env": {
                                "type": ["object", "null"],
                                "additionalProperties": { "type": "string" },
                                "description": "Optional replacement environment variables map (`{ KEY: VALUE }`)."
                            },
                            "params": { "description": "Optional arbitrary JSON parameters object." }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_AGENT_INSTALL,
            description: "Install/upgrade, check updates for, roll back, or uninstall a Vibex-managed Agent runtime.",
            required_scope: OperatorScope::AgentsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["agentId", "action"],
                "properties": {
                    "agentId": { "type": "string" },
                    "action": { "type": "string", "enum": ["install", "check_update", "rollback", "uninstall"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: AGENT_AUTH_STATUS,
            description: "Query an Agent's account authentication context, available auth methods, and optional in-flight authentication operation status.",
            required_scope: OperatorScope::AgentsManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["agentId"],
                "properties": {
                    "agentId": { "type": "string" },
                    "providerProfileId": { "type": ["string", "null"] },
                    "refreshMethods": { "type": "boolean" },
                    "ensureDefaultContext": { "type": "boolean" },
                    "operationId": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: AGENT_AUTH_LOGIN,
            description: "Start an Agent account authentication flow using one of the method IDs reported by `vibex_agent_auth_status`.",
            required_scope: OperatorScope::AgentsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["agentId", "methodId"],
                "properties": {
                    "agentId": { "type": "string" },
                    "methodId": { "type": "string", "minLength": 1 },
                    "authContextId": { "type": ["string", "null"] },
                    "expectedContextRevision": { "type": ["integer", "null"] },
                    "operationId": { "type": ["string", "null"] },
                    "clientHandlesBrowser": { "type": "boolean" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: AGENT_AUTH_ACTION,
            description: "Verify, cancel, refresh models, preview/execute logout, or forward OAuth callback for an Agent account authentication context.",
            required_scope: OperatorScope::AgentsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["verify", "cancel", "refresh_models", "logout_preview", "logout", "forward_callback"] },
                    "agentId": { "type": ["string", "null"], "description": "Optional Agent ID used to resolve its default authContextId when `authContextId` is omitted." },
                    "authContextId": { "type": ["string", "null"] },
                    "expectedContextRevision": { "type": ["integer", "null"] },
                    "operationId": { "type": ["string", "null"] },
                    "confirmedAffectedSessionCount": { "type": ["integer", "null"], "minimum": 0 },
                    "forceLogout": { "type": "boolean", "description": "When action is `logout` and `confirmedAffectedSessionCount` is omitted, confirm using current preview count." },
                    "callback": { "type": ["object", "null"], "description": "Required `AgentAuthCallbackForwardRequest` when action is `forward_callback`." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_STATUS,
            description: "Read Operator Access listener status, bound endpoint, configuration, and active principal count.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: false,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_UPDATE_CONFIG,
            description: "Update Operator Access configuration and start/stop/rebind the HTTP/MCP listener. Pass full `config` or partial patch fields such as `enabled`, `listenHost`, `listenPort`, `publicMode`, `allowedHosts`, `allowedOrigins`, `rateLimitPerMinute`, `eventRetentionDays`, `auditRetentionDays`.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "config": { "type": ["object", "null"] },
                    "enabled": { "type": ["boolean", "null"] },
                    "listenHost": { "type": ["string", "null"] },
                    "listenPort": { "type": ["integer", "null"], "minimum": 1, "maximum": 65535 },
                    "publicMode": { "type": ["boolean", "null"] },
                    "allowedHosts": { "type": ["array", "null"], "items": { "type": "string" } },
                    "allowedOrigins": { "type": ["array", "null"], "items": { "type": "string" } },
                    "rateLimitPerMinute": { "type": ["integer", "null"], "minimum": 1 },
                    "eventRetentionDays": { "type": ["integer", "null"], "minimum": 1 },
                    "auditRetentionDays": { "type": ["integer", "null"], "minimum": 1 },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_LIST_PRINCIPALS,
            description: "List all Operator Access service principals (masked token preview, scopes, allowlists, approval policy, webhook status).",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_GET_PRINCIPAL,
            description: "Fetch a single Operator Access principal by `principalId`.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["principalId"],
                "properties": {
                    "principalId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_ISSUE_TOKEN,
            description: "Issue a new Operator Access service principal and bearer token. Supports `preset` + `extraScopes`, or explicit `customScopes`, plus allowlists, `approvalPolicy`, `rateLimitPerMinute`, and webhook configuration.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["displayName"],
                "properties": {
                    "displayName": { "type": "string" },
                    "preset": { "type": "string", "enum": ["observer", "operator", "approver", "admin"], "default": "observer" },
                    "extraScopes": { "type": "array", "items": { "type": "string" } },
                    "customScopes": { "type": ["array", "null"], "items": { "type": "string" } },
                    "ttlDays": { "type": "integer", "minimum": 1, "maximum": 3650, "default": 30 },
                    "workspaceAllowlist": { "type": "array", "items": { "type": "string" } },
                    "agentAllowlist": { "type": "array", "items": { "type": "string" } },
                    "approvalPolicy": {
                        "type": ["object", "null"],
                        "properties": {
                            "rules": { "type": "array", "items": { "type": "object" } },
                            "defaultDecision": { "type": "string", "enum": ["allow", "deny", "escalate"] },
                            "elicitationDecision": { "type": "string", "enum": ["allow", "deny", "escalate"] }
                        }
                    },
                    "rateLimitPerMinute": { "type": ["integer", "null"], "minimum": 1 },
                    "webhookUrl": { "type": ["string", "null"] },
                    "webhookSecret": { "type": ["string", "null"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_UPDATE_PRINCIPAL,
            description: "Update an existing Operator Access principal's displayName, scopes, workspace/agent allowlists, approvalPolicy, rate limit, or webhook settings.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["principalId"],
                "properties": {
                    "principalId": { "type": "string" },
                    "displayName": { "type": ["string", "null"] },
                    "scopes": { "type": ["array", "null"], "items": { "type": "string" } },
                    "workspaceAllowlist": { "type": ["array", "null"], "items": { "type": "string" } },
                    "agentAllowlist": { "type": ["array", "null"], "items": { "type": "string" } },
                    "approvalPolicy": {
                        "type": ["object", "null"],
                        "properties": {
                            "rules": { "type": "array", "items": { "type": "object" } },
                            "defaultDecision": { "type": "string", "enum": ["allow", "deny", "escalate"] },
                            "elicitationDecision": { "type": "string", "enum": ["allow", "deny", "escalate"] }
                        }
                    },
                    "clearApprovalPolicy": { "type": "boolean" },
                    "rateLimitPerMinute": { "type": ["integer", "null"], "minimum": 1 },
                    "clearRateLimit": { "type": "boolean" },
                    "webhookUrl": { "type": ["string", "null"] },
                    "clearWebhook": { "type": "boolean" },
                    "webhookSecret": { "type": ["string", "null"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_REVEAL_TOKEN,
            description: "Reveal the active bearer token secret for an Operator Access principal (when stored and active).",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["principalId"],
                "properties": {
                    "principalId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_ROTATE_TOKEN,
            description: "Rotate an Operator Access principal's bearer token with an optional grace overlap window and TTL extension.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["principalId"],
                "properties": {
                    "principalId": { "type": "string" },
                    "overlapSeconds": { "type": "integer", "minimum": 0, "default": 300 },
                    "extendTtlDays": { "type": ["integer", "null"], "minimum": 1, "maximum": 3650 },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_REVOKE_PRINCIPAL,
            description: "Revoke an Operator Access principal and terminate its active bearer tokens and event streams.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: true,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "required": ["principalId"],
                "properties": {
                    "principalId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_DELETE_PRINCIPAL,
            description: "Permanently delete an Operator Access principal and its tokens.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["principalId"],
                "properties": {
                    "principalId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPERATOR_LIST_AUDIT,
            description: "Query recent Operator Access audit log records, optionally filtered by `principalId`.",
            required_scope: OperatorScope::OperatorAdmin,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "principalId": { "type": ["string", "null"] },
                    "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 500 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_REMOTE_INSTANCES,
            description: "List paired remote runtime instances (redacted, without credentials/keys), the active runtime ID, and saved SSH and WSL connection profiles.",
            required_scope: OperatorScope::RemoteManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_REMOTE_INSTANCE,
            description: "Add (via pairing code/link), rename, switch active runtime, or remove a saved remote runtime instance.",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["add_pairing_code", "rename", "switch", "remove"] },
                    "instanceId": { "type": ["string", "null"], "description": "Target instance ID (`local` or a paired remote runtime ID). Required for rename/switch/remove." },
                    "displayName": { "type": ["string", "null"], "description": "Display name for rename or optional override on add_pairing_code." },
                    "pairingInput": { "type": ["string", "null"], "description": "Pairing code or vibex:// pairing link. Required for add_pairing_code." },
                    "allowInsecureLocalDev": { "type": "boolean" },
                    "activate": { "type": "boolean" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_SSH_CONNECTION,
            description: "List, discover (~/.ssh/config), upsert, delete, inspect status, connect, disconnect, or provision SSH remote Vibex connections.",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list_profiles", "discover_config", "upsert_profile", "delete_profile", "status", "connect", "disconnect", "provision"] },
                    "profileId": { "type": ["string", "null"] },
                    "sshConfigPath": { "type": ["string", "null"], "description": "Optional path to an OpenSSH config file for discover_config (defaults to ~/.ssh/config)." },
                    "profile": { "type": ["object", "null"], "description": "SSH connection profile payload for upsert_profile." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_WSL_CONNECTION,
            description: "List, discover distros, upsert, delete, inspect status, connect, disconnect, or provision WSL remote Vibex connections.",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list_profiles", "discover_distros", "upsert_profile", "delete_profile", "status", "connect", "disconnect", "provision"] },
                    "profileId": { "type": ["string", "null"] },
                    "profile": { "type": ["object", "null"], "description": "WSL connection profile payload for upsert_profile." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CLONE_SESSIONS,
            description: "Clone a single session, batch of sessions, session group, sidebar folder subtree, or entire project into a target workspace on this runtime or a paired remote instance (reusing v0.1.10 session clone bundles in batches of up to 32).",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["scope"],
                "properties": {
                    "scope": { "type": "string", "enum": ["single", "batch", "group", "folder", "project"] },
                    "sessionIds": { "type": "array", "items": { "type": "string" }, "description": "Required for scope `single` (1 ID) or `batch` (1+ IDs)." },
                    "groupId": { "type": ["string", "null"], "description": "Required when scope is `group`." },
                    "folderId": { "type": ["string", "null"], "description": "Required when scope is `folder`." },
                    "projectId": { "type": ["string", "null"], "description": "Project ID when scope is `project` (or pass `sourceWorkspaceId`)." },
                    "sourceWorkspaceId": { "type": ["string", "null"], "description": "Alternative to `projectId` when scope is `project`." },
                    "targetInstanceId": { "type": ["string", "null"], "description": "`local` (default) or a paired remote runtime instance ID." },
                    "targetWorkspaceId": { "type": ["string", "null"] },
                    "targetWorkspaceRoot": { "type": ["string", "null"] },
                    "targetWorkspaceMode": { "type": ["string", "null"], "enum": ["current_checkout", "managed_worktree", null] },
                    "includeNativeArtifacts": { "type": "boolean", "default": true },
                    "cloneProviderConfigs": { "type": "boolean", "default": false },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: EXPORT_SESSION_CLONE_BUNDLE,
            description: "Export up to 32 sessions from a single project as a portable v0.1.10 SessionCloneBundle (timeline + optional native Agent transcripts, with optional staged artifact refs).",
            required_scope: OperatorScope::RemoteManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionIds"],
                "properties": {
                    "sessionIds": { "type": "array", "minItems": 1, "maxItems": 32, "items": { "type": "string" } },
                    "includeNativeArtifacts": { "type": "boolean", "default": true },
                    "maxInlineArtifactBytes": { "type": ["integer", "null"], "minimum": 1024 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: IMPORT_SESSION_CLONE_BUNDLE,
            description: "Import a SessionCloneBundle (or raw SessionCloneImportRequest) into a target workspace on this runtime without spawning ACP subprocesses.",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "import": { "type": ["object", "null"], "description": "Direct `SessionCloneImportRequest` payload." },
                    "bundle": { "type": ["object", "null"], "description": "`SessionCloneBundle` returned by `vibex_export_session_clone_bundle`." },
                    "targetWorkspaceId": { "type": ["string", "null"] },
                    "targetWorkspaceRoot": { "type": ["string", "null"] },
                    "workspaceMode": { "type": ["string", "null"], "enum": ["current_checkout", "managed_worktree", null] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: TRANSFER_SESSION_CLONE_ARTIFACT,
            description: "Download or upload a staged native session-clone artifact chunk for cross-instance transfers exceeding inline size limits.",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action", "transferId", "chunkIndex"],
                "properties": {
                    "action": { "type": "string", "enum": ["download_chunk", "upload_chunk"] },
                    "transferId": { "type": "string" },
                    "chunkIndex": { "type": "integer", "minimum": 0 },
                    "totalChunks": { "type": ["integer", "null"], "minimum": 1 },
                    "dataBase64": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_TERMINALS,
            description: "List workspace PTY terminal sessions (filtered by optional workspaceId and the principal's workspace allowlist).",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspaceId": { "type": ["string", "null"], "description": "Optional workspace ID; omit to list across all allowlisted workspaces." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: READ_TERMINAL_OUTPUT,
            description: "Read buffered terminal session output chunks and current status.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["terminalId"],
                "properties": {
                    "terminalId": { "type": "string" },
                    "sinceSequence": { "type": ["integer", "null"], "minimum": 1, "description": "Return chunks with sequence >= sinceSequence." },
                    "maxChunks": { "type": ["integer", "null"], "minimum": 1, "maximum": 500, "description": "Maximum number of trailing chunks to return." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_TERMINAL,
            description: "Create a new PTY terminal session inside an allowlisted workspace.",
            required_scope: OperatorScope::TerminalsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string" },
                    "title": { "type": ["string", "null"] },
                    "shell": { "type": ["string", "null"] },
                    "cwd": { "type": ["string", "null"] },
                    "rows": { "type": ["integer", "null"], "minimum": 1, "maximum": 500 },
                    "cols": { "type": ["integer", "null"], "minimum": 1, "maximum": 500 },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: SEND_TERMINAL_INPUT,
            description: "Write UTF-8 text or control sequences into a running terminal PTY.",
            required_scope: OperatorScope::TerminalsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["terminalId", "data"],
                "properties": {
                    "terminalId": { "type": "string" },
                    "data": { "type": "string" },
                    "appendNewline": { "type": "boolean", "default": false, "description": "Append carriage return (\\r) when data does not end with a newline." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RESIZE_TERMINAL,
            description: "Resize a running terminal PTY (rows and cols).",
            required_scope: OperatorScope::TerminalsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["terminalId", "rows", "cols"],
                "properties": {
                    "terminalId": { "type": "string" },
                    "rows": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "cols": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CLOSE_TERMINAL,
            description: "Stop and close a running terminal session.",
            required_scope: OperatorScope::TerminalsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["terminalId"],
                "properties": {
                    "terminalId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RESTART_TERMINAL,
            description: "Restart a terminal session (optionally switching to a different shell).",
            required_scope: OperatorScope::TerminalsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["terminalId"],
                "properties": {
                    "terminalId": { "type": "string" },
                    "shell": { "type": ["string", "null"], "description": "Optional shell executable/path; omit to restart with the current shell." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        // IM channels
        OperatorToolDescriptor {
            name: LIST_IM_CHANNELS,
            description: "List configured IM chat channels (Telegram, Lark/Feishu) with live connection status, and optionally paired principals and session bindings.",
            required_scope: OperatorScope::ImManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "includeDetails": { "type": "boolean", "default": false, "description": "When true, include paired principals and session bindings for each channel." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_IM_CHANNEL,
            description: "Create a new IM channel (Telegram or Lark/Feishu), optionally storing its bot token or app secret and enabling it immediately.",
            required_scope: OperatorScope::ImManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["draft"],
                "properties": {
                    "draft": {
                        "type": "object",
                        "required": ["displayName", "config"],
                        "properties": {
                            "displayName": { "type": "string" },
                            "config": {
                                "type": "object",
                                "description": "Telegram: {\"kind\":\"telegram\",\"chatId\":\"...\",\"topicMode\"?:bool,\"requireMentionInGroups\"?:bool}. Lark: {\"kind\":\"lark\",\"appId\":\"...\",\"chatId\"?:string,\"transport\"?:\"long_connection\"|\"webhook\",\"region\"?:\"feishu\"|\"lark\"}.",
                                "required": ["kind"],
                                "properties": {
                                    "kind": { "type": "string", "enum": ["telegram", "lark"] },
                                    "chatId": { "type": ["string", "null"] },
                                    "topicMode": { "type": "boolean" },
                                    "requireMentionInGroups": { "type": "boolean" },
                                    "appId": { "type": "string" },
                                    "transport": { "type": "string", "enum": ["long_connection", "webhook"] },
                                    "region": { "type": "string", "enum": ["feishu", "lark"] }
                                }
                            },
                            "defaultSession": { "type": ["object", "null"], "description": "Optional ImSessionDefaults used for /new sessions from this channel." },
                            "eventFilter": { "type": "array", "items": { "type": "string" } },
                            "locale": { "type": ["string", "null"] }
                        }
                    },
                    "botToken": { "type": ["string", "null"], "description": "Optional Telegram bot token to store in the secret store." },
                    "appSecret": { "type": ["string", "null"], "description": "Optional Lark app secret to store in the secret store." },
                    "enabled": { "type": ["boolean", "null"], "description": "Optional enabled state applied after channel creation and secret storage." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_IM_CHANNEL,
            description: "Update an existing IM channel: toggle enabled state, update bot token / app secret, default session settings, event filter, or reply locale.",
            required_scope: OperatorScope::ImManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["channelId"],
                "properties": {
                    "channelId": { "type": "string" },
                    "enabled": { "type": ["boolean", "null"] },
                    "botToken": { "type": ["string", "null"] },
                    "appSecret": { "type": ["string", "null"] },
                    "defaultSession": { "type": ["object", "null"] },
                    "clearDefaultSession": { "type": "boolean", "default": false },
                    "eventFilter": { "type": ["array", "null"], "items": { "type": "string" } },
                    "locale": { "type": ["string", "null"] },
                    "clearLocale": { "type": "boolean", "default": false },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_IM_CHANNEL,
            description: "Disconnect and delete an IM channel along with its stored secrets.",
            required_scope: OperatorScope::ImManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["channelId"],
                "properties": {
                    "channelId": { "type": "string" },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: TEST_IM_CHANNEL,
            description: "Probe an IM channel's credentials and connectivity against Telegram or Lark/Feishu.",
            required_scope: OperatorScope::ImManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["channelId"],
                "properties": {
                    "channelId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_IM_PAIRING,
            description: "Manage IM channel pairing codes, paired user principals, and chat-to-session bindings.",
            required_scope: OperatorScope::ImManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["create_pairing_code", "list_principals", "revoke_principal", "list_bindings", "revoke_binding"]
                    },
                    "channelId": { "type": ["string", "null"], "description": "Required for create_pairing_code, list_principals, and list_bindings." },
                    "ttlMs": { "type": ["integer", "null"], "minimum": 1000, "maximum": 86400000 },
                    "scope": { "type": ["string", "null"], "enum": ["direct", "group", null], "description": "For create_pairing_code: direct (default) or group." },
                    "targetChatId": { "type": ["string", "null"], "description": "Required when scope is 'group'." },
                    "principalId": { "type": ["string", "null"], "description": "Required for revoke_principal." },
                    "bindingId": { "type": ["string", "null"], "description": "Required for revoke_binding." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        // Mobile pairing & paired devices
        OperatorToolDescriptor {
            name: REMOTE_PAIRING_STATUS,
            description: "Inspect mobile/remote connectivity snapshot, active pairing publications, LAN pairing window, runtime display name, connected device IDs, and optional pairing offer status or audit log.",
            required_scope: OperatorScope::RemoteManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "offerId": { "type": ["string", "null"], "description": "Optional pairing offer ID to query status for." },
                    "includeAudit": { "type": "boolean", "default": false },
                    "auditLimit": { "type": ["integer", "null"], "minimum": 1, "maximum": 500 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_REMOTE_PAIRING,
            description: "Control mobile pairing (pairing codes, offers, LAN pairing windows) and remote connectivity methods (Direct, Self-Hosted Relay, Tailscale Serve, local clients, runtime display name).",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "create_pairing_code",
                            "create_pairing_offer",
                            "cancel_pairing_offer",
                            "start_lan_pairing",
                            "decide_lan_pairing",
                            "cancel_lan_pairing",
                            "enable_direct",
                            "enable_relay",
                            "enable_tailscale",
                            "disable_method",
                            "repair_method",
                            "disable_all",
                            "set_local_clients_enabled",
                            "rename_runtime"
                        ]
                    },
                    "permissionLevel": { "type": ["string", "null"], "enum": ["read_only", "approve_only", "full_control", null] },
                    "ttlMs": { "type": ["integer", "null"], "minimum": 1000, "maximum": 86400000 },
                    "offerId": { "type": ["string", "null"], "description": "Required for cancel_pairing_offer." },
                    "zeroConfig": { "type": ["boolean", "null"], "description": "For start_lan_pairing: true (default) starts zero-config LAN pairing; false starts Direct-origin LAN pairing." },
                    "requestId": { "type": ["string", "null"], "description": "Required for decide_lan_pairing." },
                    "approve": { "type": ["boolean", "null"], "description": "Required for decide_lan_pairing." },
                    "origin": { "type": ["string", "null"], "description": "HTTPS origin URL required for enable_direct and enable_relay." },
                    "confirmedPort": { "type": ["integer", "null"], "minimum": 1, "maximum": 65535, "description": "Optional confirmed HTTPS port for enable_tailscale." },
                    "method": { "type": ["string", "null"], "enum": ["tailscale_serve", "direct", "self_hosted_relay", null], "description": "Required for disable_method and repair_method." },
                    "enabled": { "type": ["boolean", "null"], "description": "Required for set_local_clients_enabled." },
                    "displayName": { "type": ["string", "null"], "description": "Required for rename_runtime." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_PAIRED_DEVICES,
            description: "List paired mobile/remote devices with live connection presence and optional remote trust audit entries.",
            required_scope: OperatorScope::RemoteManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "status": { "type": ["string", "null"], "enum": ["pending", "active", "revoked", null] },
                    "includeAudit": { "type": "boolean", "default": false },
                    "auditLimit": { "type": ["integer", "null"], "minimum": 1, "maximum": 500 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_PAIRED_DEVICE,
            description: "Rename, revoke, restore, or delete a paired mobile/remote device.",
            required_scope: OperatorScope::RemoteManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action", "deviceId"],
                "properties": {
                    "action": { "type": "string", "enum": ["rename", "revoke", "restore", "delete"] },
                    "deviceId": { "type": "string" },
                    "displayName": { "type": ["string", "null"], "description": "Required for action='rename'." },
                    "reason": { "type": ["string", "null"], "description": "Optional audit reason for revoke, restore, or delete." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        // Worktrees & projects
        OperatorToolDescriptor {
            name: LIST_WORKTREES,
            description: "List Git worktrees and project Git eligibility for a workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: WORKTREE_SNAPSHOT,
            description: "Inspect the lifecycle snapshot (and optional readiness state) of a managed Git worktree.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": {
                    "workspaceId": { "type": "string" },
                    "includeReadiness": { "type": "boolean", "default": false }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_WORKTREE,
            description: "Create a managed Git worktree and register its workspace in Vibex.",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "required": ["workspaceId", "branchName"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "branchName": { "type": "string" },
                            "baseRef": { "type": ["string", "null"] },
                            "name": { "type": ["string", "null"] },
                            "worktreePath": { "type": ["string", "null"] },
                            "targetWorkspaceId": { "type": ["string", "null"] },
                            "targetBranch": { "type": ["string", "null"] }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_WORKTREE,
            description: "Run post-creation managed worktree operations: rename branch, set readiness, merge preflight/plan/merge, resolve/stage/continue/abort merge conflicts, archive/restore/discard preflight and execution.",
            required_scope: OperatorScope::GitWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action", "workspaceId"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "rename_branch",
                            "set_readiness",
                            "merge_preflight",
                            "merge_plan",
                            "merge",
                            "resolve_conflict",
                            "stage_conflicts",
                            "continue_merge",
                            "abort_merge",
                            "archive_preflight",
                            "archive",
                            "restore_preflight",
                            "restore",
                            "discard_preflight",
                            "discard"
                        ]
                    },
                    "workspaceId": { "type": "string", "description": "Target worktree workspace ID." },
                    "newBranch": { "type": ["string", "null"], "description": "New branch name (required for `rename_branch`)." },
                    "readiness": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeReadinessRequest (required for `set_readiness`).",
                        "required": ["workspaceId", "state"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "state": {
                                "type": "string",
                                "enum": ["working", "reviewing", "ready_to_merge", "merge_queued", "merge_running"]
                            },
                            "expectedSourceHead": { "type": ["string", "null"] },
                            "expectedDirtyFingerprint": { "type": ["string", "null"] },
                            "checks": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "required": ["command", "outcome", "recordedAtMs"],
                                    "properties": {
                                        "command": { "type": "string" },
                                        "outcome": { "type": "string", "enum": ["passed", "failed"] },
                                        "recordedAtMs": { "type": "integer" }
                                    }
                                }
                            }
                        }
                    },
                    "merge": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeMergeRequest (required for `merge_preflight`, `merge_plan`, and `merge`). For `merge`, pass `preflightRevision`, `expectedSourceHead`, and `expectedTargetHead` copied from `merge_preflight`.",
                        "required": ["workspaceId", "sourcePath"],
                        "properties": {
                            "workspaceId": { "type": "string", "description": "Source worktree workspace ID." },
                            "sourcePath": { "type": "string", "description": "Absolute path of the source worktree." },
                            "targetWorkspaceId": { "type": ["string", "null"], "description": "Optional target workspace ID; defaults to the worktree's configured target workspace." },
                            "strategy": {
                                "type": ["string", "null"],
                                "enum": ["no_ff_merge", "rebase_and_merge", null],
                                "default": "no_ff_merge"
                            },
                            "expectedSourceHead": { "type": ["string", "null"], "description": "Required for `merge`; copy `sourceHead` from `merge_preflight`." },
                            "expectedTargetHead": { "type": ["string", "null"], "description": "Required for `merge`; copy `targetHead` from `merge_preflight`." },
                            "preflightRevision": { "type": ["string", "null"], "description": "Required for `merge`; copy `revision` from `merge_preflight`." }
                        }
                    },
                    "operation": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeOperationRequest (required for `continue_merge` and `abort_merge`).",
                        "required": ["operationId", "workspaceId"],
                        "properties": {
                            "operationId": { "type": "string" },
                            "workspaceId": { "type": "string" }
                        }
                    },
                    "resolveConflict": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeConflictResolveRequest (required for `resolve_conflict`).",
                        "required": ["operationId", "workspaceId", "path", "version"],
                        "properties": {
                            "operationId": { "type": "string" },
                            "workspaceId": { "type": "string" },
                            "path": { "type": "string", "description": "Repository-relative conflicted file path." },
                            "version": { "type": "string", "enum": ["target", "source"] }
                        }
                    },
                    "stageConflicts": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeConflictStageRequest (required for `stage_conflicts`).",
                        "required": ["operationId", "workspaceId", "paths"],
                        "properties": {
                            "operationId": { "type": "string" },
                            "workspaceId": { "type": "string" },
                            "paths": { "type": "array", "items": { "type": "string" } }
                        }
                    },
                    "archive": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeArchiveRequest (required for `archive_preflight` and `archive`). For `archive`, copy `revision` -> `preflightRevision` and `sourceHead` -> `expectedHead` from `archive_preflight`.",
                        "required": ["workspaceId", "worktreePath"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "worktreePath": { "type": "string" },
                            "expectedHead": { "type": ["string", "null"], "description": "Required for `archive`; copy `sourceHead` from `archive_preflight`." },
                            "preflightRevision": { "type": ["string", "null"], "description": "Required for `archive`; copy `revision` from `archive_preflight`." }
                        }
                    },
                    "restore": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeRestoreRequest (required for `restore_preflight` and `restore`). For `restore`, copy `revision` -> `preflightRevision` from `restore_preflight`.",
                        "required": ["workspaceId", "worktreeId"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "worktreeId": { "type": "string", "description": "Managed worktree ID (`worktreeId` from `vibex_worktree_snapshot`)." },
                            "preflightRevision": { "type": ["string", "null"], "description": "Required for `restore`; copy `revision` from `restore_preflight`." }
                        }
                    },
                    "discard": {
                        "type": ["object", "null"],
                        "description": "GitWorktreeDiscardRequest (required for `discard_preflight` and `discard`). For `discard`, copy `revision` -> `preflightRevision` and `sourceHead` -> `expectedHead` from `discard_preflight`.",
                        "required": ["workspaceId", "worktreePath", "force"],
                        "properties": {
                            "workspaceId": { "type": "string", "description": "Worktree workspace ID." },
                            "worktreePath": { "type": "string", "description": "Absolute path of the worktree directory to discard." },
                            "force": { "type": "boolean", "description": "Force removal even with uncommitted changes." },
                            "deleteBranch": { "type": "boolean", "default": false, "description": "Also delete the local branch after removing the worktree." },
                            "expectedHead": { "type": ["string", "null"], "description": "Required for `discard`; copy `sourceHead` from `discard_preflight`." },
                            "preflightRevision": { "type": ["string", "null"], "description": "Required for `discard`; copy `revision` from `discard_preflight`." }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: OPEN_PROJECT,
            description: "Add or open a local project directory as a Vibex project and workspace.",
            required_scope: OperatorScope::ProjectsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["rootPath"],
                "properties": {
                    "rootPath": { "type": "string", "description": "Absolute path to the project directory on the host." },
                    "mode": { "type": ["string", "null"], "enum": ["current_checkout", "vibex_worktree", null] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_PROJECT,
            description: "Remove a project (and all its workspaces) or a single workspace record from Vibex.",
            required_scope: OperatorScope::ProjectsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "description": "Provide exactly one of `projectId` or `workspaceId`.",
                "properties": {
                    "projectId": { "type": ["string", "null"] },
                    "workspaceId": { "type": ["string", "null"] },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_RESOURCES,
            description: "List configured MCP servers, Skills, and/or Prompts (filtered by workspaceAllowlist and agentAllowlist).",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["all", "mcp", "skills", "prompts"], "default": "all" },
                    "workspaceId": { "type": ["string", "null"], "description": "Optional workspace filter (global resources are always included unless filtered)." },
                    "agentId": { "type": ["string", "null"], "description": "Optional Agent ID filter for MCP/Skill enablement." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_MCP_SERVER,
            description: "Manage MCP server configurations: create, update, delete, validate, set_agent_matrix, discover local Agent sources, or import discoveries.",
            required_scope: OperatorScope::ResourcesManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "update", "delete", "validate", "set_agent_matrix", "discover", "import"] },
                    "create": mcp_server_create_schema(true, "McpServerCreateRequest payload (required for `create`)."),
                    "update": {
                        "type": ["object", "null"],
                        "description": "McpServerUpdateRequest payload (required for `update`). Only supplied fields are updated.",
                        "required": ["mcpServerId"],
                        "properties": {
                            "mcpServerId": { "type": "string", "description": "Target MCP server ID." },
                            "displayName": { "type": ["string", "null"] },
                            "transportKind": { "type": ["string", "null"], "enum": ["stdio", "http", "sse", null] },
                            "status": { "type": ["string", "null"], "enum": ["enabled", "disabled", null] },
                            "scopeKind": { "type": ["string", "null"], "enum": ["global", "user", "project", "workspace", null] },
                            "projectId": { "type": ["string", "null"] },
                            "workspaceId": { "type": ["string", "null"] },
                            "command": { "type": ["string", "null"] },
                            "args": { "type": ["array", "null"], "items": { "type": "string" } },
                            "env": {
                                "type": ["array", "null"],
                                "items": {
                                    "type": "object",
                                    "required": ["name", "value"],
                                    "properties": {
                                        "name": { "type": "string" },
                                        "value": { "type": "string" }
                                    }
                                }
                            },
                            "url": { "type": ["string", "null"] },
                            "headers": {
                                "type": ["array", "null"],
                                "items": {
                                    "type": "object",
                                    "required": ["name", "value"],
                                    "properties": {
                                        "name": { "type": "string" },
                                        "value": { "type": "string" }
                                    }
                                }
                            },
                            "description": { "type": ["string", "null"] },
                            "tags": { "type": ["array", "null"], "items": { "type": "string" } }
                        }
                    },
                    "mcpServerId": { "type": ["string", "null"], "description": "Target MCP server ID (required for `delete`, `set_agent_matrix`; optional for `validate`)." },
                    "agentMatrix": {
                        "type": ["array", "null"],
                        "items": resource_agent_matrix_item_schema(),
                        "description": "List of `McpServerAgentMatrix` rows (required for `set_agent_matrix`)."
                    },
                    "validate": {
                        "type": ["object", "null"],
                        "description": "McpServerValidateRequest payload (optional for `validate`; provide either `mcpServerId` or `candidate`).",
                        "properties": {
                            "mcpServerId": { "type": ["string", "null"] },
                            "candidate": mcp_server_create_schema(true, "Optional unsaved McpServerCreateRequest candidate to validate.")
                        }
                    },
                    "sourceAgentId": { "type": ["string", "null"], "description": "Optional Agent ID filter for `discover`." },
                    "import": {
                        "type": ["object", "null"],
                        "description": "McpServerImportRequest payload (required for `import`).",
                        "required": ["selections"],
                        "properties": {
                            "selections": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "required": ["discoveryId", "sourceAgentId", "candidate", "enableAgentIds"],
                                    "properties": {
                                        "discoveryId": { "type": "string" },
                                        "sourceAgentId": { "type": "string" },
                                        "candidate": mcp_server_create_schema(false, "Discovered McpServerCreateRequest candidate to import."),
                                        "enableAgentIds": { "type": "array", "items": { "type": "string" } }
                                    }
                                }
                            }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_SKILL,
            description: "Manage Skill resources: create, update, delete, validate, set_agent_matrix, discover local Agent skills, or import discoveries.",
            required_scope: OperatorScope::ResourcesManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "update", "delete", "validate", "set_agent_matrix", "discover", "import"] },
                    "create": skill_create_schema(true, "SkillCreateRequest payload (required for `create`)."),
                    "update": {
                        "type": ["object", "null"],
                        "description": "SkillUpdateRequest payload (required for `update`). Only supplied fields are updated.",
                        "required": ["skillId"],
                        "properties": {
                            "skillId": { "type": "string", "description": "Target Skill ID." },
                            "displayName": { "type": ["string", "null"] },
                            "sourceKind": { "type": ["string", "null"], "enum": ["manual", "git_repo", "local_folder", "marketplace", null] },
                            "status": { "type": ["string", "null"], "enum": ["enabled", "disabled", null] },
                            "scopeKind": { "type": ["string", "null"], "enum": ["global", "user", "project", "workspace", null] },
                            "projectId": { "type": ["string", "null"] },
                            "workspaceId": { "type": ["string", "null"] },
                            "sourceUri": { "type": ["string", "null"] },
                            "description": { "type": ["string", "null"] },
                            "tags": { "type": ["array", "null"], "items": { "type": "string" } },
                            "contentPreview": { "type": ["string", "null"] },
                            "body": { "type": ["string", "null"] }
                        }
                    },
                    "skillId": { "type": ["string", "null"], "description": "Target Skill ID (required for `delete`, `set_agent_matrix`; optional for `validate`)." },
                    "agentMatrix": {
                        "type": ["array", "null"],
                        "items": resource_agent_matrix_item_schema(),
                        "description": "List of `SkillAgentMatrix` rows (required for `set_agent_matrix`)."
                    },
                    "validate": {
                        "type": ["object", "null"],
                        "description": "SkillValidateRequest payload (optional for `validate`; provide either `skillId` or `candidate`).",
                        "properties": {
                            "skillId": { "type": ["string", "null"] },
                            "candidate": skill_create_schema(true, "Optional unsaved SkillCreateRequest candidate to validate.")
                        }
                    },
                    "sourceAgentId": { "type": ["string", "null"], "description": "Optional Agent ID filter for `discover`." },
                    "workspaceId": { "type": ["string", "null"], "description": "Optional workspace ID to scan during `discover`." },
                    "import": {
                        "type": ["object", "null"],
                        "description": "SkillImportRequest payload (required for `import`).",
                        "required": ["selections"],
                        "properties": {
                            "selections": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "required": ["discoveryId", "sourceAgentId", "sourcePath", "displayName", "commandName", "enableAgentIds"],
                                    "properties": {
                                        "discoveryId": { "type": "string" },
                                        "sourceAgentId": { "type": "string" },
                                        "sourcePath": { "type": "string" },
                                        "displayName": { "type": "string" },
                                        "commandName": { "type": "string" },
                                        "description": { "type": ["string", "null"] },
                                        "contentPreview": { "type": ["string", "null"] },
                                        "body": { "type": ["string", "null"] },
                                        "enableAgentIds": { "type": "array", "items": { "type": "string" } }
                                    }
                                }
                            }
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_PROMPT,
            description: "Manage reusable Prompt resources: create, update, delete, or validate.",
            required_scope: OperatorScope::ResourcesManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "update", "delete", "validate"] },
                    "create": prompt_create_schema(true, "PromptCreateRequest payload (required for `create`)."),
                    "update": {
                        "type": ["object", "null"],
                        "description": "PromptUpdateRequest payload (required for `update`). Only supplied fields are updated.",
                        "required": ["promptId"],
                        "properties": {
                            "promptId": { "type": "string", "description": "Target Prompt ID." },
                            "displayName": { "type": ["string", "null"] },
                            "kind": { "type": ["string", "null"], "enum": ["reusable_prompt", "slash_command", "system_snippet", null] },
                            "status": { "type": ["string", "null"], "enum": ["enabled", "disabled", "archived", null] },
                            "scopeKind": { "type": ["string", "null"], "enum": ["global", "user", "project", "workspace", null] },
                            "projectId": { "type": ["string", "null"] },
                            "workspaceId": { "type": ["string", "null"] },
                            "body": { "type": ["string", "null"] },
                            "description": { "type": ["string", "null"] },
                            "tags": { "type": ["array", "null"], "items": { "type": "string" } }
                        }
                    },
                    "promptId": { "type": ["string", "null"], "description": "Target Prompt ID (required for `delete`; optional for `validate`)." },
                    "validate": {
                        "type": ["object", "null"],
                        "description": "PromptValidateRequest payload (optional for `validate`; provide either `promptId` or `candidate`).",
                        "properties": {
                            "promptId": { "type": ["string", "null"] },
                            "candidate": prompt_create_schema(true, "Optional unsaved PromptCreateRequest candidate to validate.")
                        }
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GET_AGENT_QUOTAS,
            description: "Query live subscription usage/quota snapshots for one Agent (`agentId`) or all visible Agents.",
            required_scope: OperatorScope::UsageRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "agentId": { "type": ["string", "null"], "description": "Optional Agent ID; omit to query all allowed Agents." },
                    "forceRefresh": { "type": "boolean", "default": false, "description": "Bypass the short-lived quota cache and query upstream now." }
                }
            }),
        },
        OperatorToolDescriptor {
            name: MANAGE_APP_UPDATE,
            description: "Inspect or drive Vibex application updates (`snapshot`, `check`, `download`, `install`, `restart`) or trigger a graceful runtime restart (`restart_runtime`).",
            required_scope: OperatorScope::SystemManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["snapshot", "check", "download", "install", "restart", "restart_runtime"]
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GET_PREFERENCES,
            description: "Read Vibex behavior, timeline display, session, composer, reactions, terminal, developer, and network proxy preferences (proxy credentials redacted).",
            required_scope: OperatorScope::SystemManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "section": {
                        "type": "string",
                        "enum": ["all", "behavior", "timeline", "session", "composer", "reactions", "terminal", "developer", "network_proxy"],
                        "default": "all"
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_PREFERENCES,
            description: "Update Vibex behavior preferences (timelineDisplay, desktopBehavior, session, composer, messageReactionsEnabled, terminalPreferences, developer, networkProxy) and optionally test the configured network proxy.",
            required_scope: OperatorScope::SystemManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "timelineDisplay": {
                        "type": ["object", "null"],
                        "description": "Live AgentTimelineDisplaySettings (`showAgentGenerationStatus`, `reasoningDisplayMode`, `reasoningExpandedByDefault`, `enhancedCommandExecutionDisplay`, `enhancedFileOperationDisplay`, `autoCollapseToolCalls`)."
                    },
                    "desktopBehavior": {
                        "type": ["object", "null"],
                        "description": "Partial patch for DesktopBehaviorUiState (`closeBehavior`, `startupDestination`, `launchAtLogin`, `notificationsEnabled`, `notifyAgentCompleted`, `notifyAgentNeedsInput`, `notifyAgentFailed`, `showUpdatePrompts`, `autoUpdate`)."
                    },
                    "session": {
                        "type": ["object", "null"],
                        "description": "Partial patch for SessionUiState (`turnPreviewRail`, `newSessionTransport`, `reasoningDisplayMode`, `reasoningExpandedByDefault`, `showAgentGenerationStatus`, `enhancedCommandExecutionDisplay`, `enhancedFileOperationDisplay`, `autoCollapseToolCalls`, `autoContinueEnabledByDefault`, `autoArchiveAfterDays`)."
                    },
                    "composer": {
                        "type": ["object", "null"],
                        "description": "Partial patch for ComposerUiState (`queueSendMode`, `messageSendKey`)."
                    },
                    "messageReactionsEnabled": {
                        "type": ["boolean", "null"],
                        "description": "Toggle message reactions."
                    },
                    "terminalPreferences": {
                        "type": ["object", "null"],
                        "description": "Partial patch for TerminalPreferencesUiState (`shell`, `workingDirectory`, `openMode`)."
                    },
                    "developer": {
                        "type": ["object", "null"],
                        "description": "Partial patch for DeveloperUiState (`showFpsMonitor`, `imChannelsBeta`, `vibexBotBeta`)."
                    },
                    "networkProxy": {
                        "type": ["object", "null"],
                        "description": "Partial patch for NetworkProxyUiState (`mode`: `system`|`direct`|`custom`, `proxyUrl`, `bypass`)."
                    },
                    "testNetworkProxy": {
                        "type": "boolean",
                        "default": false,
                        "description": "When true, test connectivity through `networkProxy` before returning."
                    },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
        OperatorToolDescriptor {
            name: EXPORT_DIAGNOSTICS,
            description: "Export a redaction-verified diagnostic bundle to disk (defaulting to Vibex home `diagnostics.json`) and/or return its metadata and optional bundle JSON.",
            required_scope: OperatorScope::SystemManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "recordLimit": { "type": ["integer", "null"], "minimum": 1, "maximum": 5000, "description": "Optional upper bound on records included per section (1..=5000)." },
                    "includeSmokeReferences": { "type": ["boolean", "null"], "description": "Include smoke-test references if available." },
                    "destinationPath": { "type": ["string", "null"], "description": "Optional absolute output file path (constrained by workspaceAllowlist when configured)." },
                    "writeToDisk": { "type": "boolean", "default": true, "description": "Write the redaction-verified bundle to disk via atomic rename." },
                    "includeBundle": { "type": "boolean", "default": false, "description": "Include the full redacted DiagnosticBundle JSON in the tool response." },
                    "idempotencyKey": { "type": ["string", "null"] }
                }
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert!(
                !preset.scopes().contains(&OperatorScope::GitWrite),
                "preset {preset:?} must not grant git.write by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::ProvidersManage),
                "preset {preset:?} must not grant providers.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::AgentsManage),
                "preset {preset:?} must not grant agents.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::OperatorAdmin),
                "preset {preset:?} must not grant operator.admin by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::RemoteManage),
                "preset {preset:?} must not grant remote.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::TerminalsManage),
                "preset {preset:?} must not grant terminals.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::ImManage),
                "preset {preset:?} must not grant im.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::ProjectsManage),
                "preset {preset:?} must not grant projects.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::ResourcesManage),
                "preset {preset:?} must not grant resources.manage by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::SystemManage),
                "preset {preset:?} must not grant system.manage by default"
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
        assert_eq!(registry.len(), 168);

        let session_id = VibexSessionId::new();
        let workspace_id = WorkspaceId::new();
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

        // Verify schema enum values match exact DTO deserialization
        let delegate_desc = operator_tool_descriptor(tool_names::DELEGATE_SESSION).unwrap();
        let completion_policies =
            delegate_desc.input_schema["properties"]["delegate"]["properties"]["completionPolicy"]
                ["enum"]
                .as_array()
                .unwrap();
        for policy in completion_policies {
            let sample = serde_json::json!({
                "delegate": {
                    "parentSessionId": session_id,
                    "task": "check parity",
                    "completionPolicy": policy
                }
            });
            let _: OperatorDelegateToolRequest =
                serde_json::from_value(sample).expect("completionPolicy enum matches DTO");
        }

        let goal_desc = operator_tool_descriptor(tool_names::CONTROL_GOAL).unwrap();
        for action in goal_desc.input_schema["properties"]["goal"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let sample = serde_json::json!({
                "goal": {
                    "sessionId": session_id,
                    "action": action
                }
            });
            let _: OperatorControlGoalToolRequest =
                serde_json::from_value(sample).expect("goal action enum matches DTO");
        }

        let create_desc = operator_tool_descriptor(tool_names::CREATE_SESSION).unwrap();
        for mode in create_desc.input_schema["properties"]["create"]["properties"]["safety"]
            ["properties"]["permissionMode"]["enum"]
            .as_array()
            .unwrap()
        {
            let sample = serde_json::json!({
                "permissionMode": mode,
                "askOnRisk": false,
                "bypassAllPermissions": false
            });
            let _: crate::AgentSessionSafety =
                serde_json::from_value(sample).expect("permissionMode enum matches DTO");
        }

        let list_auto_desc = operator_tool_descriptor(tool_names::LIST_AUTOMATIONS).unwrap();
        for status in
            list_auto_desc.input_schema["properties"]["list"]["properties"]["status"]["enum"]
                .as_array()
                .unwrap()
        {
            let sample = serde_json::json!({
                "list": {
                    "status": status,
                    "includeDeleted": false
                }
            });
            let _: OperatorListAutomationsToolRequest =
                serde_json::from_value(sample).expect("automation status enum matches DTO");
        }

        let update_auto: OperatorUpdateAutomationToolRequest =
            serde_json::from_value(serde_json::json!({
                "update": { "id": AutomationGraphId::new(), "title": "Renamed" }
            }))
            .expect("partial automation update parses without clear_* booleans");
        assert!(!update_auto.update.clear_description);

        let update_sched: OperatorUpdateScheduledTaskToolRequest =
            serde_json::from_value(serde_json::json!({
                "update": { "id": ScheduledTaskId::new(), "title": "Renamed" }
            }))
            .expect("partial scheduled task update parses without clear_* booleans");
        assert!(!update_sched.update.clear_next_run_at_ms);

        // Verify new sidebar & path mutation DTOs parse from schema-shaped JSON
        let _: OperatorPinSessionToolRequest = serde_json::from_value(serde_json::json!({
            "sessionId": session_id,
            "pinned": true
        }))
        .expect("pin_session DTO parses");
        let _: OperatorCreateFolderToolRequest = serde_json::from_value(serde_json::json!({
            "name": "Backend"
        }))
        .expect("create_folder DTO parses");
        let _: OperatorRenameFolderToolRequest = serde_json::from_value(serde_json::json!({
            "folderId": "folder-1",
            "name": "Core"
        }))
        .expect("rename_folder DTO parses");
        let _: OperatorDeleteFolderToolRequest = serde_json::from_value(serde_json::json!({
            "folderId": "folder-1"
        }))
        .expect("delete_folder DTO parses");
        let _: OperatorMoveSidebarItemsToolRequest = serde_json::from_value(serde_json::json!({
            "items": [{ "kind": "session", "id": session_id.to_string() }],
            "anchor": { "kind": "folder", "id": "folder-1" },
            "position": "into"
        }))
        .expect("move_sidebar_items DTO parses");
        let _: OperatorCreateDirectoryToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "path": "src/new_dir"
        }))
        .expect("create_directory DTO parses");
        let _: OperatorRenamePathToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "path": "src/a.rs",
            "newPath": "src/b.rs",
            "overwrite": false
        }))
        .expect("rename_path DTO parses");
        let _: OperatorDeletePathToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "path": "src/old_dir",
            "recursive": true
        }))
        .expect("delete_path DTO parses");

        // Verify new Git read & write DTOs parse from schema-shaped JSON
        let _: crate::GitCommitDetailRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "commitHash": "HEAD"
        }))
        .expect("git_commit_detail DTO parses");
        let _: crate::GitBlameRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "path": "README.md",
            "startLine": 1,
            "endLine": 10
        }))
        .expect("git_blame DTO parses");
        let _: OperatorGitStageToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "paths": ["src/lib.rs"]
        }))
        .expect("git_stage DTO parses");
        let _: OperatorGitCommitToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "message": "feat: commit"
        }))
        .expect("git_commit DTO parses");
        let _: OperatorGitBranchCreateToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "name": "feat/test",
            "checkout": true
        }))
        .expect("git_branch_create DTO parses");
        let _: OperatorGitBranchCheckoutToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "name": "main"
        }))
        .expect("git_branch_checkout DTO parses");

        let remote_desc = operator_tool_descriptor(tool_names::GIT_REMOTE_ACTION).unwrap();
        for kind in remote_desc.input_schema["properties"]["kind"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorGitRemoteActionToolRequest = serde_json::from_value(serde_json::json!({
                "workspaceId": workspace_id,
                "kind": kind
            }))
            .expect("git_remote_action kind enum matches DTO");
        }
        for strategy in remote_desc.input_schema["properties"]["pullStrategy"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorGitRemoteActionToolRequest = serde_json::from_value(serde_json::json!({
                "workspaceId": workspace_id,
                "kind": "pull",
                "pullStrategy": strategy
            }))
            .expect("git_remote_action pullStrategy enum matches DTO");
        }

        let merge_desc = operator_tool_descriptor(tool_names::GIT_MERGE).unwrap();
        for action in merge_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorGitMergeToolRequest = serde_json::from_value(serde_json::json!({
                "workspaceId": workspace_id,
                "action": action,
                "sourceRef": "main"
            }))
            .expect("git_merge action enum matches DTO");
        }

        let rebase_desc = operator_tool_descriptor(tool_names::GIT_REBASE).unwrap();
        for action in rebase_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorGitRebaseToolRequest = serde_json::from_value(serde_json::json!({
                "workspaceId": workspace_id,
                "action": action,
                "ontoRef": "main"
            }))
            .expect("git_rebase action enum matches DTO");
        }

        let stash_desc = operator_tool_descriptor(tool_names::GIT_STASH).unwrap();
        for action in stash_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorGitStashToolRequest = serde_json::from_value(serde_json::json!({
                "workspaceId": workspace_id,
                "action": action
            }))
            .expect("git_stash action enum matches DTO");
        }

        // Verify Provider & Model Route CRUD DTOs parse from schema-shaped JSON
        let _: OperatorListProvidersToolRequest = serde_json::from_value(serde_json::json!({
            "includeHidden": true,
            "agentId": "codex"
        }))
        .expect("list_providers DTO parses");
        let _: OperatorDeleteModelProviderToolRequest = serde_json::from_value(serde_json::json!({
            "modelProviderProfileId": ModelProviderProfileId::new()
        }))
        .expect("delete_model_provider DTO parses");
        let _: OperatorModelProviderRefRequest = serde_json::from_value(serde_json::json!({
            "modelProviderProfileId": ModelProviderProfileId::new()
        }))
        .expect("model_provider_ref DTO parses");
        let _: OperatorDeleteProviderProfileToolRequest =
            serde_json::from_value(serde_json::json!({
                "providerProfileId": ProviderProfileId::new()
            }))
            .expect("delete_provider_profile DTO parses");
        let _: OperatorDeleteModelRouteToolRequest = serde_json::from_value(serde_json::json!({
            "modelRouteId": ModelRouteId::new()
        }))
        .expect("delete_model_route DTO parses");
        let bind_route_desc = operator_tool_descriptor(tool_names::BIND_MODEL_ROUTE).unwrap();
        for action in bind_route_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorBindModelRouteToolRequest = serde_json::from_value(serde_json::json!({
                "action": action,
                "agentId": "codex",
                "modelRouteId": ModelRouteId::new(),
                "makeDefault": false
            }))
            .expect("bind_model_route action enum matches DTO");
        }
        let _: OperatorSetAgentModelSourceDefaultToolRequest =
            serde_json::from_value(serde_json::json!({
                "agentId": "codex",
                "source": null
            }))
            .expect("set_agent_model_source_default DTO parses");

        // Verify Agent lifecycle & auth DTOs parse from schema-shaped JSON
        let _: OperatorListAgentsToolRequest = serde_json::from_value(serde_json::json!({
            "includeDisabled": true,
            "refreshDiscovery": false
        }))
        .expect("list_agents DTO parses");
        let _: OperatorDeleteCustomAgentToolRequest = serde_json::from_value(serde_json::json!({
            "agentId": "custom-acp"
        }))
        .expect("delete_custom_agent DTO parses");
        let install_desc = operator_tool_descriptor(tool_names::MANAGE_AGENT_INSTALL).unwrap();
        for action in install_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageAgentInstallToolRequest =
                serde_json::from_value(serde_json::json!({
                    "agentId": "codex",
                    "action": action
                }))
                .expect("manage_agent_install action enum matches DTO");
        }
        let _: OperatorAgentAuthStatusToolRequest = serde_json::from_value(serde_json::json!({
            "agentId": "codex",
            "refreshMethods": false
        }))
        .expect("agent_auth_status DTO parses");
        let _: OperatorAgentAuthLoginToolRequest = serde_json::from_value(serde_json::json!({
            "agentId": "codex",
            "methodId": "oauth"
        }))
        .expect("agent_auth_login DTO parses");
        let auth_action_desc = operator_tool_descriptor(tool_names::AGENT_AUTH_ACTION).unwrap();
        for action in auth_action_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorAgentAuthActionToolRequest = serde_json::from_value(serde_json::json!({
                "action": action,
                "agentId": "codex"
            }))
            .expect("agent_auth_action action enum matches DTO");
        }

        // Verify Operator self-management DTOs parse from schema-shaped JSON
        let principal_id = OperatorPrincipalId::new();
        let _: OperatorUpdateConfigToolRequest = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "listenPort": 8766
        }))
        .expect("operator_update_config DTO parses");
        let _: OperatorPrincipalIdToolRequest = serde_json::from_value(serde_json::json!({
            "principalId": principal_id
        }))
        .expect("operator_principal_id DTO parses");
        let _: OperatorIssueTokenToolRequest = serde_json::from_value(serde_json::json!({
            "displayName": "Scoped Worker",
            "preset": "operator",
            "ttlDays": 14,
            "approvalPolicy": {
                "rules": [],
                "defaultDecision": "allow",
                "elicitationDecision": "allow"
            }
        }))
        .expect("operator_issue_token DTO parses");
        let _: OperatorUpdatePrincipalRequest = serde_json::from_value(serde_json::json!({
            "principalId": principal_id,
            "displayName": "Renamed",
            "webhookUrl": "https://example.com/hook"
        }))
        .expect("operator_update_principal DTO parses");
        let _: OperatorRotateTokenRequest = serde_json::from_value(serde_json::json!({
            "principalId": principal_id,
            "overlapSeconds": 60,
            "extendTtlDays": 30
        }))
        .expect("operator_rotate_token DTO parses");
        let _: OperatorAuditListRequest = serde_json::from_value(serde_json::json!({
            "principalId": principal_id,
            "limit": 50
        }))
        .expect("operator_list_audit DTO parses");

        // Verify Remote instance & cross-instance session clone DTOs parse from schema-shaped JSON
        let remote_inst_desc =
            operator_tool_descriptor(tool_names::MANAGE_REMOTE_INSTANCE).unwrap();
        for action in remote_inst_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageRemoteInstanceToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": action,
                    "instanceId": "local"
                }))
                .expect("manage_remote_instance action enum matches DTO");
        }
        let ssh_desc = operator_tool_descriptor(tool_names::MANAGE_SSH_CONNECTION).unwrap();
        for action in ssh_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageSshConnectionToolRequest =
                serde_json::from_value(serde_json::json!({ "action": action }))
                    .expect("manage_ssh_connection action enum matches DTO");
        }
        let wsl_desc = operator_tool_descriptor(tool_names::MANAGE_WSL_CONNECTION).unwrap();
        for action in wsl_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageWslConnectionToolRequest =
                serde_json::from_value(serde_json::json!({ "action": action }))
                    .expect("manage_wsl_connection action enum matches DTO");
        }
        let clone_desc = operator_tool_descriptor(tool_names::CLONE_SESSIONS).unwrap();
        for scope in clone_desc.input_schema["properties"]["scope"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorCloneSessionsToolRequest = serde_json::from_value(serde_json::json!({
                "scope": scope,
                "sessionIds": [session_id],
                "targetWorkspaceId": workspace_id
            }))
            .expect("clone_sessions scope enum matches DTO");
        }
        let _: OperatorExportSessionCloneBundleToolRequest =
            serde_json::from_value(serde_json::json!({
                "sessionIds": [session_id],
                "includeNativeArtifacts": true
            }))
            .expect("export_session_clone_bundle DTO parses");
        let _: OperatorImportSessionCloneBundleToolRequest =
            serde_json::from_value(serde_json::json!({
                "targetWorkspaceId": workspace_id
            }))
            .expect("import_session_clone_bundle DTO parses");
        let artifact_desc =
            operator_tool_descriptor(tool_names::TRANSFER_SESSION_CLONE_ARTIFACT).unwrap();
        for action in artifact_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorTransferSessionCloneArtifactToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": action,
                    "transferId": uuid::Uuid::new_v4().to_string(),
                    "chunkIndex": 0
                }))
                .expect("transfer_session_clone_artifact action enum matches DTO");
        }

        let terminal_id = crate::TerminalId::new();
        let _: OperatorListTerminalsToolRequest =
            serde_json::from_value(serde_json::json!({ "workspaceId": workspace_id }))
                .expect("list_terminals DTO parses");
        let _: OperatorReadTerminalOutputToolRequest = serde_json::from_value(serde_json::json!({
            "terminalId": terminal_id,
            "sinceSequence": 1,
            "maxChunks": 50
        }))
        .expect("read_terminal_output DTO parses");
        let _: OperatorCreateTerminalToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "rows": 30,
            "cols": 120
        }))
        .expect("create_terminal DTO parses");
        let _: OperatorSendTerminalInputToolRequest = serde_json::from_value(serde_json::json!({
            "terminalId": terminal_id,
            "data": "echo hi",
            "appendNewline": true
        }))
        .expect("send_terminal_input DTO parses");
        let _: OperatorResizeTerminalToolRequest = serde_json::from_value(serde_json::json!({
            "terminalId": terminal_id,
            "rows": 40,
            "cols": 100
        }))
        .expect("resize_terminal DTO parses");
        let _: OperatorCloseTerminalToolRequest =
            serde_json::from_value(serde_json::json!({ "terminalId": terminal_id }))
                .expect("close_terminal DTO parses");
        let _: OperatorRestartTerminalToolRequest = serde_json::from_value(serde_json::json!({
            "terminalId": terminal_id,
            "shell": "/bin/bash"
        }))
        .expect("restart_terminal DTO parses");

        let perm_desc = operator_tool_descriptor(tool_names::RESOLVE_PERMISSION).unwrap();
        assert_eq!(
            perm_desc.input_schema["properties"]["resolve"]["required"],
            serde_json::json!(["sessionId", "requestId", "resolution"])
        );
        let req_id = RequestId::new();
        let nested_perm: OperatorResolvePermissionToolRequest =
            serde_json::from_value(serde_json::json!({
                "resolve": {
                    "sessionId": session_id,
                    "requestId": req_id,
                    "resolution": {
                        "requestId": req_id,
                        "sessionId": session_id,
                        "response": "approve",
                        "responderDeviceId": null,
                        "providerResolutionId": null,
                        "note": "approved via schema",
                        "resolvedAtMs": 0
                    }
                }
            }))
            .expect("nested resolve.resolution PermissionResolution parses");
        assert!(nested_perm.resolve.is_some());

        let elicit_desc = operator_tool_descriptor(tool_names::RESOLVE_ELICITATION).unwrap();
        assert_eq!(
            elicit_desc.input_schema["properties"]["resolve"]["required"],
            serde_json::json!(["sessionId", "requestId", "resolution"])
        );
        let nested_elicit: OperatorResolveElicitationToolRequest =
            serde_json::from_value(serde_json::json!({
                "resolve": {
                    "sessionId": session_id,
                    "requestId": req_id,
                    "resolution": {
                        "requestId": req_id,
                        "sessionId": session_id,
                        "action": "accept",
                        "answers": {
                            "branch": { "type": "string", "value": "main" }
                        },
                        "responderDeviceId": null,
                        "resolvedAtMs": 0
                    }
                }
            }))
            .expect("nested resolve.resolution ElicitationResolution parses");
        assert!(nested_elicit.resolve.is_some());

        // Verify IM channel & mobile pairing/device DTOs parse from schema-shaped JSON
        let channel_id = ImChannelId::new();
        let _: OperatorListImChannelsToolRequest =
            serde_json::from_value(serde_json::json!({ "includeDetails": true }))
                .expect("list_im_channels DTO parses");
        let _: OperatorCreateImChannelToolRequest = serde_json::from_value(serde_json::json!({
            "draft": {
                "displayName": "Ops Telegram",
                "config": { "kind": "telegram", "chatId": "-100123456" },
                "eventFilter": ["turn_complete"],
                "locale": "en"
            },
            "botToken": "123456:TEST",
            "enabled": true
        }))
        .expect("create_im_channel DTO parses");
        let _: OperatorUpdateImChannelToolRequest = serde_json::from_value(serde_json::json!({
            "channelId": channel_id,
            "enabled": false,
            "clearLocale": true
        }))
        .expect("update_im_channel DTO parses");
        let _: OperatorDeleteImChannelToolRequest =
            serde_json::from_value(serde_json::json!({ "channelId": channel_id }))
                .expect("delete_im_channel DTO parses");
        let _: OperatorTestImChannelToolRequest =
            serde_json::from_value(serde_json::json!({ "channelId": channel_id }))
                .expect("test_im_channel DTO parses");
        let im_pairing_desc = operator_tool_descriptor(tool_names::MANAGE_IM_PAIRING).unwrap();
        for action in im_pairing_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageImPairingToolRequest = serde_json::from_value(serde_json::json!({
                "action": action,
                "channelId": channel_id
            }))
            .expect("manage_im_pairing action enum matches DTO");
        }
        let _: OperatorRemotePairingStatusToolRequest = serde_json::from_value(serde_json::json!({
            "offerId": req_id,
            "includeAudit": true,
            "auditLimit": 20
        }))
        .expect("remote_pairing_status DTO parses");
        let remote_pairing_desc =
            operator_tool_descriptor(tool_names::MANAGE_REMOTE_PAIRING).unwrap();
        for action in remote_pairing_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageRemotePairingToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": action,
                    "permissionLevel": "full_control",
                    "method": "direct"
                }))
                .expect("manage_remote_pairing action enum matches DTO");
        }
        let _: OperatorListPairedDevicesToolRequest = serde_json::from_value(serde_json::json!({
            "status": "active",
            "includeAudit": true,
            "auditLimit": 25
        }))
        .expect("list_paired_devices DTO parses");
        let device_id = DeviceId::new();
        let paired_device_desc =
            operator_tool_descriptor(tool_names::MANAGE_PAIRED_DEVICE).unwrap();
        for action in paired_device_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManagePairedDeviceToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": action,
                    "deviceId": device_id,
                    "displayName": "iPhone"
                }))
                .expect("manage_paired_device action enum matches DTO");
        }

        // Verify worktree & project DTOs parse from schema-shaped JSON
        let _: OperatorListWorktreesToolRequest =
            serde_json::from_value(serde_json::json!({ "workspaceId": workspace_id }))
                .expect("list_worktrees DTO parses");
        let _: OperatorWorktreeSnapshotToolRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace_id,
            "includeReadiness": true
        }))
        .expect("worktree_snapshot DTO parses");
        let _: OperatorCreateWorktreeToolRequest = serde_json::from_value(serde_json::json!({
            "create": {
                "workspaceId": workspace_id,
                "branchName": "feat/test"
            }
        }))
        .expect("create_worktree DTO parses");
        let manage_wt_desc = operator_tool_descriptor(tool_names::MANAGE_WORKTREE).unwrap();
        let wt_props = &manage_wt_desc.input_schema["properties"];
        for action in wt_props["action"]["enum"].as_array().unwrap() {
            let _: OperatorManageWorktreeToolRequest = serde_json::from_value(serde_json::json!({
                "action": action,
                "workspaceId": workspace_id
            }))
            .expect("manage_worktree action enum matches DTO");
        }
        for state in wt_props["readiness"]["properties"]["state"]["enum"]
            .as_array()
            .unwrap()
        {
            for outcome in wt_props["readiness"]["properties"]["checks"]["items"]["properties"]
                ["outcome"]["enum"]
                .as_array()
                .unwrap()
            {
                let parsed: OperatorManageWorktreeToolRequest =
                    serde_json::from_value(serde_json::json!({
                        "action": "set_readiness",
                        "workspaceId": workspace_id,
                        "readiness": {
                            "workspaceId": workspace_id,
                            "state": state,
                            "expectedSourceHead": "abc123",
                            "expectedDirtyFingerprint": "clean",
                            "checks": [{
                                "command": "cargo test",
                                "outcome": outcome,
                                "recordedAtMs": 1234
                            }]
                        }
                    }))
                    .expect("manage_worktree readiness schema matches DTO");
                assert!(parsed.readiness.is_some());
            }
        }
        for strategy in wt_props["merge"]["properties"]["strategy"]["enum"]
            .as_array()
            .unwrap()
        {
            let parsed: OperatorManageWorktreeToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": "merge",
                    "workspaceId": workspace_id,
                    "merge": {
                        "workspaceId": workspace_id,
                        "sourcePath": "/srv/wt",
                        "targetWorkspaceId": workspace_id,
                        "strategy": strategy,
                        "expectedSourceHead": "aaa",
                        "expectedTargetHead": "bbb",
                        "preflightRevision": "worktree-preflight-v1:1"
                    }
                }))
                .expect("manage_worktree merge schema matches DTO");
            assert!(parsed.merge.is_some());
        }
        let op_id = crate::RequestId::new();
        let parsed_op: OperatorManageWorktreeToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "continue_merge",
                "workspaceId": workspace_id,
                "operation": {
                    "operationId": op_id,
                    "workspaceId": workspace_id
                }
            }))
            .expect("manage_worktree operation schema matches DTO");
        assert!(parsed_op.operation.is_some());
        for version in wt_props["resolveConflict"]["properties"]["version"]["enum"]
            .as_array()
            .unwrap()
        {
            let parsed: OperatorManageWorktreeToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": "resolve_conflict",
                    "workspaceId": workspace_id,
                    "resolveConflict": {
                        "operationId": op_id,
                        "workspaceId": workspace_id,
                        "path": "src/lib.rs",
                        "version": version
                    }
                }))
                .expect("manage_worktree resolveConflict schema matches DTO");
            assert!(parsed.resolve_conflict.is_some());
        }
        let parsed_stage: OperatorManageWorktreeToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "stage_conflicts",
                "workspaceId": workspace_id,
                "stageConflicts": {
                    "operationId": op_id,
                    "workspaceId": workspace_id,
                    "paths": ["src/lib.rs"]
                }
            }))
            .expect("manage_worktree stageConflicts schema matches DTO");
        assert!(parsed_stage.stage_conflicts.is_some());
        let parsed_archive: OperatorManageWorktreeToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "archive",
                "workspaceId": workspace_id,
                "archive": {
                    "workspaceId": workspace_id,
                    "worktreePath": "/srv/wt",
                    "expectedHead": "abc123",
                    "preflightRevision": "worktree-preflight-v1:2"
                }
            }))
            .expect("manage_worktree archive schema matches DTO");
        assert_eq!(
            parsed_archive.archive.unwrap().expected_head.as_deref(),
            Some("abc123")
        );
        let parsed_restore: OperatorManageWorktreeToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "restore",
                "workspaceId": workspace_id,
                "restore": {
                    "workspaceId": workspace_id,
                    "worktreeId": crate::RequestId::new(),
                    "preflightRevision": "worktree-preflight-v1:3"
                }
            }))
            .expect("manage_worktree restore schema matches DTO");
        assert!(parsed_restore.restore.is_some());
        let parsed_discard: OperatorManageWorktreeToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "discard",
                "workspaceId": workspace_id,
                "discard": {
                    "workspaceId": workspace_id,
                    "worktreePath": "/srv/wt",
                    "force": true,
                    "deleteBranch": true,
                    "expectedHead": "abc123",
                    "preflightRevision": "worktree-preflight-v1:4"
                }
            }))
            .expect("manage_worktree discard schema matches DTO");
        let discard = parsed_discard.discard.unwrap();
        assert_eq!(discard.expected_head.as_deref(), Some("abc123"));
        assert!(discard.delete_branch);
        let parsed_discard_alias: OperatorManageWorktreeToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "discard",
                "workspaceId": workspace_id,
                "discard": {
                    "workspaceId": workspace_id,
                    "worktreePath": "/srv/wt",
                    "force": false,
                    "expectedSourceHead": "def456",
                    "preflightRevision": "worktree-preflight-v1:5"
                }
            }))
            .expect("manage_worktree discard accepts expectedSourceHead alias");
        assert_eq!(
            parsed_discard_alias
                .discard
                .unwrap()
                .expected_head
                .as_deref(),
            Some("def456")
        );
        let _: OperatorOpenProjectToolRequest = serde_json::from_value(serde_json::json!({
            "rootPath": "/srv/repo",
            "mode": "current_checkout"
        }))
        .expect("open_project DTO parses");
        let _: OperatorDeleteProjectToolRequest = serde_json::from_value(serde_json::json!({
            "projectId": crate::ProjectId::new()
        }))
        .expect("delete_project DTO parses");

        let list_res_desc = operator_tool_descriptor(tool_names::LIST_RESOURCES).unwrap();
        for kind in list_res_desc.input_schema["properties"]["kind"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorListResourcesToolRequest = serde_json::from_value(serde_json::json!({
                "kind": kind,
                "workspaceId": workspace_id,
                "agentId": "codex"
            }))
            .expect("list_resources kind enum matches DTO");
        }
        let mcp_desc = operator_tool_descriptor(tool_names::MANAGE_MCP_SERVER).unwrap();
        let mcp_props = &mcp_desc.input_schema["properties"];
        for action in mcp_props["action"]["enum"].as_array().unwrap() {
            let _: OperatorManageMcpServerToolRequest = serde_json::from_value(serde_json::json!({
                "action": action
            }))
            .expect("manage_mcp_server action enum matches DTO");
        }
        let mcp_create_props = &mcp_props["create"]["properties"];
        for transport in mcp_create_props["transportKind"]["enum"]
            .as_array()
            .unwrap()
        {
            for status in mcp_create_props["status"]["enum"].as_array().unwrap() {
                for scope in mcp_create_props["scopeKind"]["enum"].as_array().unwrap() {
                    let parsed: OperatorManageMcpServerToolRequest =
                        serde_json::from_value(serde_json::json!({
                            "action": "create",
                            "create": {
                                "displayName": "Test MCP",
                                "transportKind": transport,
                                "status": status,
                                "scopeKind": scope,
                                "command": "npx",
                                "url": "https://example.invalid/mcp"
                            }
                        }))
                        .expect("manage_mcp_server minimal create schema matches DTO");
                    assert!(parsed.create.is_some());
                }
            }
        }
        let mcp_secret_props = &mcp_create_props["secretReferences"]["items"]["properties"];
        for secret_kind in mcp_secret_props["secretKind"]["enum"].as_array().unwrap() {
            for backend in mcp_secret_props["backend"]["enum"].as_array().unwrap() {
                for setup_state in mcp_secret_props["setupState"]["enum"].as_array().unwrap() {
                    for target in mcp_secret_props["target"]["enum"].as_array().unwrap() {
                        let parsed: OperatorManageMcpServerToolRequest =
                            serde_json::from_value(serde_json::json!({
                                "action": "create",
                                "create": {
                                    "displayName": "Full MCP",
                                    "transportKind": "stdio",
                                    "status": "enabled",
                                    "scopeKind": "workspace",
                                    "projectId": crate::ProjectId::new(),
                                    "workspaceId": workspace_id,
                                    "command": "npx",
                                    "args": ["-y", "example-mcp"],
                                    "env": [{ "name": "TOKEN", "value": "x" }],
                                    "url": null,
                                    "headers": [{ "name": "X-Test", "value": "1" }],
                                    "description": "demo",
                                    "tags": ["ops"],
                                    "secretReferences": [{
                                        "secretKind": secret_kind,
                                        "backend": backend,
                                        "setupState": setup_state,
                                        "lookupKey": "env:TOKEN",
                                        "displayLabel": "Token",
                                        "redactedHint": "tok***",
                                        "target": target
                                    }],
                                    "providerMatrix": [{
                                        "providerKind": "codex",
                                        "enabled": true,
                                        "updatedAtMs": 1000
                                    }]
                                }
                            }))
                            .expect("manage_mcp_server full create schema matches DTO");
                        assert!(parsed.create.is_some());
                    }
                }
            }
        }
        let mcp_id = crate::McpServerId::new();
        let parsed_mcp_update: OperatorManageMcpServerToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "update",
                "update": {
                    "mcpServerId": mcp_id,
                    "displayName": "Updated MCP",
                    "transportKind": "http",
                    "status": "disabled",
                    "scopeKind": "global",
                    "url": "https://example.invalid/mcp",
                    "headers": [{ "name": "Authorization", "value": "Bearer x" }],
                    "tags": ["v2"]
                }
            }))
            .expect("manage_mcp_server update schema matches DTO");
        assert!(parsed_mcp_update.update.is_some());
        for source_kind in mcp_props["agentMatrix"]["items"]["properties"]["sourceKind"]["enum"]
            .as_array()
            .unwrap()
        {
            let parsed: OperatorManageMcpServerToolRequest =
                serde_json::from_value(serde_json::json!({
                    "action": "set_agent_matrix",
                    "mcpServerId": mcp_id,
                    "agentMatrix": [{
                        "agentId": "codex",
                        "enabled": true,
                        "sourceKind": source_kind,
                        "updatedAtMs": 1234
                    }]
                }))
                .expect("manage_mcp_server agentMatrix schema matches DTO");
            assert!(parsed.agent_matrix.is_some());
        }
        let parsed_mcp_validate: OperatorManageMcpServerToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "validate",
                "validate": {
                    "mcpServerId": mcp_id,
                    "candidate": {
                        "displayName": "Cand MCP",
                        "transportKind": "stdio",
                        "status": "enabled",
                        "scopeKind": "user",
                        "command": "node"
                    }
                }
            }))
            .expect("manage_mcp_server validate schema matches DTO");
        assert!(parsed_mcp_validate.validate.is_some());
        let parsed_mcp_import: OperatorManageMcpServerToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "import",
                "import": {
                    "selections": [{
                        "discoveryId": "disc_1",
                        "sourceAgentId": "claude",
                        "candidate": {
                            "displayName": "Imported MCP",
                            "transportKind": "stdio",
                            "status": "enabled",
                            "scopeKind": "user",
                            "command": "uvx"
                        },
                        "enableAgentIds": ["claude", "codex"]
                    }]
                }
            }))
            .expect("manage_mcp_server import schema matches DTO");
        assert!(parsed_mcp_import.import.is_some());

        let skill_desc = operator_tool_descriptor(tool_names::MANAGE_SKILL).unwrap();
        let skill_props = &skill_desc.input_schema["properties"];
        for action in skill_props["action"]["enum"].as_array().unwrap() {
            let _: OperatorManageSkillToolRequest = serde_json::from_value(serde_json::json!({
                "action": action
            }))
            .expect("manage_skill action enum matches DTO");
        }
        let skill_create_props = &skill_props["create"]["properties"];
        for source_kind in skill_create_props["sourceKind"]["enum"].as_array().unwrap() {
            for status in skill_create_props["status"]["enum"].as_array().unwrap() {
                for scope in skill_create_props["scopeKind"]["enum"].as_array().unwrap() {
                    let parsed: OperatorManageSkillToolRequest =
                        serde_json::from_value(serde_json::json!({
                            "action": "create",
                            "create": {
                                "displayName": "Test Skill",
                                "sourceKind": source_kind,
                                "status": status,
                                "scopeKind": scope,
                                "body": "Follow best practices."
                            }
                        }))
                        .expect("manage_skill minimal create schema matches DTO");
                    assert!(parsed.create.is_some());
                }
            }
        }
        let skill_id = crate::SkillId::new();
        let parsed_skill_update: OperatorManageSkillToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "update",
                "update": {
                    "skillId": skill_id,
                    "displayName": "Updated Skill",
                    "sourceKind": "manual",
                    "status": "disabled",
                    "scopeKind": "project",
                    "description": "desc",
                    "tags": ["rust"],
                    "body": "Updated instructions"
                }
            }))
            .expect("manage_skill update schema matches DTO");
        assert!(parsed_skill_update.update.is_some());
        let parsed_skill_matrix: OperatorManageSkillToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "set_agent_matrix",
                "skillId": skill_id,
                "agentMatrix": [{
                    "agentId": "codex",
                    "enabled": true,
                    "sourceKind": "manual",
                    "updatedAtMs": 1234
                }]
            }))
            .expect("manage_skill agentMatrix schema matches DTO");
        assert!(parsed_skill_matrix.agent_matrix.is_some());
        let parsed_skill_validate: OperatorManageSkillToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "validate",
                "validate": {
                    "skillId": skill_id,
                    "candidate": {
                        "displayName": "Cand Skill",
                        "sourceKind": "manual",
                        "status": "enabled",
                        "scopeKind": "global",
                        "body": "Body"
                    }
                }
            }))
            .expect("manage_skill validate schema matches DTO");
        assert!(parsed_skill_validate.validate.is_some());
        let parsed_skill_import: OperatorManageSkillToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "import",
                "import": {
                    "selections": [{
                        "discoveryId": "disc_skill_1",
                        "sourceAgentId": "codex",
                        "sourcePath": "/srv/skills/demo/SKILL.md",
                        "displayName": "Demo Skill",
                        "commandName": "demo",
                        "description": "demo",
                        "body": "# Demo",
                        "enableAgentIds": ["codex"]
                    }]
                }
            }))
            .expect("manage_skill import schema matches DTO");
        assert!(parsed_skill_import.import.is_some());

        let prompt_desc = operator_tool_descriptor(tool_names::MANAGE_PROMPT).unwrap();
        let prompt_props = &prompt_desc.input_schema["properties"];
        for action in prompt_props["action"]["enum"].as_array().unwrap() {
            let _: OperatorManagePromptToolRequest = serde_json::from_value(serde_json::json!({
                "action": action
            }))
            .expect("manage_prompt action enum matches DTO");
        }
        let prompt_create_props = &prompt_props["create"]["properties"];
        for kind in prompt_create_props["kind"]["enum"].as_array().unwrap() {
            for status in prompt_create_props["status"]["enum"].as_array().unwrap() {
                for scope in prompt_create_props["scopeKind"]["enum"].as_array().unwrap() {
                    let parsed: OperatorManagePromptToolRequest =
                        serde_json::from_value(serde_json::json!({
                            "action": "create",
                            "create": {
                                "displayName": "Test Prompt",
                                "kind": kind,
                                "status": status,
                                "scopeKind": scope,
                                "body": "Summarize the diff."
                            }
                        }))
                        .expect("manage_prompt minimal create schema matches DTO");
                    assert!(parsed.create.is_some());
                }
            }
        }
        let prompt_id = crate::PromptId::new();
        let parsed_prompt_update: OperatorManagePromptToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "update",
                "update": {
                    "promptId": prompt_id,
                    "displayName": "Updated Prompt",
                    "kind": "slash_command",
                    "status": "archived",
                    "scopeKind": "workspace",
                    "workspaceId": workspace_id,
                    "body": "Review carefully.",
                    "description": "desc",
                    "tags": ["review"]
                }
            }))
            .expect("manage_prompt update schema matches DTO");
        assert!(parsed_prompt_update.update.is_some());
        let parsed_prompt_validate: OperatorManagePromptToolRequest =
            serde_json::from_value(serde_json::json!({
                "action": "validate",
                "validate": {
                    "promptId": prompt_id,
                    "candidate": {
                        "displayName": "Cand Prompt",
                        "kind": "system_snippet",
                        "status": "enabled",
                        "scopeKind": "user",
                        "body": "Always explain tradeoffs."
                    }
                }
            }))
            .expect("manage_prompt validate schema matches DTO");
        assert!(parsed_prompt_validate.validate.is_some());
        let _: OperatorGetAgentQuotasToolRequest = serde_json::from_value(serde_json::json!({
            "agentId": "codex",
            "forceRefresh": true
        }))
        .expect("get_agent_quotas DTO parses");

        let app_update_desc = operator_tool_descriptor(tool_names::MANAGE_APP_UPDATE).unwrap();
        for action in app_update_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorManageAppUpdateToolRequest = serde_json::from_value(serde_json::json!({
                "action": action
            }))
            .expect("manage_app_update action enum matches DTO");
        }
        let get_pref_desc = operator_tool_descriptor(tool_names::GET_PREFERENCES).unwrap();
        for section in get_pref_desc.input_schema["properties"]["section"]["enum"]
            .as_array()
            .unwrap()
        {
            let _: OperatorGetPreferencesToolRequest = serde_json::from_value(serde_json::json!({
                "section": section
            }))
            .expect("get_preferences section enum matches DTO");
        }
        let _: OperatorUpdatePreferencesToolRequest = serde_json::from_value(serde_json::json!({
            "timelineDisplay": {
                "showAgentGenerationStatus": true,
                "reasoningDisplayMode": "timeline",
                "reasoningExpandedByDefault": false,
                "enhancedCommandExecutionDisplay": true,
                "enhancedFileOperationDisplay": true,
                "autoCollapseToolCalls": false
            },
            "messageReactionsEnabled": false,
            "networkProxy": {
                "mode": "direct"
            },
            "testNetworkProxy": true
        }))
        .expect("update_preferences DTO parses");
        let parsed_diag: OperatorExportDiagnosticsToolRequest =
            serde_json::from_value(serde_json::json!({
                "recordLimit": 100,
                "includeSmokeReferences": true,
                "destinationPath": "/srv/allowed/diag.json",
                "includeBundle": true
            }))
            .expect("export_diagnostics DTO parses");
        assert!(parsed_diag.write_to_disk);

        let custom_agent_desc = operator_tool_descriptor(tool_names::CREATE_CUSTOM_AGENT).unwrap();
        let create_cmd_schema =
            &custom_agent_desc.input_schema["properties"]["create"]["properties"]["command"];
        assert!(create_cmd_schema["properties"].get("command").is_some());
        assert!(create_cmd_schema["properties"].get("args").is_some());
        let parsed_custom_min: OperatorCreateCustomAgentToolRequest =
            serde_json::from_value(serde_json::json!({
                "create": {
                    "agentId": "my-custom-acp",
                    "label": "My Custom ACP",
                    "command": {
                        "command": "/usr/local/bin/my-acp"
                    }
                }
            }))
            .expect("create_custom_agent minimal schema matches DTO");
        assert_eq!(
            parsed_custom_min.create.command.command,
            "/usr/local/bin/my-acp"
        );
        assert!(parsed_custom_min.create.command.args.is_empty());
        assert!(parsed_custom_min.create.env.is_empty());
        let parsed_custom_full: OperatorCreateCustomAgentToolRequest =
            serde_json::from_value(serde_json::json!({
                "create": {
                    "agentId": "my-custom-acp-2",
                    "label": "My Custom ACP 2",
                    "description": "Custom agent",
                    "command": {
                        "command": "npx",
                        "args": ["-y", "my-acp-server"]
                    },
                    "env": {
                        "LOG_LEVEL": "debug"
                    }
                }
            }))
            .expect("create_custom_agent full schema matches DTO");
        assert_eq!(
            parsed_custom_full.create.command.args,
            vec!["-y", "my-acp-server"]
        );
        assert_eq!(
            parsed_custom_full
                .create
                .env
                .get("LOG_LEVEL")
                .map(String::as_str),
            Some("debug")
        );

        let update_agent_desc = operator_tool_descriptor(tool_names::UPDATE_AGENT_CONFIG).unwrap();
        let update_cmd_schema =
            &update_agent_desc.input_schema["properties"]["update"]["properties"]["command"];
        assert!(update_cmd_schema["properties"].get("command").is_some());
        assert!(update_cmd_schema["properties"].get("args").is_some());
        let parsed_update_agent: OperatorUpdateAgentConfigToolRequest =
            serde_json::from_value(serde_json::json!({
                "update": {
                    "agentId": "my-custom-acp",
                    "enabled": true,
                    "labelOverride": "Renamed ACP",
                    "command": {
                        "command": "node",
                        "args": ["agent.js"]
                    },
                    "env": {
                        "FOO": "bar"
                    }
                }
            }))
            .expect("update_agent_config schema matches DTO");
        assert_eq!(
            parsed_update_agent.update.command.as_ref().unwrap().command,
            "node"
        );

        let create_mp_desc = operator_tool_descriptor(tool_names::CREATE_MODEL_PROVIDER).unwrap();
        let create_mp_props = &create_mp_desc.input_schema["properties"]["create"]["properties"];
        for status in create_mp_props["status"]["enum"].as_array().unwrap() {
            for ep_kind in create_mp_props["endpoints"]["items"]["properties"]["kind"]["enum"]
                .as_array()
                .unwrap()
            {
                let parsed: OperatorCreateModelProviderToolRequest =
                    serde_json::from_value(serde_json::json!({
                        "create": {
                            "displayName": "Test Provider",
                            "vendorHint": "openai",
                            "endpoints": [{
                                "id": "default",
                                "kind": ep_kind,
                                "url": "https://api.example.invalid/v1",
                                "wireProtocolId": "openai_responses"
                            }],
                            "proxyPolicy": { "kind": "inherit_system" },
                            "credentials": [],
                            "configuredModels": [{
                                "id": "gpt-5",
                                "displayName": "GPT-5",
                                "enabled": true
                            }],
                            "defaultModelId": "gpt-5",
                            "headers": [{
                                "name": "X-Session",
                                "value": { "type": "dynamic_variable", "value": "session_id" },
                                "redactedHint": "session_id"
                            }],
                            "metadata": {
                                "note": "smoke",
                                "tags": ["prod"]
                            },
                            "status": status
                        }
                    }))
                    .expect("create_model_provider schema matches DTO");
                assert_eq!(parsed.create.display_name, "Test Provider");
            }
        }

        let update_mp_desc = operator_tool_descriptor(tool_names::UPDATE_MODEL_PROVIDER).unwrap();
        let update_mp_props = &update_mp_desc.input_schema["properties"];
        assert!(update_mp_props.get("id").is_some());
        assert!(update_mp_props.get("expectedRevision").is_some());
        let mp_id = ModelProviderProfileId::new();
        let base_profile = ModelProviderProfile {
            id: mp_id.clone(),
            display_name: "Original".to_string(),
            vendor_hint: Some("openai".to_string()),
            default_model_id: Some("gpt-4.1".to_string()),
            status: ModelProviderProfileStatus::Enabled,
            revision: 4,
            created_at_ms: 1000,
            updated_at_ms: 2000,
            ..ModelProviderProfile::default()
        };

        let partial_req: OperatorUpdateModelProviderToolRequest =
            serde_json::from_value(serde_json::json!({
                "id": mp_id,
                "expectedRevision": 4,
                "displayName": "Renamed",
                "defaultModelId": null,
                "status": "disabled"
            }))
            .expect("update_model_provider top-level partial patch parses");
        let (patch, rev) = partial_req.resolve_patch().expect("resolves partial patch");
        let merged = patch.apply_to_profile(base_profile.clone(), rev);
        assert_eq!(merged.expected_revision, 4);
        assert_eq!(merged.profile.display_name, "Renamed");
        assert_eq!(merged.profile.vendor_hint.as_deref(), Some("openai"));
        assert_eq!(merged.profile.default_model_id, None);
        assert_eq!(merged.profile.status, ModelProviderProfileStatus::Disabled);
        assert_eq!(merged.profile.created_at_ms, 1000);

        let legacy_partial_req: OperatorUpdateModelProviderToolRequest =
            serde_json::from_value(serde_json::json!({
                "update": {
                    "profile": {
                        "id": mp_id,
                        "displayName": "Legacy Partial"
                    },
                    "expectedRevision": 4
                }
            }))
            .expect("update_model_provider legacy partial wrapper parses");
        let (legacy_patch, legacy_rev) = legacy_partial_req
            .resolve_patch()
            .expect("resolves legacy partial patch");
        let merged_legacy = legacy_patch.apply_to_profile(base_profile.clone(), legacy_rev);
        assert_eq!(merged_legacy.profile.display_name, "Legacy Partial");
        assert_eq!(
            merged_legacy.profile.default_model_id.as_deref(),
            Some("gpt-4.1")
        );

        let full_profile_json = serde_json::to_value(&base_profile).unwrap();
        let legacy_full_req: OperatorUpdateModelProviderToolRequest =
            serde_json::from_value(serde_json::json!({
                "update": {
                    "profile": full_profile_json,
                    "expectedRevision": 4
                }
            }))
            .expect("update_model_provider legacy full profile wrapper parses");
        let (full_patch, full_rev) = legacy_full_req
            .resolve_patch()
            .expect("resolves legacy full profile");
        let merged_full = full_patch.apply_to_profile(base_profile.clone(), full_rev);
        assert_eq!(merged_full.profile, base_profile);

        let send_desc = operator_tool_descriptor(tool_names::SEND_MESSAGE).unwrap();
        let delivery_mode_schema = &send_desc.input_schema["properties"]["deliveryMode"];
        assert_eq!(delivery_mode_schema["default"], "queue");
        let delivery_modes = delivery_mode_schema["enum"].as_array().unwrap();
        assert_eq!(delivery_modes.len(), 2);
        let default_send: OperatorSendMessageToolRequest =
            serde_json::from_value(serde_json::json!({
                "sessionId": VibexSessionId::new(),
                "text": "hello"
            }))
            .expect("send_message defaults deliveryMode to queue");
        assert_eq!(
            default_send.delivery_mode,
            OperatorMessageDeliveryMode::Queue
        );
        for mode in delivery_modes {
            let parsed: OperatorSendMessageToolRequest =
                serde_json::from_value(serde_json::json!({
                    "sessionId": VibexSessionId::new(),
                    "text": "hello",
                    "deliveryMode": mode
                }))
                .expect("send_message deliveryMode enum value parses");
            if mode == "steer" {
                assert_eq!(parsed.delivery_mode, OperatorMessageDeliveryMode::Steer);
            } else {
                assert_eq!(parsed.delivery_mode, OperatorMessageDeliveryMode::Queue);
            }
        }

        assert_eq!(
            OperatorEventKind::parse(OperatorEventKind::MessageQueueChanged.as_str()),
            Some(OperatorEventKind::MessageQueueChanged)
        );

        let list_queue_desc = operator_tool_descriptor(tool_names::LIST_MESSAGE_QUEUE).unwrap();
        assert!(
            list_queue_desc.input_schema["properties"]
                .get("sessionId")
                .is_some()
        );
        let _: OperatorListMessageQueueRequest =
            serde_json::from_value(serde_json::json!({})).expect("list_message_queue empty parses");
        let _: OperatorListMessageQueueRequest =
            serde_json::from_value(serde_json::json!({ "sessionId": VibexSessionId::new() }))
                .expect("list_message_queue sessionId parses");

        let manage_queue_desc = operator_tool_descriptor(tool_names::MANAGE_MESSAGE_QUEUE).unwrap();
        let queue_actions = manage_queue_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(queue_actions.len(), 7);
        for action in queue_actions {
            let parsed: OperatorManageMessageQueueRequest =
                serde_json::from_value(serde_json::json!({
                    "sessionId": VibexSessionId::new(),
                    "action": action,
                    "messageId": 1,
                    "beforeMessageId": 2,
                    "text": "updated text",
                    "paused": true,
                    "manual": false
                }))
                .expect("manage_message_queue action parses");
            assert_eq!(parsed.action.as_str(), action.as_str().unwrap());
        }

        let list_sched_desc =
            operator_tool_descriptor(tool_names::LIST_SCHEDULED_MESSAGES).unwrap();
        assert!(
            list_sched_desc.input_schema["properties"]
                .get("sessionId")
                .is_some()
        );
        let _: OperatorListScheduledMessagesRequest = serde_json::from_value(serde_json::json!({}))
            .expect("list_scheduled_messages empty parses");
        let _: OperatorListScheduledMessagesRequest =
            serde_json::from_value(serde_json::json!({ "sessionId": VibexSessionId::new() }))
                .expect("list_scheduled_messages sessionId parses");

        let create_sched_desc =
            operator_tool_descriptor(tool_names::CREATE_SCHEDULED_MESSAGE).unwrap();
        assert_eq!(
            create_sched_desc.input_schema["required"],
            serde_json::json!(["sessionId", "text", "scheduledAtMs"])
        );
        assert!(
            create_sched_desc.input_schema["properties"]
                .get("desiredRuntime")
                .is_some()
        );
        let created_sched: OperatorCreateScheduledMessageRequest =
            serde_json::from_value(serde_json::json!({
                "sessionId": VibexSessionId::new(),
                "text": "check deployment after build finishes",
                "scheduledAtMs": 1_800_000_000_000i64,
                "desiredRuntime": {
                    "agentId": "codex",
                    "authSource": { "kind": "agent_account", "authContextId": AgentAuthContextId::new() },
                    "model": { "kind": "agent_default" },
                    "reasoningEffort": "medium"
                },
                "reasoningEffort": "high",
                "expectedRevision": 3
            }))
            .expect("create_scheduled_message DTO parses");
        assert_eq!(created_sched.scheduled_at_ms, 1_800_000_000_000i64);
        assert!(created_sched.desired_runtime.is_some());

        let manage_sched_desc =
            operator_tool_descriptor(tool_names::MANAGE_SCHEDULED_MESSAGE).unwrap();
        let sched_actions = manage_sched_desc.input_schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(sched_actions.len(), 5);
        for action in sched_actions {
            let parsed: OperatorManageScheduledMessageRequest =
                serde_json::from_value(serde_json::json!({
                    "sessionId": VibexSessionId::new(),
                    "messageId": 7,
                    "action": action,
                    "scheduledAtMs": 1_800_000_060_000i64,
                    "text": "updated scheduled text"
                }))
                .expect("manage_scheduled_message action parses");
            assert_eq!(parsed.action.as_str(), action.as_str().unwrap());
        }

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
