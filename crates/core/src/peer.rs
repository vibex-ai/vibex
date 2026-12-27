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

/// Four-tier plain-language colleague Bot link preset (`不互联` / `只传话` /
/// `先审后发` / `信任互联`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotPeerLinkPreset {
    /// 不互联 / Off: Hidden from colleagues; rejects every colleague request.
    #[default]
    Off,
    /// 只传话 / Relay Only: Forwards colleague questions directly to owner's
    /// `Needs you`; never reads local context or drafts autonomous answers.
    RelayOnly,
    /// 先审后发 / Review First: Drafts replies in an isolated `PeerConsult`
    /// thread and holds them in `Needs you` for explicit owner send approval.
    ReviewBeforeSend,
    /// 信任互联 / Trusted Link: Allows bounded read-only auto-replies and
    /// multi-turn negotiation within allowlisted work scopes (redaction-gated);
    /// escalates to `Needs you` on uncertainty, redaction hits, or write claims.
    TrustedAuto,
}

impl BotPeerLinkPreset {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::RelayOnly => "relay_only",
            Self::ReviewBeforeSend => "review_before_send",
            Self::TrustedAuto => "trusted_auto",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "off" => Some(Self::Off),
            "relay_only" => Some(Self::RelayOnly),
            "review_before_send" => Some(Self::ReviewBeforeSend),
            "trusted_auto" => Some(Self::TrustedAuto),
            _ => None,
        }
    }

    /// Monotonic permissiveness rank used for conservative floor comparison.
    pub const fn rank(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::RelayOnly => 1,
            Self::ReviewBeforeSend => 2,
            Self::TrustedAuto => 3,
        }
    }

    /// Returns the more conservative (less permissive) of two presets.
    pub const fn min_conservative(self, other: Self) -> Self {
        if self.rank() <= other.rank() {
            self
        } else {
            other
        }
    }
}

fn default_peer_link_preset_review() -> BotPeerLinkPreset {
    BotPeerLinkPreset::ReviewBeforeSend
}

fn default_round_one() -> u8 {
    1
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
    #[serde(default = "default_peer_link_preset_review")]
    pub default_peer_link_preset: BotPeerLinkPreset,
    #[serde(default = "default_true")]
    pub confirm_before_autonomous_ask: bool,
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
    #[serde(default = "default_peer_link_preset_review")]
    pub default_peer_link_preset: BotPeerLinkPreset,
    #[serde(default = "default_true")]
    pub confirm_before_autonomous_ask: bool,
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
    #[serde(default = "default_peer_link_preset_review")]
    pub default_peer_link_preset: BotPeerLinkPreset,
    #[serde(default = "default_true")]
    pub confirm_before_autonomous_ask: bool,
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

/// Kind of cross-instance entry tracked in `bot_remote_delegations`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRemoteDelegationKind {
    /// Phase 1 delegated worker session executing on a remote workspace.
    #[default]
    Worker,
    /// Phase 2 cross-instance Bot-to-Bot `Handoff` tracked for reconnect reconciliation.
    PeerHandoff,
    /// Phase 2 cross-instance Bot-to-Bot `Consult` tracked for trace observability.
    PeerConsult,
    /// Phase 2 cross-instance Bot-to-Bot `Status` note tracked for trace observability.
    PeerStatus,
}

impl BotRemoteDelegationKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::PeerHandoff => "peer_handoff",
            Self::PeerConsult => "peer_consult",
            Self::PeerStatus => "peer_status",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "worker" => Some(Self::Worker),
            "peer_handoff" => Some(Self::PeerHandoff),
            "peer_consult" => Some(Self::PeerConsult),
            "peer_status" => Some(Self::PeerStatus),
            _ => None,
        }
    }

    pub const fn is_peer_collaboration(self) -> bool {
        matches!(
            self,
            Self::PeerHandoff | Self::PeerConsult | Self::PeerStatus
        )
    }
}

/// Authoritative local ledger entry tracking one worker session or peer
/// collaboration handoff/consult delegated to a remote Vibex instance.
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
    #[serde(default)]
    pub delegation_kind: BotRemoteDelegationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bot_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collab_phase: Option<PeerCollaborationPhase>,
    #[serde(default = "default_round_one")]
    pub round_index: u8,
    #[serde(default = "default_round_one")]
    pub max_rounds: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<PeerCollaborationTurnRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consensus: Option<PeerConsensusProposal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

/// Peer status response returned by `RemoteBotAction::GetPeerCollaborationStatus`
/// so an orchestrator can reconcile in-flight cross-instance handoffs after reconnect.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCollaborationStatusResponse {
    pub found: bool,
    pub status: BotRemoteDelegationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<PeerCollaborationPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_index: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consensus: Option<PeerConsensusProposal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VibexUseRemoteInstanceSummary {
    pub instance_id: PeerInstanceId,
    pub display_name: String,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<VibexUseWorkspaceOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_options: Vec<VibexUseRuntimeOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peer_bots: Vec<DiscoverablePeerBotSummary>,
}

/// Default hop limit for cross-instance Bot-to-Bot collaboration chains.
pub const PEER_COLLABORATION_DEFAULT_MAX_HOPS: u8 = 3;

/// Hard upper bound on hop limits for cross-instance Bot-to-Bot collaboration.
pub const PEER_COLLABORATION_HARD_MAX_HOPS: u8 = 5;

fn default_peer_max_hops() -> u8 {
    PEER_COLLABORATION_DEFAULT_MAX_HOPS
}

fn default_peer_requested_authority() -> crate::BotInputAuthority {
    crate::BotInputAuthority::InfoOnly
}

/// Trace, deduplication, hop-limit, and loop-detection envelope attached to
/// cross-instance Bot-to-Bot collaboration and federated room turns.
///
/// The receiving gateway MUST overwrite `origin_instance_id` using its
/// authenticated peer identity rather than trusting caller-supplied JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCollaborationEnvelope {
    pub trace_id: String,
    pub idempotency_key: String,
    pub origin_instance_id: PeerInstanceId,
    pub origin_bot_id: BotId,
    pub origin_bot_name: String,
    #[serde(default)]
    pub hop_count: u8,
    #[serde(default = "default_peer_max_hops")]
    pub max_hops: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visited_nodes: Vec<String>,
    #[serde(default = "default_peer_requested_authority")]
    pub requested_authority: crate::BotInputAuthority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_session_ref: Option<String>,
    /// Optional explicit collaboration mode (`consult`, `negotiate`, `handoff`, `status`).
    /// When omitted by older peers, inferred from `BotPeerMessageKind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PeerCollaborationMode>,
    /// Optional negotiation round cap (`1..=8`, default `5`) for `Negotiate` mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<u8>,
}

impl PeerCollaborationEnvelope {
    /// Canonical visited-node identifier `<instance_id>/<bot_id>`.
    pub fn node_key(instance_id: &str, bot_id: &BotId) -> String {
        format!("{}/{}", instance_id.trim(), bot_id.as_str())
    }

    /// Clamps `max_hops` to `[1, PEER_COLLABORATION_HARD_MAX_HOPS]`.
    pub fn effective_max_hops(&self) -> u8 {
        self.max_hops.clamp(1, PEER_COLLABORATION_HARD_MAX_HOPS)
    }

    /// Creates a new root envelope for an outbound cross-instance Bot request.
    pub fn new_root(
        trace_id: String,
        idempotency_key: String,
        origin_instance_id: String,
        origin_bot_id: BotId,
        origin_bot_name: String,
        requested_authority: crate::BotInputAuthority,
        callback_session_ref: Option<String>,
    ) -> Self {
        let root_node = Self::node_key(&origin_instance_id, &origin_bot_id);
        Self {
            trace_id,
            idempotency_key,
            origin_instance_id,
            origin_bot_id,
            origin_bot_name,
            hop_count: 0,
            max_hops: PEER_COLLABORATION_DEFAULT_MAX_HOPS,
            visited_nodes: vec![root_node],
            requested_authority,
            callback_session_ref,
            mode: None,
            max_rounds: None,
        }
    }

    /// Attaches explicit collaboration mode and optional negotiation round cap.
    pub fn with_mode(mut self, mode: PeerCollaborationMode, max_rounds: Option<u8>) -> Self {
        self.mode = Some(mode);
        self.max_rounds = max_rounds;
        self
    }

    /// Advances the envelope for a downstream hop, incrementing `hop_count` and
    /// recording the intermediate node in `visited_nodes`.
    pub fn next_hop(&self, current_instance_id: &str, current_bot_id: &BotId) -> Self {
        let mut next = self.clone();
        next.hop_count = next.hop_count.saturating_add(1);
        let node = Self::node_key(current_instance_id, current_bot_id);
        if !next.visited_nodes.iter().any(|existing| existing == &node) {
            next.visited_nodes.push(node);
        }
        next
    }
}

/// Safe public summary of a remote peer Bot returned by
/// `RemoteBotAction::ListDiscoverablePeerBots`.
///
/// Intentionally excludes full SOUL content, private memory, and local grant
/// tables so peer discovery never leaks sensitive Bot internals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverablePeerBotSummary {
    pub bot_id: BotId,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::BotAvatar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub autonomy_preset: crate::BotAutonomyPreset,
    #[serde(default)]
    pub execution_policy: crate::BotExecutionPolicy,
}

/// Instance-qualified reference to a Bot participating in a federated `BotRoom`.
///
/// `instance_id == None` denotes a local Bot owned by the room's host runtime;
/// `instance_id == Some(peer_id)` denotes a remote Bot reachable through the
/// host's `PeerPoolHandle`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualifiedBotRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<PeerInstanceId>,
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_name: Option<String>,
}

impl QualifiedBotRef {
    pub fn local(bot_id: BotId) -> Self {
        Self {
            instance_id: None,
            bot_id,
            cached_name: None,
        }
    }

    pub fn remote(instance_id: PeerInstanceId, bot_id: BotId, cached_name: Option<String>) -> Self {
        Self {
            instance_id: Some(instance_id),
            bot_id,
            cached_name,
        }
    }

    pub fn is_local(&self) -> bool {
        self.instance_id.is_none()
    }

    pub fn is_remote(&self) -> bool {
        self.instance_id.is_some()
    }

    /// Stable deduplication key combining instance scope and Bot ID.
    pub fn key(&self) -> String {
        match self.instance_id.as_deref() {
            Some(instance_id) => format!("{instance_id}/{}", self.bot_id.as_str()),
            None => format!("local/{}", self.bot_id.as_str()),
        }
    }
}

/// Structured checklist status update proposed by a remote Bot participating in
/// a host-anchored federated `BotRoom` turn. The Room Host validates item
/// ownership before persisting into `bot_room_shared_items`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomSharedItemProposal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub status: BotRoomSharedItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_pr_url: Option<String>,
}

/// Request to create or update an entry on a host-anchored `BotRoom` shared checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertBotRoomSharedItemRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub room_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_instance_id: Option<PeerInstanceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_label: Option<String>,
    #[serde(default)]
    pub status: BotRoomSharedItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_pr_url: Option<String>,
}

/// Reply returned by a remote peer instance for one federated room turn
/// (`RemoteBotAction::ExecuteRemoteRoomTurn`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRoomTurnReply {
    pub turn_id: String,
    pub bot_id: BotId,
    pub sender_label: String,
    pub text: String,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub held_for_review: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_item_updates: Vec<BotRoomSharedItemProposal>,
}

/// High-level collaboration mode for cross-colleague Bot link exchanges.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerCollaborationMode {
    #[default]
    Consult,
    Negotiate,
    Handoff,
    Status,
}

impl PeerCollaborationMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Consult => "consult",
            Self::Negotiate => "negotiate",
            Self::Handoff => "handoff",
            Self::Status => "status",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "consult" => Some(Self::Consult),
            "negotiate" => Some(Self::Negotiate),
            "handoff" => Some(Self::Handoff),
            "status" => Some(Self::Status),
            _ => None,
        }
    }
}

/// Durable lifecycle phase of a cross-colleague Bot collaboration exchange.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerCollaborationPhase {
    #[default]
    Dispatching,
    Running,
    Negotiating,
    DraftReady,
    AwaitingOwnerReply,
    AwaitingConsensusApproval,
    ClaimedQueued,
    ClaimedWorking,
    Completed,
    Declined,
    Canceled,
    Expired,
    Failed,
}

impl PeerCollaborationPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dispatching => "dispatching",
            Self::Running => "running",
            Self::Negotiating => "negotiating",
            Self::DraftReady => "draft_ready",
            Self::AwaitingOwnerReply => "awaiting_owner_reply",
            Self::AwaitingConsensusApproval => "awaiting_consensus_approval",
            Self::ClaimedQueued => "claimed_queued",
            Self::ClaimedWorking => "claimed_working",
            Self::Completed => "completed",
            Self::Declined => "declined",
            Self::Canceled => "canceled",
            Self::Expired => "expired",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "dispatching" => Some(Self::Dispatching),
            "running" => Some(Self::Running),
            "negotiating" => Some(Self::Negotiating),
            "draft_ready" => Some(Self::DraftReady),
            "awaiting_owner_reply" => Some(Self::AwaitingOwnerReply),
            "awaiting_consensus_approval" => Some(Self::AwaitingConsensusApproval),
            "claimed_queued" => Some(Self::ClaimedQueued),
            "claimed_working" => Some(Self::ClaimedWorking),
            "completed" => Some(Self::Completed),
            "declined" => Some(Self::Declined),
            "canceled" => Some(Self::Canceled),
            "expired" => Some(Self::Expired),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Declined | Self::Canceled | Self::Expired | Self::Failed
        )
    }

    /// Maps fine-grained collaboration phase onto the legacy coarse delegation status.
    pub const fn to_delegation_status(self) -> BotRemoteDelegationStatus {
        match self {
            Self::Dispatching => BotRemoteDelegationStatus::Dispatching,
            Self::Running | Self::Negotiating | Self::ClaimedQueued | Self::ClaimedWorking => {
                BotRemoteDelegationStatus::Running
            }
            Self::DraftReady | Self::AwaitingOwnerReply | Self::AwaitingConsensusApproval => {
                BotRemoteDelegationStatus::BlockedApproval
            }
            Self::Completed => BotRemoteDelegationStatus::Completed,
            Self::Declined | Self::Canceled | Self::Expired => BotRemoteDelegationStatus::Canceled,
            Self::Failed => BotRemoteDelegationStatus::Failed,
        }
    }
}

/// Compact per-round record stored in a cross-colleague collaboration transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCollaborationTurnRecord {
    pub round_index: u8,
    pub sender_instance_id: PeerInstanceId,
    pub sender_bot_id: BotId,
    pub sender_label: String,
    pub summary: String,
    #[serde(default)]
    pub owner_confirmed: bool,
    pub created_at_ms: i64,
}

/// Structured converged consensus emitted at the end of multi-turn negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerConsensusProposal {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initiator_actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responder_actions: Vec<String>,
    #[serde(default)]
    pub initiator_approved: bool,
    #[serde(default)]
    pub responder_approved: bool,
}

/// Distinguishes peer collaboration `Needs you` cards on the responder/initiator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerNeedsYouActionKind {
    ReviewOutboundDraft,
    AnswerColleagueQuestion,
    ApproveConsensus,
    ClaimHandoffTask,
}

/// Typed local owner resolution for an inbound peer collaboration `Needs you` card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ResolvePeerInboundAction {
    SendReply {
        text: String,
    },
    KeepInternalOnly {
        note: String,
    },
    ApproveConsensus,
    ApproveConsensusPlanOnly,
    RequestConsensusChanges {
        feedback: String,
    },
    ClaimHandoff {
        run_immediately: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_project_id: Option<ProjectId>,
    },
    Decline {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        polite_note: Option<String>,
    },
}

/// Per-colleague preset and scope override for a specific local Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPeerLinkOverride {
    pub id: String,
    pub bot_id: BotId,
    pub instance_id: PeerInstanceId,
    pub preset: BotPeerLinkPreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_project_ids: Option<Vec<ProjectId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_memory_topics: Option<Vec<String>>,
    pub updated_at_ms: i64,
}

/// Request to create or update a per-colleague preset override for a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertBotPeerLinkOverrideRequest {
    pub bot_id: BotId,
    pub instance_id: PeerInstanceId,
    pub preset: BotPeerLinkPreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_project_ids: Option<Vec<ProjectId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_memory_topics: Option<Vec<String>>,
}

/// Durable responder-side inbound peer collaboration record stored in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPeerInboundCollaborationRecord {
    pub id: String,
    pub origin_instance_id: PeerInstanceId,
    pub origin_bot_id: BotId,
    pub origin_bot_name: String,
    pub target_bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_consult_session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_item_id: Option<BotItemId>,
    pub trace_id: String,
    pub idempotency_key: String,
    pub mode: PeerCollaborationMode,
    pub effective_preset: BotPeerLinkPreset,
    pub phase: PeerCollaborationPhase,
    #[serde(default = "default_round_one")]
    pub round_index: u8,
    #[serde(default = "default_round_one")]
    pub max_rounds: u8,
    pub title: String,
    pub request_body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redaction_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<PeerCollaborationTurnRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consensus: Option<PeerConsensusProposal>,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Status of an item on a host-anchored cross-colleague `BotRoom` shared checklist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRoomSharedItemStatus {
    #[default]
    Open,
    Claimed,
    AwaitingOwner,
    Done,
    Declined,
}

impl BotRoomSharedItemStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Claimed => "claimed",
            Self::AwaitingOwner => "awaiting_owner",
            Self::Done => "done",
            Self::Declined => "declined",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "open" => Some(Self::Open),
            "claimed" => Some(Self::Claimed),
            "awaiting_owner" => Some(Self::AwaitingOwner),
            "done" => Some(Self::Done),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }
}

/// Host-anchored checklist entry shared by participants in a cross-colleague `BotRoom`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomSharedItemRecord {
    pub id: String,
    pub room_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_instance_id: Option<PeerInstanceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_label: Option<String>,
    #[serde(default)]
    pub status: BotRoomSharedItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_pr_url: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Tenant-scoped peer collaboration event carried on `bot_events.v1` so a
/// single outbound connection can receive live updates without reverse NAT dialing.
///
/// The gateway MUST filter `PeerBotOnly` / `RestrictedPeer` streams so this
/// event is delivered ONLY to the connection whose verified peer origin equals
/// `target_origin_instance_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCollaborationUpdatedEvent {
    pub target_origin_instance_id: PeerInstanceId,
    pub trace_id: String,
    pub idempotency_key: String,
    pub from_bot_id: BotId,
    pub phase: PeerCollaborationPhase,
    #[serde(default = "default_round_one")]
    pub round_index: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_turn: Option<PeerCollaborationTurnRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consensus: Option<PeerConsensusProposal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_pr_url: Option<String>,
    #[serde(default)]
    pub owner_confirmed: bool,
    pub updated_at_ms: i64,
}

fn default_true() -> bool {
    true
}

/// One persisted turn in a direct human-to-peer-Bot chat session (independent
/// from any local Bot's Home session).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerDirectChatMessage {
    pub id: String,
    pub instance_id: PeerInstanceId,
    pub remote_bot_id: BotId,
    #[serde(default)]
    pub remote_bot_name: String,
    pub trace_id: String,
    pub idempotency_key: String,
    pub prompt_text: String,
    pub phase: PeerCollaborationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_text: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Request sent by the local human owner directly to a linked remote Bot
/// without routing through a local Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendPeerDirectChatRequest {
    pub instance_id: PeerInstanceId,
    pub remote_bot_id: BotId,
    #[serde(default)]
    pub remote_bot_name: String,
    pub text: String,
}

/// Summary of an inbound `PeerBotOnly` device that paired with this runtime
/// (used as passive visibility fallback when reciprocal outbound linking was
/// not possible because the peer has no remote route).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundPeerLinkSummary {
    pub device_id: crate::DeviceId,
    pub display_name: String,
    pub online: bool,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at_ms: Option<i64>,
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

    #[test]
    fn peer_link_preset_and_phase_round_trip() {
        for preset in [
            BotPeerLinkPreset::Off,
            BotPeerLinkPreset::RelayOnly,
            BotPeerLinkPreset::ReviewBeforeSend,
            BotPeerLinkPreset::TrustedAuto,
        ] {
            let encoded = serde_json::to_string(&preset).unwrap();
            let decoded: BotPeerLinkPreset = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, preset);
            assert_eq!(BotPeerLinkPreset::parse(preset.as_str()), Some(preset));
        }
        assert_eq!(
            BotPeerLinkPreset::TrustedAuto.min_conservative(BotPeerLinkPreset::ReviewBeforeSend),
            BotPeerLinkPreset::ReviewBeforeSend
        );
        assert_eq!(
            BotPeerLinkPreset::Off.min_conservative(BotPeerLinkPreset::TrustedAuto),
            BotPeerLinkPreset::Off
        );

        for phase in [
            PeerCollaborationPhase::Dispatching,
            PeerCollaborationPhase::Running,
            PeerCollaborationPhase::Negotiating,
            PeerCollaborationPhase::DraftReady,
            PeerCollaborationPhase::AwaitingOwnerReply,
            PeerCollaborationPhase::AwaitingConsensusApproval,
            PeerCollaborationPhase::ClaimedQueued,
            PeerCollaborationPhase::ClaimedWorking,
            PeerCollaborationPhase::Completed,
            PeerCollaborationPhase::Declined,
            PeerCollaborationPhase::Canceled,
            PeerCollaborationPhase::Expired,
            PeerCollaborationPhase::Failed,
        ] {
            let encoded = serde_json::to_string(&phase).unwrap();
            let decoded: PeerCollaborationPhase = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, phase);
            assert_eq!(PeerCollaborationPhase::parse(phase.as_str()), Some(phase));
        }
        assert!(!PeerCollaborationPhase::AwaitingOwnerReply.is_terminal());
        assert!(PeerCollaborationPhase::Declined.is_terminal());
        assert!(PeerCollaborationPhase::Expired.is_terminal());
    }
}
