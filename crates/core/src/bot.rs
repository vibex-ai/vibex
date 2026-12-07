//! Domain contracts for persistent Vibex Bots.
//!
//! A Vibex Bot is a long-lived engineering partner layered on top of the
//! authoritative `DesktopRuntime` session and worktree engine. Bots maintain
//! isolated persona (`SOUL.md`) and bounded Markdown memory, coordinate isolated
//! worktree workers asynchronously, and surface blocking decisions in a unified
//! `Needs you` attention inbox across desktop, mobile, terminal, and IM clients.

use serde::{Deserialize, Serialize};

use crate::agent::{AgentSessionSafety, SessionToolSettings};
use crate::ids::{
    AgentDelegationId, BotId, BotItemId, BotWaitId, ProjectId, VibexSessionId, WorkspaceId,
};
use crate::runtime::SessionRuntimeSelection;

/// Maximum byte size allowed for a Bot's `SOUL.md` persona document.
pub const BOT_MAX_SOUL_BYTES: usize = 24 * 1024;

/// Maximum lines auto-injected from `MEMORY.md` on each Bot turn.
pub const BOT_MEMORY_MAX_LINES: usize = 200;

/// Maximum bytes auto-injected from `MEMORY.md` on each Bot turn.
pub const BOT_MEMORY_MAX_BYTES: usize = 24 * 1024;

/// Maximum lines auto-injected from a thread-scoped private note.
pub const BOT_THREAD_MEMORY_MAX_LINES: usize = 100;

/// Maximum bytes auto-injected from a thread-scoped private note.
pub const BOT_THREAD_MEMORY_MAX_BYTES: usize = 12 * 1024;

/// Minimum delay for a self-scheduled `check_back` wait (1 minute).
pub const BOT_CHECK_BACK_MIN_MS: i64 = 60 * 1000;

/// Maximum delay for a self-scheduled `check_back` wait (90 days).
pub const BOT_CHECK_BACK_MAX_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// Maximum pending `check_back` waits per conversation.
pub const BOT_CHECK_BACK_MAX_PER_SESSION: usize = 10;

/// Maximum pending `check_back` waits per Bot.
pub const BOT_CHECK_BACK_MAX_PER_BOT: usize = 50;

/// Built-in engineering templates offered when creating a new Bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotTemplateId {
    EngineeringPartner,
    PrReviewer,
    BugDetective,
    RepoHealthWatcher,
    ReleaseAssistant,
    Custom,
}

impl BotTemplateId {
    pub const ALL: [Self; 6] = [
        Self::EngineeringPartner,
        Self::PrReviewer,
        Self::BugDetective,
        Self::RepoHealthWatcher,
        Self::ReleaseAssistant,
        Self::Custom,
    ];
}

/// Built-in vector mascot species rendered as layered SVGs across clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotMascotSpecies {
    Fox,
    Owl,
    Otter,
    Cat,
    Bear,
    Robot,
}

impl BotMascotSpecies {
    pub const ALL: [Self; 6] = [
        Self::Fox,
        Self::Owl,
        Self::Otter,
        Self::Cat,
        Self::Bear,
        Self::Robot,
    ];
}

/// Functional role outfit overlaid on a Bot mascot for instant visual recognition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotOutfitId {
    Headphones,
    Reviewer,
    Detective,
    HardHat,
    Release,
    NightShift,
    Security,
}

impl BotOutfitId {
    pub const ALL: [Self; 7] = [
        Self::Headphones,
        Self::Reviewer,
        Self::Detective,
        Self::HardHat,
        Self::Release,
        Self::NightShift,
        Self::Security,
    ];
}

/// Semantic low-saturation tile palette used for a Bot's identity accent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAvatarColor {
    Slate,
    Indigo,
    Sky,
    Teal,
    Emerald,
    Amber,
    Coral,
    Rose,
    Plum,
    Obsidian,
}

impl BotAvatarColor {
    pub const ALL: [Self; 10] = [
        Self::Slate,
        Self::Indigo,
        Self::Sky,
        Self::Teal,
        Self::Emerald,
        Self::Amber,
        Self::Coral,
        Self::Rose,
        Self::Plum,
        Self::Obsidian,
    ];

    /// Whether the tile color is dark enough to warrant a subtle light stroke on dark surfaces.
    pub const fn is_dark(self) -> bool {
        matches!(
            self,
            Self::Slate | Self::Indigo | Self::Plum | Self::Obsidian
        )
    }
}

/// Crop parameters for user-uploaded custom avatar images.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAvatarCrop {
    pub zoom: f32,
    pub focus_x: f32,
    pub focus_y: f32,
}

impl Default for BotAvatarCrop {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            focus_x: 0.5,
            focus_y: 0.5,
        }
    }
}

/// Visual source for a Bot avatar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotAvatarKind {
    Mascot {
        species: BotMascotSpecies,
    },
    CustomImage {
        asset_path: String,
        #[serde(default)]
        crop: BotAvatarCrop,
    },
    Emoji {
        emoji: String,
    },
}

impl Default for BotAvatarKind {
    fn default() -> Self {
        Self::Mascot {
            species: BotMascotSpecies::Fox,
        }
    }
}

/// Layered customizable Bot avatar configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAvatar {
    #[serde(default)]
    pub kind: BotAvatarKind,
    #[serde(default = "default_bot_avatar_color")]
    pub tile_color: BotAvatarColor,
    #[serde(default)]
    pub outfit: Option<BotOutfitId>,
    #[serde(default = "default_avatar_revision")]
    pub revision: u64,
}

fn default_bot_avatar_color() -> BotAvatarColor {
    BotAvatarColor::Indigo
}

fn default_avatar_revision() -> u64 {
    1
}

impl Default for BotAvatar {
    fn default() -> Self {
        Self {
            kind: BotAvatarKind::default(),
            tile_color: default_bot_avatar_color(),
            outfit: Some(BotOutfitId::Headphones),
            revision: 1,
        }
    }
}

/// State-driven mascot expression mapped directly from live runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotExpressionState {
    Idle,
    Working,
    NeedsYou,
    Waiting,
    Paused,
    Celebration,
}

/// Reply tone preset injected into the Bot's stable system prompt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotReplyStyle {
    #[default]
    Concise,
    WarmDetailed,
    BulletPoints,
}

/// Autonomy preset mapped onto `AgentSessionSafety` and delegation budgets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAutonomyPreset {
    #[default]
    Cautious,
    StandardEngineering,
    HighAutonomy,
}

/// Whether the Bot delegates code modifications to isolated worktree workers
/// (default) or works directly in a single bound workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum BotExecutionPolicy {
    #[default]
    DelegateCodeWork,
    DirectInWorkspace {
        project_id: ProjectId,
    },
}

/// Memory governance switches for a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub tidy_up_enabled: bool,
    #[serde(default = "default_true")]
    pub thread_scoped_memory: bool,
}

fn default_true() -> bool {
    true
}

impl Default for BotMemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            tidy_up_enabled: true,
            thread_scoped_memory: true,
        }
    }
}

/// Proactive read-only inspection configuration (`Look around`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLookAroundConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_look_around_interval_minutes")]
    pub interval_minutes: u32,
    #[serde(default)]
    pub weekdays_only: bool,
    #[serde(default)]
    pub consecutive_failures: u32,
}

fn default_look_around_interval_minutes() -> u32 {
    240
}

impl Default for BotLookAroundConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: default_look_around_interval_minutes(),
            weekdays_only: false,
            consecutive_failures: 0,
        }
    }
}

/// Authoritative record for a persistent Vibex Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRecord {
    pub id: BotId,
    pub slug: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub template_id: Option<BotTemplateId>,
    #[serde(default)]
    pub avatar: BotAvatar,
    #[serde(default)]
    pub reply_style: BotReplyStyle,
    pub soul: String,
    pub soul_sha256: String,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub first_look_completed: bool,
    #[serde(default)]
    pub default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    pub autonomy_preset: BotAutonomyPreset,
    #[serde(default = "default_bot_safety")]
    pub safety: AgentSessionSafety,
    #[serde(default)]
    pub tools: SessionToolSettings,
    #[serde(default)]
    pub execution_policy: BotExecutionPolicy,
    #[serde(default)]
    pub allowed_project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub skill_project_ids: Vec<ProjectId>,
    pub home_workspace_id: WorkspaceId,
    #[serde(default)]
    pub home_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub accepted_offers: Vec<String>,
    #[serde(default)]
    pub memory_config: BotMemoryConfig,
    #[serde(default)]
    pub look_around: BotLookAroundConfig,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub archived_at_ms: Option<i64>,
}

/// Role of a session attached to a Bot in `bot_sessions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSessionKind {
    Home,
    Thread,
    ImThread,
    RoutineRun,
    LookAroundRun,
    TidyUpRun,
}

/// Association between a Bot and an underlying `AgentSession`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSessionLink {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub kind: BotSessionKind,
    #[serde(default)]
    pub external_ref: Option<String>,
    pub is_home: bool,
    pub created_at_ms: i64,
}

/// Human-facing work item status owned by a Bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotItemStatus {
    Planned,
    Working,
    Waiting,
    NeedsYou,
    Done,
    Canceled,
}

impl BotItemStatus {
    pub const fn is_open(self) -> bool {
        matches!(
            self,
            Self::Planned | Self::Working | Self::Waiting | Self::NeedsYou
        )
    }
}

/// External pull request reference attached to a `BotItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPrRef {
    pub repo: String,
    pub number: u64,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

/// Structured question or approval prompt surfaced when an item enters `NeedsYou`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotItemQuestion {
    pub prompt: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub worker_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub approval_request_id: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
}

/// Human-facing work item tracked by a Bot (`#1`, `#2`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotItem {
    pub id: BotItemId,
    pub bot_id: BotId,
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    pub status: BotItemStatus,
    #[serde(default)]
    pub origin_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub linked_delegation_ids: Vec<AgentDelegationId>,
    #[serde(default)]
    pub linked_pr_refs: Vec<BotPrRef>,
    #[serde(default)]
    pub question: Option<BotItemQuestion>,
    #[serde(default)]
    pub snoozed_until_ms: Option<i64>,
    #[serde(default)]
    pub dismissed_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Kind of one-shot wait or scheduled follow-up owned by a Bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotWaitKind {
    CheckBack,
    WatchPr,
    QuotaResume,
}

/// Lifecycle state of a `BotWait`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotWaitStatus {
    Pending,
    Fired,
    Expired,
    Canceled,
}

/// Durable one-shot wait (`check_back`, `watch_pr`, or quota auto-resume).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWait {
    pub id: BotWaitId,
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    #[serde(default)]
    pub item_id: Option<BotItemId>,
    pub kind: BotWaitKind,
    #[serde(default)]
    pub trigger: serde_json::Value,
    pub prompt: String,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default = "default_wait_max_attempts")]
    pub max_attempts: u32,
    pub due_at_ms: i64,
    pub status: BotWaitStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_wait_max_attempts() -> u32 {
    2
}

/// Cross-device read/clear state for inbox items (`Needs you` / `Today`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotInboxMarkState {
    Unread,
    Read,
    Cleared,
}

/// Persistent inbox mark synchronized across Desktop, Mobile, and TUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotInboxMark {
    pub target_kind: String,
    pub target_id: String,
    pub state: BotInboxMarkState,
    pub updated_at_ms: i64,
}

/// Scope for a Bot memory mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotMemoryScope {
    Global,
    Thread,
    Topic,
}

/// Audit log entry written to `meta/memory-journal.jsonl` for Undo support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryJournalEntry {
    pub id: String,
    pub bot_id: BotId,
    pub timestamp_ms: i64,
    pub action: String,
    pub scope: BotMemoryScope,
    pub target_file: String,
    pub summary: String,
    pub previous_content: String,
    pub new_content: String,
    #[serde(default)]
    pub archived_lines: Vec<String>,
    #[serde(default)]
    pub undone: bool,
}

/// Snapshot of a Bot's memory files and budget utilization for UI panels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemorySnapshot {
    pub bot_id: BotId,
    pub home_dir: String,
    pub soul: String,
    pub soul_drift: Option<BotSoulDrift>,
    pub global_markdown: String,
    pub global_lines: usize,
    pub global_bytes: usize,
    pub global_max_lines: usize,
    pub global_max_bytes: usize,
    pub thread_session_id: Option<VibexSessionId>,
    pub thread_markdown: Option<String>,
    pub thread_lines: usize,
    pub thread_bytes: usize,
    pub topic_files: Vec<BotMemoryTopicSummary>,
    pub recent_journal: Vec<BotMemoryJournalEntry>,
}

/// Detected difference between the DB truth for `soul` and `meta/SOUL.md` on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSoulDrift {
    pub disk_content: String,
    pub disk_sha256: String,
    pub db_sha256: String,
}

/// Resolution choice when `meta/SOUL.md` was edited externally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSoulDriftResolution {
    ApplyDiskToDb,
    KeepDbAndOverwriteDisk,
}

/// Summary of one topic note under `home/memory/<topic>.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryTopicSummary {
    pub slug: String,
    pub title: String,
    pub lines: usize,
    pub bytes: usize,
}

/// Tool-verified onboarding check item shown on a new Bot's `First Look` screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirstLookStepStatus {
    Pending,
    Running,
    Done,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstLookStep {
    pub key: String,
    pub label: String,
    pub detail: Option<String>,
    pub status: FirstLookStepStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstLookSnapshot {
    pub bot_id: BotId,
    pub completed: bool,
    pub steps: Vec<FirstLookStep>,
}

/// Authority level assigned by the host provenance envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotInputAuthority {
    Owner,
    OwnerRoutine,
    InfoOnly,
}

/// Unified `Needs you` attention card aggregating Bot questions and worker approvals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNeedsYouEntry {
    pub id: String,
    pub bot_id: BotId,
    pub bot_name: String,
    pub item_id: Option<BotItemId>,
    pub item_number: Option<u64>,
    pub session_id: VibexSessionId,
    pub worker_session_id: Option<VibexSessionId>,
    pub title: String,
    pub detail: String,
    pub approval_request_id: Option<String>,
    pub unread: bool,
    pub created_at_ms: i64,
}

/// Summary of an active delegated worker owned by a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWorkerSummary {
    pub delegation_id: AgentDelegationId,
    pub bot_id: BotId,
    pub item_id: Option<BotItemId>,
    pub item_number: Option<u64>,
    pub child_session_id: Option<VibexSessionId>,
    pub project_id: Option<ProjectId>,
    pub workspace_id: Option<WorkspaceId>,
    pub title: String,
    pub status: String,
    pub needs_attention: bool,
    pub human_controlled: bool,
    pub updated_at_ms: i64,
}

/// Live operational snapshot for a single Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotStatusSnapshot {
    pub bot: BotRecord,
    pub expression: BotExpressionState,
    pub active_workers: Vec<BotWorkerSummary>,
    pub needs_you: Vec<BotNeedsYouEntry>,
    pub pending_waits: Vec<BotWait>,
    pub open_items: Vec<BotItem>,
    pub unread_count: usize,
    pub first_look: Option<FirstLookSnapshot>,
    pub authority_host_label: String,
    pub is_headless_server: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_resume_at_ms: Option<i64>,
}

/// Request to create a new Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBotRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub template_id: Option<BotTemplateId>,
    #[serde(default)]
    pub avatar: Option<BotAvatar>,
    #[serde(default)]
    pub reply_style: Option<BotReplyStyle>,
    #[serde(default)]
    pub soul: Option<String>,
    #[serde(default)]
    pub default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    pub autonomy_preset: Option<BotAutonomyPreset>,
    #[serde(default)]
    pub execution_policy: Option<BotExecutionPolicy>,
    #[serde(default)]
    pub allowed_project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub skill_project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub memory_config: Option<BotMemoryConfig>,
    #[serde(default)]
    pub look_around: Option<BotLookAroundConfig>,
}

/// Request to update mutable properties of an existing Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBotRequest {
    pub bot_id: BotId,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub avatar: Option<BotAvatar>,
    #[serde(default)]
    pub reply_style: Option<BotReplyStyle>,
    #[serde(default)]
    pub soul: Option<String>,
    #[serde(default)]
    pub default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    pub autonomy_preset: Option<BotAutonomyPreset>,
    #[serde(default)]
    pub execution_policy: Option<BotExecutionPolicy>,
    #[serde(default)]
    pub allowed_project_ids: Option<Vec<ProjectId>>,
    #[serde(default)]
    pub skill_project_ids: Option<Vec<ProjectId>>,
    #[serde(default)]
    pub memory_config: Option<BotMemoryConfig>,
    #[serde(default)]
    pub look_around: Option<BotLookAroundConfig>,
}

/// Target for handing an existing workspace/worktree over to a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HandOverTarget {
    ExistingBot { bot_id: BotId },
    NewBotFromBranch { name: Option<String> },
}

/// Request for transactional `Hand to bot` workspace transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOverWorkspaceRequest {
    pub workspace_id: WorkspaceId,
    pub target: HandOverTarget,
    #[serde(default)]
    pub goal: Option<String>,
}

/// Result of handing a workspace over to a Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOverWorkspaceResult {
    pub bot: BotRecord,
    pub item: BotItem,
    pub home_session_id: VibexSessionId,
    pub linked_session_ids: Vec<VibexSessionId>,
}

/// Inline interactive offer emitted by a Bot inside a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOfferCard {
    pub offer_id: String,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub action_label: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    pub accepted: bool,
}

/// Live events emitted by the Bot subsystem to connected clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEvent {
    BotCreated {
        bot: BotRecord,
    },
    BotUpdated {
        bot: BotRecord,
    },
    BotDeleted {
        bot_id: BotId,
    },
    BotExpressionChanged {
        bot_id: BotId,
        expression: BotExpressionState,
    },
    ItemUpserted {
        item: BotItem,
    },
    WaitUpdated {
        wait: BotWait,
    },
    MemoryChanged {
        bot_id: BotId,
        journal_id: Option<String>,
    },
    NeedsYouUpdated {
        bot_id: BotId,
        pending_count: usize,
    },
    FirstLookUpdated {
        snapshot: FirstLookSnapshot,
    },
}

/// Request payload for sending a user message to a Bot conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendBotMessageRequest {
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::MessageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_label: Option<String>,
}

/// Request payload for saving an explicit memory note on a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveBotMemoryRequest {
    pub bot_id: BotId,
    pub scope: BotMemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub note: String,
}

/// Request payload for forgetting a memory note on a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgetBotMemoryRequest {
    pub bot_id: BotId,
    pub scope: BotMemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub target: String,
}

/// Filter category for the full `Items` panel (`P2-T01`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotItemFilter {
    #[default]
    All,
    NeedsYou,
    InProgress,
    Waiting,
    Planned,
    Done,
    Canceled,
}

impl BotItemFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::NeedsYou,
        Self::InProgress,
        Self::Waiting,
        Self::Planned,
        Self::Done,
        Self::Canceled,
    ];

    pub const fn matches(self, status: BotItemStatus) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => matches!(status, BotItemStatus::NeedsYou),
            Self::InProgress => matches!(status, BotItemStatus::Working),
            Self::Waiting => matches!(status, BotItemStatus::Waiting),
            Self::Planned => matches!(status, BotItemStatus::Planned),
            Self::Done => matches!(status, BotItemStatus::Done),
            Self::Canceled => matches!(status, BotItemStatus::Canceled),
        }
    }
}

/// Smart local-timezone snooze option computed on the client and persisted as UTC (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSnoozePreset {
    pub key: String,
    pub label: String,
    pub until_ms: i64,
}

/// One entry in the 24-hour `Today` digest (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodayEntry {
    pub id: String,
    pub bot_id: BotId,
    pub bot_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_number: Option<u64>,
    pub title: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    pub timestamp_ms: i64,
    pub is_blocker: bool,
}

/// Dual-section 24-hour digest summarizing delivered outputs and human blockers (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodayDigest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub window_hours: u32,
    pub generated_at_ms: i64,
    pub delivered: Vec<BotTodayEntry>,
    pub blockers: Vec<BotTodayEntry>,
}

/// Trigger configuration stored inside `BotWait.trigger` for `watch_pr` waits (`P2-T04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPrWatchTrigger {
    pub repo: String,
    pub pr_number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    pub owner_login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<AgentDelegationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
}

/// Event signal delivered to a `watch_pr` wait (`P2-T04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotPrWatchSignal {
    CiPassed,
    CiFailed { summary: String },
    MergeConflict { summary: String },
    ReviewComment { author_login: String, body: String },
    Merged,
    Closed,
    TimedOut,
}

/// Durable metadata describing a quota-induced Bot suspension (`P2-T06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotQuotaSuspension {
    pub bot_id: BotId,
    pub agent_id: String,
    pub reason: String,
    pub resume_at_ms: i64,
    pub wait_id: BotWaitId,
    #[serde(default)]
    pub suspended_worker_session_ids: Vec<VibexSessionId>,
}

/// Proposal produced by an overnight tool-free memory `Tidy-up` pass (`P2-T07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTidyUpProposal {
    pub proposed_global_markdown: String,
    #[serde(default)]
    pub archived_lines: Vec<String>,
    #[serde(default)]
    pub recategorized_count: usize,
    #[serde(default)]
    pub note: Option<String>,
}

/// Outcome of validating and applying a memory `Tidy-up` pass (`P2-T07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTidyUpOutcome {
    pub journal_id: String,
    pub summary: String,
    pub archived_count: usize,
    pub added_count: usize,
    pub recategorized_count: usize,
    pub final_line_count: usize,
    pub can_undo: bool,
}

/// Lifecycle state of an `Up next` proactive suggestion (`P2-T08`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSuggestionStatus {
    Listed,
    Started,
    Dismissed,
}

/// Proactive read-only `Look around` suggestion (`P2-T08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotUpNextSuggestion {
    pub id: String,
    pub bot_id: BotId,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orphan_workspace_id: Option<WorkspaceId>,
    pub status: BotSuggestionStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Request for a zero-pollution `/btw` side question anchored on a Bot conversation (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBtwRequest {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_sequence: Option<u64>,
    pub question: String,
}

/// Response to a `/btw` side question, carrying the context summary for 1-click Fork (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBtwResponse {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub question: String,
    pub answer: String,
    pub context_message_count: usize,
    pub created_at_ms: i64,
}

/// Request to fork a `/btw` side exchange into a standalone Bot thread (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBtwForkRequest {
    pub bot_id: BotId,
    pub source_session_id: VibexSessionId,
    pub question: String,
    pub answer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Subtle ghost suggestion shown in an empty Bot composer (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSuggestedReply {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Manifest embedded inside a portable `.vibex-bot.tar.gz` migration bundle (`P2-T10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBundleManifest {
    pub format_version: u32,
    pub exported_at_ms: i64,
    pub name: String,
    pub slug: String,
    pub description: String,
    #[serde(default)]
    pub template_id: Option<BotTemplateId>,
    pub avatar: BotAvatar,
    pub reply_style: BotReplyStyle,
    pub autonomy_preset: BotAutonomyPreset,
    pub memory_config: BotMemoryConfig,
    pub look_around: BotLookAroundConfig,
    pub includes_memory: bool,
    pub soul_sha256: String,
}

/// Result of exporting a Bot migration bundle (`P2-T10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExportBundleResult {
    pub file_name: String,
    pub manifest: BotBundleManifest,
    pub archive_base64: String,
    pub redacted_secret_count: usize,
}

/// Typed Bot RPC action transported over the shared remote gateway envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "payload", rename_all = "snake_case")]
pub enum RemoteBotAction {
    ListBots {
        #[serde(default)]
        include_archived: bool,
    },
    GetBot {
        bot_id: BotId,
    },
    CreateBot(Box<CreateBotRequest>),
    UpdateBot {
        bot_id: BotId,
        request: Box<UpdateBotRequest>,
    },
    DeleteBot {
        bot_id: BotId,
    },
    PauseBot {
        bot_id: BotId,
    },
    ResumeBot {
        bot_id: BotId,
    },
    PauseAllBots,
    StartFreshHomeChat {
        bot_id: BotId,
    },
    CreateBotThread {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    ListBotSessions {
        bot_id: BotId,
    },
    SendBotMessage(Box<SendBotMessageRequest>),
    GetBotStatus {
        bot_id: BotId,
    },
    ListBotStatuses,
    ListNeedsYou {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    MarkInboxState {
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
    },
    MemorySnapshot {
        bot_id: BotId,
    },
    SaveMemory(SaveBotMemoryRequest),
    ForgetMemory(ForgetBotMemoryRequest),
    UndoMemory {
        bot_id: BotId,
        entry_id: String,
    },
    ResolveSoulDrift {
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
    },
    ListItems {
        bot_id: BotId,
        #[serde(default)]
        include_closed: bool,
    },
    UpdateItemStatus {
        item_id: BotItemId,
        status: BotItemStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    SnoozeItem {
        item_id: BotItemId,
        until_ms: i64,
    },
    DismissItem {
        item_id: BotItemId,
    },
    AcceptOffer {
        bot_id: BotId,
        offer_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant_project_id: Option<ProjectId>,
    },
    ListWaits {
        bot_id: BotId,
    },
    CancelWait {
        wait_id: BotWaitId,
    },
    HandOverWorkspace(Box<HandOverWorkspaceRequest>),
    GetTodayDigest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_hours: Option<u32>,
    },
    RunTidyUp {
        bot_id: BotId,
        proposal: BotTidyUpProposal,
    },
    ListSuggestions {
        bot_id: BotId,
    },
    UpdateSuggestion {
        bot_id: BotId,
        suggestion_id: String,
        status: BotSuggestionStatus,
    },
    AskBtw(BotBtwRequest),
    ForkBtwToThread(BotBtwForkRequest),
    ExportBundle {
        bot_id: BotId,
        #[serde(default = "default_true")]
        include_memory: bool,
    },
    ImportBundle {
        archive_base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name_override: Option<String>,
    },
}

impl RemoteBotAction {
    pub const fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Self::ListBots { .. }
                | Self::GetBot { .. }
                | Self::ListBotSessions { .. }
                | Self::GetBotStatus { .. }
                | Self::ListBotStatuses
                | Self::ListNeedsYou { .. }
                | Self::MemorySnapshot { .. }
                | Self::ListItems { .. }
                | Self::ListWaits { .. }
                | Self::GetTodayDigest { .. }
                | Self::ListSuggestions { .. }
                | Self::AskBtw(_)
                | Self::ExportBundle { .. }
        )
    }
}

/// Authenticated remote RPC envelope for all Bot operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBotRpcRequest {
    pub auth: crate::RemoteAuthProof,
    pub request: RemoteBotAction,
}

fn default_bot_safety() -> AgentSessionSafety {
    AgentSessionSafety::workspace_write_ask_on_risk()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_record_serde_round_trip() {
        let record = BotRecord {
            id: BotId::new(),
            slug: "engineering-partner".to_string(),
            name: "Engineering Partner".to_string(),
            description: "Handles multi-repo worktree delegation".to_string(),
            template_id: Some(BotTemplateId::EngineeringPartner),
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            soul: "# Soul\nStay calm and verify facts.".to_string(),
            soul_sha256: "abc123".to_string(),
            paused: false,
            first_look_completed: false,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::Cautious,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: vec![ProjectId::new()],
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: Some(VibexSessionId::new()),
            accepted_offers: vec!["grant-repo:1".to_string()],
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
            archived_at_ms: None,
        };
        let encoded = serde_json::to_string(&record).unwrap();
        let decoded: BotRecord = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, record);
    }

    #[test]
    fn dark_avatar_colors_match_expected_subset() {
        assert!(BotAvatarColor::Obsidian.is_dark());
        assert!(BotAvatarColor::Indigo.is_dark());
        assert!(!BotAvatarColor::Amber.is_dark());
        assert!(!BotAvatarColor::Sky.is_dark());
    }
}
