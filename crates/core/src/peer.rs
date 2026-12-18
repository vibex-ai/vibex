//! Cross-instance peer runtime contracts for Bot orchestration (Phase 1) and
//! future Bot-to-Bot federation (Phase 2).
//!
//! These types live in `vibex-core` so `vibex-db`, `vibex-desktop-runtime`,
//! `vibex-backend`, `vibex-remote`, `vibex-remote-client`, and all UI surfaces
//! can share one wire and persistence contract without introducing crate cycles.

use serde::{Deserialize, Serialize};

use crate::{
    BotId, BotItemId, ProjectId, VibexSessionId, VibexUseRuntimeOption, VibexUseWorkspaceOption,
    WorkspaceId,
};

/// Stable logical identifier for a paired peer Vibex runtime instance.
pub type PeerInstanceId = String;

/// Normalizes and validates a peer instance identifier used inside
/// `vibex://@<instance_id>/<kind>/<id>` URIs and database foreign keys.
///
/// Returns `Ok(None)` when `raw` refers to the local authority (`"local"`),
/// `Ok(Some(normalized))` for a valid remote instance identifier, or `Err`
/// when empty, too long, or containing forbidden characters.
pub fn normalize_peer_instance_id(raw: &str) -> Result<Option<String>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("peer instance id must not be empty");
    }
    if trimmed.eq_ignore_ascii_case("local") {
        return Ok(None);
    }
    if trimmed.len() > 128 {
        return Err("peer instance id exceeds 128 bytes");
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '@' | '\\' | '?'))
    {
        return Err("peer instance id contains invalid characters");
    }
    Ok(Some(trimmed.to_string()))
}

/// Transport route used by this runtime to reach a paired peer instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerTransportKind {
    #[default]
    Direct,
    Relay,
    SshTunnel,
}

impl PeerTransportKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Relay => "relay",
            Self::SshTunnel => "ssh_tunnel",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "direct" => Some(Self::Direct),
            "relay" => Some(Self::Relay),
            "ssh" | "ssh_tunnel" => Some(Self::SshTunnel),
            _ => None,
        }
    }
}

/// Trust tier governing what a peer instance may do on behalf of a Bot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerTrustTier {
    /// Another machine owned by the same operator (e.g. personal desktop +
    /// self-hosted cloud server).
    #[default]
    SameOwner,
    /// Restricted peer instance; defaults to read-only / approval-gated flows.
    RestrictedPeer,
}

impl PeerTrustTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SameOwner => "same_owner",
            Self::RestrictedPeer => "restricted_peer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "same_owner" => Some(Self::SameOwner),
            "restricted_peer" => Some(Self::RestrictedPeer),
            _ => None,
        }
    }
}

/// Persisted peer instance registration stored in `vibex.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInstanceRecord {
    pub instance_id: PeerInstanceId,
    pub server_id: String,
    pub display_name: String,
    #[serde(default)]
    pub transport_kind: PeerTransportKind,
    #[serde(default)]
    pub endpoint_json: serde_json::Value,
    #[serde(default)]
    pub credential_ref: String,
    #[serde(default)]
    pub trust_tier: PeerTrustTier,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Request to register or update a peer instance in `vibex.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertPeerInstanceRequest {
    pub instance_id: PeerInstanceId,
    pub server_id: String,
    pub display_name: String,
    #[serde(default)]
    pub transport_kind: PeerTransportKind,
    #[serde(default)]
    pub endpoint_json: serde_json::Value,
    #[serde(default)]
    pub credential_ref: String,
    #[serde(default)]
    pub trust_tier: PeerTrustTier,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Live view of a peer Vibex instance returned to UI surfaces and Bot discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInstanceSummary {
    pub instance_id: PeerInstanceId,
    pub server_id: String,
    pub display_name: String,
    #[serde(default)]
    pub transport_kind: PeerTransportKind,
    #[serde(default)]
    pub trust_tier: PeerTrustTier,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at_ms: Option<i64>,
}

/// Lightweight workspace summary fetched from a peer instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerWorkspaceSummary {
    pub project_id: ProjectId,
    pub project_name: String,
    pub workspace_id: WorkspaceId,
    pub workspace_name: String,
    pub root_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Scope kind for a Bot's explicit cross-instance grant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRemoteGrantKind {
    /// Phase 1: allow dispatching workers onto a remote instance's project/workspace.
    #[default]
    WorkspaceProject,
    /// Phase 2: allow collaborating with a remote Bot on that peer instance.
    PeerBot,
}

impl BotRemoteGrantKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkspaceProject => "workspace_project",
            Self::PeerBot => "peer_bot",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "workspace_project" => Some(Self::WorkspaceProject),
            "peer_bot" => Some(Self::PeerBot),
            _ => None,
        }
    }
}

/// Explicit allowlist entry authorizing a Bot to act on a specific peer instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRemoteGrant {
    pub id: String,
    pub bot_id: BotId,
    pub instance_id: PeerInstanceId,
    #[serde(default)]
    pub grant_kind: BotRemoteGrantKind,
    /// `None` grants access to all eligible targets on `instance_id`; `Some`
    /// scopes the grant to one `ProjectId` (for `WorkspaceProject`) or `BotId`
    /// (for `PeerBot`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    #[serde(default = "default_true")]
    pub allow_code_mutation: bool,
    pub created_at_ms: i64,
}

/// Request to upsert a Bot cross-instance grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBotRemoteGrantRequest {
    pub bot_id: BotId,
    pub instance_id: PeerInstanceId,
    #[serde(default)]
    pub grant_kind: BotRemoteGrantKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    #[serde(default = "default_true")]
    pub allow_code_mutation: bool,
}

/// Lifecycle state of a cross-instance delegated worker tracked in the
/// orchestrator instance's `bot_remote_delegations` ledger.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRemoteDelegationStatus {
    #[default]
    Dispatching,
    Running,
    BlockedApproval,
    Completed,
    Failed,
    Canceled,
    Disconnected,
}

impl BotRemoteDelegationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dispatching => "dispatching",
            Self::Running => "running",
            Self::BlockedApproval => "blocked_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Disconnected => "disconnected",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "dispatching" => Some(Self::Dispatching),
            "running" => Some(Self::Running),
            "blocked_approval" => Some(Self::BlockedApproval),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "canceled" => Some(Self::Canceled),
            "disconnected" => Some(Self::Disconnected),
            _ => None,
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Canceled)
    }
}

/// Authoritative local ledger entry tracking one worker session delegated to a
/// remote Vibex instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRemoteDelegationRecord {
    pub id: String,
    pub bot_id: BotId,
    pub parent_session_id: VibexSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    pub instance_id: PeerInstanceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_label: Option<String>,
    pub remote_workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub remote_last_sequence: i64,
    pub idempotency_key: String,
    pub status: BotRemoteDelegationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub last_synced_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Category of an approval surfaced from a remote worker back to the
/// orchestrator Bot's `Needs you` queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRemoteApprovalKind {
    #[default]
    Permission,
    Elicitation,
}

impl BotRemoteApprovalKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Elicitation => "elicitation",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "permission" => Some(Self::Permission),
            "elicitation" => Some(Self::Elicitation),
            _ => None,
        }
    }
}

/// Lifecycle state of a bubbled remote approval mirrored on the orchestrator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRemoteApprovalStatus {
    #[default]
    Pending,
    Resolved,
    Expired,
    RemoteGone,
}

impl BotRemoteApprovalStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Resolved => "resolved",
            Self::Expired => "expired",
            Self::RemoteGone => "remote_gone",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "pending" => Some(Self::Pending),
            "resolved" => Some(Self::Resolved),
            "expired" => Some(Self::Expired),
            "remote_gone" => Some(Self::RemoteGone),
            _ => None,
        }
    }
}

/// Persisted mirror of a remote approval request surfaced to the orchestrator
/// Bot's `Needs you` inbox (Approval Bubbling).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRemoteApprovalRecord {
    pub local_approval_id: String,
    pub delegation_id: String,
    pub bot_id: BotId,
    pub instance_id: PeerInstanceId,
    pub remote_session_id: VibexSessionId,
    pub remote_request_id: String,
    #[serde(default)]
    pub approval_kind: BotRemoteApprovalKind,
    #[serde(default)]
    pub payload_json: serde_json::Value,
    pub status: BotRemoteApprovalStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Remote peer instance summary returned inside `vibex_discover` when the
/// caller Bot holds explicit cross-instance grants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VibexUseRemoteInstanceSummary {
    pub instance_id: PeerInstanceId,
    pub display_name: String,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<VibexUseWorkspaceOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_options: Vec<VibexUseRuntimeOption>,
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_peer_instance_id_handles_local_and_invalid_values() {
        assert_eq!(normalize_peer_instance_id("local"), Ok(None));
        assert_eq!(normalize_peer_instance_id("LOCAL"), Ok(None));
        assert_eq!(
            normalize_peer_instance_id("gpu-box-01"),
            Ok(Some("gpu-box-01".to_string()))
        );
        assert!(normalize_peer_instance_id("").is_err());
        assert!(normalize_peer_instance_id("bad/id").is_err());
        assert!(normalize_peer_instance_id("bad@id").is_err());
        assert!(normalize_peer_instance_id("bad id").is_err());
    }
}
