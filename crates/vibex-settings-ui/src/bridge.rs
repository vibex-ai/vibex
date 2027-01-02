//! Typed bidirectional bridge between the desktop GPUI host and the NSH
//! Settings UI (`vibex-settings-ui`).
//!
//! Host → NSH pushes dirty-gated immutable [`SettingsSnapshot`] updates (using
//! `Arc` for large collections). NSH → Host emits strongly-typed
//! [`SettingsCommand`] actions executed on GPUI / Tokio by the desktop host.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vibex_core::{
    AgentAutoUpdateMode, AgentUpdateCheckInterval, BrowserCaptureQuality, ComputerApprovalPolicy,
    GatewayUserAgentMode, IntelligentUiMode,
};
use vibex_desktop_model::{
    AppearanceUiState, BackgroundImageFit, BottomTerminalSpan, BrowserLinkOpenMode,
    BrowserSearchEngine, BrowserStartPage, BrowserUiState, CloseBehavior, ComposerQueueSendMode,
    ComputerPanelMode, ComputerUiState, DesktopBehaviorUiState, DeveloperUiState,
    EditorAutosaveMode, EditorTabDisplayMode, HelperAiSource, HelperAiUiState, LocaleMode,
    MessageSendKey, NetworkProxyMode, NetworkProxyUiState, NewSessionLocation,
    PhoneLivePreviewRoute, PhoneUiState, PreviewWindowMode, ReasoningDisplayMode,
    ReasoningExpansionMode, RepoHubDefaultTab, RightPanelSplitPolicy, RightWorkbenchStyle,
    SessionContentWidthMode, SessionUiState, SidebarHierarchyMode, SidebarLayoutStyle,
    SidebarModeTabOrder, SidebarMultiInstanceLayout, SidebarTopNavItem, SpeechAcceleration,
    SpeechSttSource, SpeechUiState, StartupDestination, TerminalOpenMode,
    TerminalPreferencesUiState, TerminalWorkingDirectory, ThemeMode, UpdateChannelPreference,
    WorkbenchUiState, WorkspaceStateScope, WorkspaceSurfaceStyle,
};

use crate::theme::{SettingsThemePalette, ThemeRgba};

// ---------------------------------------------------------------------------
// Locale
// ---------------------------------------------------------------------------

pub type SettingsLocale = vibex_nsh_ui::NshLocale;

// ---------------------------------------------------------------------------
// Sections & Navigation Taxonomy
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Appearance,
    Layout,
    Workbench,
    Connections,
    OperatorAccess,
    Channels,
    Session,
    Archived,
    HelperAi,
    Bot,
    RepoHub,
    Terminal,
    Browser,
    Computer,
    Phone,
    Speech,
    ComputeWorkers,
    Shortcuts,
    Data,
    Developer,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 22] = [
        Self::General,
        Self::Appearance,
        Self::Layout,
        Self::Shortcuts,
        Self::Workbench,
        Self::Session,
        Self::Archived,
        Self::Bot,
        Self::HelperAi,
        Self::RepoHub,
        Self::Terminal,
        Self::Browser,
        Self::Computer,
        Self::Phone,
        Self::Speech,
        Self::ComputeWorkers,
        Self::Connections,
        Self::OperatorAccess,
        Self::Channels,
        Self::Data,
        Self::Developer,
        Self::About,
    ];

    pub fn label(self, locale: SettingsLocale) -> &'static str {
        match self {
            Self::General => locale.tr("General", "通用", "一般"),
            Self::Appearance => locale.tr("Appearance", "外观", "外觀"),
            Self::Layout => locale.tr("Layout", "布局", "佈局"),
            Self::Shortcuts => locale.tr("Shortcuts", "快捷键", "快捷鍵"),
            Self::Workbench => locale.tr("Workbench", "工作台", "工作台"),
            Self::Session => locale.tr("Session", "会话", "工作階段"),
            Self::Archived => locale.tr("Archived", "归档", "封存"),
            Self::HelperAi => locale.tr("Helper AI", "辅助 AI", "輔助 AI"),
            Self::Bot => locale.tr("Bot", "Bot", "Bot"),
            Self::RepoHub => locale.tr("Repo Hub", "仓库中心", "倉庫中心"),
            Self::Terminal => locale.tr("Terminal", "终端", "終端機"),
            Self::Browser => locale.tr("Browser", "浏览器", "瀏覽器"),
            Self::Computer => locale.tr("Computer", "电脑操作", "電腦操作"),
            Self::Phone => locale.tr("Phone control", "手机控制", "手機控制"),
            Self::Speech => locale.tr("Speech", "语音输入", "語音輸入"),
            Self::ComputeWorkers => locale.tr("Compute workers", "计算节点", "運算節點"),
            Self::Connections => locale.tr("Remote instances", "远端实例", "遠端實例"),
            Self::OperatorAccess => locale.tr("External control", "外部控制", "外部控制"),
            Self::Channels => locale.tr("IM channels", "IM 渠道", "IM 頻道"),
            Self::Data => locale.tr("Data & Diagnostics", "数据与诊断", "資料與診斷"),
            Self::Developer => locale.tr("Developer", "开发者", "開發者"),
            Self::About => locale.tr("About", "关于", "關於"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NavGroupSpec {
    pub label: Option<(&'static str, &'static str, &'static str)>,
    pub sections: &'static [SettingsSection],
}

pub const NAV_GROUPS: [NavGroupSpec; 5] = [
    NavGroupSpec {
        label: None,
        sections: &[
            SettingsSection::General,
            SettingsSection::Appearance,
            SettingsSection::Layout,
            SettingsSection::Shortcuts,
        ],
    },
    NavGroupSpec {
        label: Some(("WORKSPACE", "工作区", "工作區")),
        sections: &[
            SettingsSection::Workbench,
            SettingsSection::Session,
            SettingsSection::Archived,
            SettingsSection::Bot,
            SettingsSection::HelperAi,
            SettingsSection::RepoHub,
        ],
    },
    NavGroupSpec {
        label: Some(("TOOLS & CONTROL", "工具与控制", "工具與控制")),
        sections: &[
            SettingsSection::Terminal,
            SettingsSection::Browser,
            SettingsSection::Computer,
            SettingsSection::Phone,
            SettingsSection::Speech,
            SettingsSection::ComputeWorkers,
        ],
    },
    NavGroupSpec {
        label: Some(("CONNECTIONS", "连接", "連線")),
        sections: &[
            SettingsSection::Connections,
            SettingsSection::OperatorAccess,
            SettingsSection::Channels,
        ],
    },
    NavGroupSpec {
        label: Some(("SYSTEM", "系统", "系統")),
        sections: &[
            SettingsSection::Data,
            SettingsSection::Developer,
            SettingsSection::About,
        ],
    },
];

// ---------------------------------------------------------------------------
// Appearance & Theme Preview Snapshots
// ---------------------------------------------------------------------------

pub type SettingsUiAppearance = vibex_nsh_ui::NshUiAppearance;

/// Compact color swatch for rendering miniature theme previews inside NSH.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeSwatchColors {
    pub background: ThemeRgba,
    pub sidebar: ThemeRgba,
    pub sidebar_accent: ThemeRgba,
    pub card: ThemeRgba,
    pub primary: ThemeRgba,
    pub muted_line: ThemeRgba,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeVariantSnapshot {
    pub id: String,
    pub name: String,
    pub colors: ThemeSwatchColors,
}

/// One card in the Appearance theme palette grid (either a paired light+dark
/// family or a standalone light/dark theme).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePaletteCardSnapshot {
    pub family_name: String,
    pub light: Option<ThemeVariantSnapshot>,
    pub dark: Option<ThemeVariantSnapshot>,
}

// ---------------------------------------------------------------------------
// General: Local TUI Clients
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LocalClientsStatusSnapshot {
    #[default]
    Loading,
    Ready {
        enabled: bool,
        running: bool,
        busy: bool,
        address: Option<String>,
        port_conflict: Option<String>,
        error: Option<String>,
    },
    Unavailable,
}

// ---------------------------------------------------------------------------
// Tools & Control: Phone control paired devices
// ---------------------------------------------------------------------------

/// Availability state of the paired phones list on the Phone control page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PhoneDevicesStatus {
    #[default]
    Loading,
    Ready,
    /// Desktop is attached to a remote runtime; paired phones belong to the
    /// local runtime they are paired with.
    Unavailable,
}

/// Semantic tone for a phone device's virtual-screen / control-state badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PhoneDeviceTone {
    #[default]
    Muted,
    Info,
    Success,
    Warning,
    Danger,
}

/// One paired phone shown on the Phone control settings page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PairedPhoneDeviceRow {
    pub device_id: String,
    pub name: String,
    pub permission_label: String,
    pub activity_label: String,
    pub online: bool,
    pub revoked: bool,
    pub phone_control_present: bool,
    pub phone_control_allowed: bool,
    pub vscreen_pill: Option<(String, PhoneDeviceTone)>,
}

/// Snapshot of paired phone devices on the Phone control settings page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhoneDevicesSnapshot {
    pub status: PhoneDevicesStatus,
    pub devices: Vec<PairedPhoneDeviceRow>,
    /// Device ids with a toggle or management mutation in flight.
    pub busy_ids: Vec<String>,
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// Tools & Control: Compute workers (issue #45)
// ---------------------------------------------------------------------------

/// Whether the compute-worker page can show anything.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ComputeWorkersStatus {
    #[default]
    Loading,
    Ready,
    /// The desktop is attached to a remote runtime; compute workers are
    /// managed by the runtime they are paired with.
    Unavailable,
}

/// One paired compute worker.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputeWorkerRow {
    pub device_id: String,
    pub name: String,
    pub active: bool,
    pub connected: bool,
    /// The worker advertises `compute_exec.jobs.v1`.
    pub runs_jobs: bool,
    /// A human allowed agents to use it.
    pub enabled: bool,
    /// `os/arch` from the worker's last status, when known.
    pub platform: Option<String>,
    pub version: Option<String>,
    pub accepting_jobs: bool,
    /// Why the worker refuses jobs (`compute_platform_unsupported`,
    /// `compute_worker_unhealthy`, …), when it does.
    pub unavailable_reason: Option<String>,
    pub running: u32,
    pub queued: u32,
}

/// What a worker deleted for one job.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputeReceiptRow {
    pub reason: String,
    pub files: u64,
    pub dirs: u64,
    pub links: u64,
    pub bytes: u64,
    pub verified: bool,
    pub manifest_sha256: Option<String>,
}

/// One job on a worker.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputeJobRow {
    pub job_id: String,
    pub device_id: String,
    pub worker_name: String,
    pub command: String,
    pub state: String,
    pub exit_code: Option<i64>,
    pub error_code: Option<String>,
    pub duration_ms: Option<i64>,
    pub output_bytes: u64,
    pub finished: bool,
    pub disconnected: bool,
    pub receipt: Option<ComputeReceiptRow>,
}

/// A worker pairing code minted from the page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputeWorkerPairingRow {
    pub code: String,
    /// `vibex-server worker pair …` to run on the worker, when this runtime
    /// is reachable over Tailscale or Direct.
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputeWorkersSnapshot {
    pub status: ComputeWorkersStatus,
    pub workers: Vec<ComputeWorkerRow>,
    pub jobs: Vec<ComputeJobRow>,
    /// Worker ids, job ids and `"pairing"` with an action in flight. Each
    /// kind of action runs on its own, so a toggle never cancels a cancel.
    pub busy_ids: Vec<String>,
    pub error: Option<String>,
    pub pairing: Option<ComputeWorkerPairingRow>,
}

// ---------------------------------------------------------------------------
// Data & Diagnostics: Storage Usage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StorageUsageBreakdown {
    pub total_bytes: u64,
    pub database_bytes: u64,
    pub sessions_bytes: u64,
    pub terminals_bytes: u64,
    pub attachments_bytes: u64,
    pub diagnostics_bytes: u64,
    pub agent_installations_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StorageUsageSnapshot {
    #[default]
    Unloaded,
    Loading,
    Ready(StorageUsageBreakdown),
    Unavailable,
}

// ---------------------------------------------------------------------------
// Helper AI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperAiGatewayModelItem {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperAiProviderItem {
    pub id: String,
    pub name: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperAiAgentItem {
    pub id: String,
    pub label: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HelperAiCatalogSnapshot {
    pub loaded: bool,
    pub providers_loaded: bool,
    pub agents_loaded: bool,
    pub gateway_running: bool,
    pub gateway_models: Vec<HelperAiGatewayModelItem>,
    pub providers: Vec<HelperAiProviderItem>,
    pub agents: Vec<HelperAiAgentItem>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HelperAiTestSnapshot {
    #[default]
    Idle,
    Running,
    Passed(String),
    Failed(String),
}

// ---------------------------------------------------------------------------
// Connections (SSH / WSL / Direct Paired Runtimes)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionRowStatus {
    Connected,
    Offline,
    NeedsAttention,
    Connecting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionTransport {
    Ssh,
    Wsl,
    Direct,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionRowSnapshot {
    pub id: String,
    pub name: String,
    pub alias: String,
    pub user: String,
    pub host: String,
    pub port: u16,
    pub version: Option<String>,
    pub status: ConnectionRowStatus,
    pub transport: ConnectionTransport,
    pub wsl_provisioning: bool,
    pub registered_runtime_id: Option<String>,
    pub ssh_operation: Option<String>,
    pub ssh_maintenance_busy: bool,
    pub uses_adopted_home: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSshSetupItem {
    pub profile_id: String,
    pub display_name: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisioningPhase {
    Pending,
    Running,
    Cancelling,
    Ready,
    Failed,
    Cancelled,
}

impl ProvisioningPhase {
    /// Whether the Connections page should show a top callout banner for this
    /// provisioning attempt. Completed (`Ready`) runs belong to their connected
    /// row, and `Cancelled` runs are already finished; only in-flight or
    /// `Failed` attempts keep a page-level entry point to reopen progress.
    pub const fn shows_page_banner(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Running | Self::Cancelling | Self::Failed
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshProvisioningDialogSnapshot {
    pub profile_id: String,
    pub attempt_id: u64,
    pub profile_name: String,
    /// 1-based step number in `1..=total_steps`.
    pub step_index: usize,
    pub total_steps: usize,
    pub step_label: String,
    pub status: ProvisioningPhase,
    pub detail: Option<String>,
    pub error: Option<String>,
    pub diagnostic_summary: Option<String>,
    pub diagnostic_log_command: Option<String>,
    pub log_copy_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslProvisioningDialogSnapshot {
    pub attempt_id: u64,
    pub distro: String,
    pub port: u16,
    /// 1-based step number in `1..=total_steps`.
    pub step_index: usize,
    pub total_steps: usize,
    pub step_label: String,
    pub status: ProvisioningPhase,
    pub detail: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshLogSnapshot {
    pub profile_id: String,
    pub text: String,
    pub error: Option<String>,
    pub loading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshDiscoveredHost {
    pub alias: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConnectionsProbeSnapshot {
    #[default]
    Idle,
    Probing(String),
    Added(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConnectionsSnapshot {
    pub wsl_supported: bool,
    pub rows: Vec<ConnectionRowSnapshot>,
    pub pending_ssh_setups: Vec<PendingSshSetupItem>,
    pub active_ssh_provisioning: Option<SshProvisioningDialogSnapshot>,
    pub ssh_progress_dialog_open: bool,
    pub active_wsl_provisioning: Option<WslProvisioningDialogSnapshot>,
    pub wsl_progress_dialog_open: bool,
    pub ssh_log: Option<SshLogSnapshot>,
    pub discovered_hosts: Vec<SshDiscoveredHost>,
    pub host_warnings: Vec<String>,
    pub probe_state: ConnectionsProbeSnapshot,
    pub wsl_distros: Vec<String>,
    pub wsl_loading: bool,
    pub wsl_error: Option<String>,
    pub wsl_checking: bool,
    pub wsl_check_error: Option<String>,
    pub wsl_dialog_close_seq: u64,
    pub pairing_busy: bool,
    pub pairing_error: Option<String>,
    pub pairing_dialog_close_seq: u64,
    pub bootstrap_command: Option<String>,
    pub bootstrap_error: Option<String>,
}

// ---------------------------------------------------------------------------
// Operator Access
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperatorListenerState {
    #[default]
    Stopped,
    SavedNotRunning,
    Running,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperatorApprovalDefault {
    #[default]
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorPrincipalRow {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub token_prefix: String,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub last_used_at_ms: Option<i64>,
    pub revoked: bool,
    pub default_approval_policy: Option<OperatorApprovalDefault>,
    pub allowed_workspaces: Vec<String>,
    pub allowed_agents: Vec<String>,
    pub rate_limit_per_minute: Option<u32>,
    pub revealed_secret: Option<String>,
    pub revealing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorAuditRow {
    pub timestamp_ms: i64,
    pub principal_name: String,
    pub action: String,
    pub outcome: String,
    pub detail: Option<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorIssuedSecretBanner {
    pub principal_name: String,
    pub secret: String,
    pub mcp_endpoint: String,
    pub is_rotation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OperatorAccessSnapshot {
    pub has_backend: bool,
    pub loading: bool,
    pub saving_config: bool,
    pub busy_principal_id: Option<String>,
    pub issuing_token: bool,
    pub error: Option<String>,
    pub listener_state: OperatorListenerState,
    pub listener_error: Option<String>,
    pub endpoint_url: String,
    pub enabled: bool,
    pub bind_address: String,
    pub port: u16,
    pub public_mode: bool,
    pub allowed_hosts_csv: String,
    pub allowed_origins_csv: String,
    pub default_rate_limit_per_minute: u32,
    pub config_sync_seq: u64,
    pub token_form_close_seq: u64,
    pub principals: Vec<OperatorPrincipalRow>,
    pub audit: Vec<OperatorAuditRow>,
    pub issued_banner: Option<OperatorIssuedSecretBanner>,
}

// ---------------------------------------------------------------------------
// IM Channels (Beta)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImReplyLanguage {
    #[default]
    Host,
    En,
    Zh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImPairedIdentityRow {
    pub id: String,
    pub display_name: String,
    pub handle: Option<String>,
    pub paired_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImSessionBindingRow {
    pub binding_id: String,
    pub conversation_label: String,
    pub session_id: String,
    pub session_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImRecentSessionOption {
    pub session_id: String,
    pub title: String,
    pub project_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImChannelRow {
    pub id: String,
    pub name: String,
    pub kind_label: String,
    pub enabled: bool,
    pub connected: bool,
    pub secret_configured: bool,
    pub status_detail: Option<String>,
    pub bot_token_masked: String,
    pub chat_id: String,
    pub telegram_topic_mode: bool,
    pub reply_language: ImReplyLanguage,
    pub has_default_session: bool,
    pub default_session_id: Option<String>,
    pub default_session_title: Option<String>,
    pub pairing_code: Option<String>,
    pub pairing_expires_at_ms: Option<i64>,
    pub paired_identities: Vec<ImPairedIdentityRow>,
    pub bindings: Vec<ImSessionBindingRow>,
    pub test_result: Option<(bool, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginImChannelOption {
    pub plugin_id: String,
    pub plugin_name: String,
    pub channel_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImChannelsSnapshot {
    pub has_backend: bool,
    pub unavailable: bool,
    pub loading: bool,
    pub creating: bool,
    pub busy_channel_id: Option<String>,
    pub error: Option<String>,
    pub create_close_seq: u64,
    pub last_created_channel_id: Option<String>,
    pub channels: Vec<ImChannelRow>,
    pub recent_sessions: Vec<ImRecentSessionOption>,
    pub available_plugin_channels: Vec<PluginImChannelOption>,
}

// ---------------------------------------------------------------------------
// Archived Sessions / Groups / Folders
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArchivedTypeFilter {
    #[default]
    All,
    Folders,
    Groups,
    Sessions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArchivedSortOrder {
    #[default]
    ArchivedAt,
    LastActiveAt,
    CreatedAt,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArchivedSelectionKey {
    Folder(String),
    Group(String),
    Session(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedSessionItem {
    pub id: String,
    pub title: String,
    pub workspace_root: String,
    pub agent_id: String,
    pub agent_label: String,
    pub agent_brand_identity: String,
    pub is_terminal: bool,
    pub project_id: Option<String>,
    pub project_name: String,
    pub archived_at_label: String,
    pub active_at_label: String,
    pub archived_at_ms: i64,
    pub active_at_ms: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedGroupItem {
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub archived_at_label: String,
    pub archived_at_ms: i64,
    pub active_at_ms: i64,
    pub created_at_ms: i64,
    pub sessions: Vec<ArchivedSessionItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedFolderItem {
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub archived_at_label: String,
    pub archived_at_ms: i64,
    pub active_at_ms: i64,
    pub created_at_ms: i64,
    pub folders: Vec<ArchivedFolderItem>,
    pub groups: Vec<ArchivedGroupItem>,
    pub sessions: Vec<ArchivedSessionItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchivedPreviewRole {
    User,
    Agent,
    Process,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedPreviewTurn {
    pub role: ArchivedPreviewRole,
    pub author: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedSessionPreviewSnapshot {
    pub session_id: String,
    pub title: String,
    pub badge: String,
    pub meta_line: String,
    pub loading: bool,
    pub loading_older: bool,
    pub has_older: bool,
    pub error: Option<String>,
    pub turns: Vec<ArchivedPreviewTurn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedProjectOption {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchivedSnapshot {
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
    pub pending_restore_ids: BTreeSet<String>,
    pub total_session_count: usize,
    pub total_container_count: usize,
    pub has_more: bool,
    pub auto_archive_status_text: Option<String>,
    pub projects: Vec<ArchivedProjectOption>,
    pub folders: Vec<ArchivedFolderItem>,
    pub groups: Vec<ArchivedGroupItem>,
    pub sessions: Vec<ArchivedSessionItem>,
    pub preview: Option<ArchivedSessionPreviewSnapshot>,
}

// ---------------------------------------------------------------------------
// Browser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserProfileSourceItem {
    pub browser_id: String,
    pub browser_name: String,
    pub profile_dir: String,
    pub profile_name: String,
    pub cookie_count: usize,
    pub origin_count: usize,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BrowserProfileSourcesSnapshot {
    #[default]
    Unloaded,
    Loading,
    Ready(Vec<BrowserProfileSourceItem>),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrowserSettingsSnapshot {
    pub remote_runtime_degraded: bool,
    pub clearing: bool,
    pub importing: bool,
    pub import_close_seq: u64,
    pub profile_sources: BrowserProfileSourcesSnapshot,
}

// ---------------------------------------------------------------------------
// Computer Use
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComputerReadinessKind {
    RemoteRuntime,
    DriverMissing,
    DriverUnresponsive,
    Blocked,
    PermissionPending,
    #[default]
    Off,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerCapabilityRow {
    pub name: String,
    pub detail: String,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputerSettingsSnapshot {
    pub readiness: ComputerReadinessKind,
    pub readiness_badge: String,
    pub readiness_note: String,
    pub driver_busy: bool,
    pub driver_installed: bool,
    pub driver_installed_version: Option<String>,
    pub driver_pinned_version: String,
    pub driver_rollback_version: Option<String>,
    pub driver_update_available: bool,
    pub driver_latest_version: Option<String>,
    pub permissions_summary: Option<String>,
    pub platform_note: String,
    pub show_wayland_setting: bool,
    pub wayland_detail: Option<String>,
    pub capabilities: Vec<ComputerCapabilityRow>,
}

// ---------------------------------------------------------------------------
// Speech Runtime & Offline Model Manager Snapshot
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechDownloadSnapshot {
    pub model_id: String,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechModelRowSnapshot {
    pub id: String,
    pub name: String,
    pub description_en: String,
    pub description_zh: String,
    pub size_bytes: u64,
    pub license: String,
    pub recommended: bool,
    pub installed: bool,
    pub linked_source: Option<String>,
    pub loaded: bool,
    pub downloading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpeechRuntimeMetaSnapshot {
    pub runtime_installed: bool,
    pub runtime_version: String,
    pub runtime_supported: bool,
    pub vad_installed: bool,
    pub loaded_model_id: Option<String>,
    pub loaded_backend: Option<String>,
    pub loaded_vad: bool,
    pub cpal_input_available: bool,
    pub default_input_device_name: Option<String>,
    pub download: Option<SpeechDownloadSnapshot>,
    pub models: Vec<SpeechModelRowSnapshot>,
    pub last_error: Option<String>,
}

// ---------------------------------------------------------------------------
// Shortcuts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutCategory {
    Workbench,
    Composer,
    Navigation,
    Runtime,
    Editor,
    ImageEditor,
}

impl ShortcutCategory {
    pub const ALL: [Self; 6] = [
        Self::Workbench,
        Self::Composer,
        Self::Navigation,
        Self::Runtime,
        Self::Editor,
        Self::ImageEditor,
    ];

    pub fn label(self, locale: SettingsLocale) -> &'static str {
        match self {
            Self::Workbench => locale.tr("Workbench", "工作台", "工作台"),
            Self::Composer => locale.tr("Composer", "输入框", "輸入框"),
            Self::Navigation => locale.tr("Navigation", "导航", "導覽"),
            Self::Runtime => locale.tr("Runtime", "运行时", "執行階段"),
            Self::Editor => locale.tr("Editor", "编辑器", "編輯器"),
            Self::ImageEditor => locale.tr("Image editor", "图片编辑器", "圖片編輯器"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRowSnapshot {
    pub action: String,
    pub category: ShortcutCategory,
    pub label: String,
    pub default_binding: String,
    pub current_binding: String,
    pub is_overridden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShortcutsSnapshot {
    pub items: Vec<ShortcutRowSnapshot>,
    pub has_any_override: bool,
    pub validation_error: Option<String>,
    pub modal_close_seq: u64,
}

// ---------------------------------------------------------------------------
// About & Software Update
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AboutUpdatePhase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Verifying,
    ReadyToInstall,
    Installing,
    ExternalManaged,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AboutSettingsSnapshot {
    pub app_name: String,
    pub raw_version: String,
    pub channel_label: String,
    pub running_nightly: bool,
    pub app_version: String,
    pub platform_summary: String,
    pub environment_summary: String,
    pub is_stable_build: bool,
    pub external_package_note: Option<String>,
    pub update_phase: AboutUpdatePhase,
    pub update_badge: String,
    pub update_description: String,
    pub update_action_label: Option<String>,
    pub update_action_busy: bool,
    pub update_tag: Option<String>,
    pub update_published_at: Option<String>,
    pub update_size_label: Option<String>,
    pub update_progress_pct: Option<u8>,
    pub update_release_url: Option<String>,
    pub release_notes_md: Option<Arc<str>>,
    pub release_notes_url: String,
    pub has_whats_new_entries: bool,
    pub show_whats_new_after_update: bool,
    pub issues_url: String,
    pub feature_request_url: String,
    pub discussions_url: String,
    pub website_url: String,
    pub docs_url: String,
    pub license_url: String,
    pub source_url: String,
    pub agent_updates_local_available: bool,
    pub agent_updates_checking: bool,
    pub agent_updates_last_checked_at_ms: Option<i64>,
    pub agent_updates_managed_count: u32,
    pub agent_updates_actionable_count: usize,
}

/// One selectable runtime instance shown in the Settings header switcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsInstanceOption {
    pub runtime_id: String,
    pub label: String,
    pub is_local: bool,
    pub is_online: bool,
    pub is_connecting: bool,
}

/// One reorderable/toggleable tool row for the right workbench settings list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightWorkbenchToolRowSnapshot {
    pub id: String,
    pub label: String,
    pub plugin_name: Option<String>,
    pub visible: bool,
}

/// Snapshot slice powering `SettingsSection::Layout`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSettingsSnapshot {
    pub sidebar_layout_style: SidebarLayoutStyle,
    pub multi_instance_layout: SidebarMultiInstanceLayout,
    pub paired_instance_count: usize,
    pub top_nav_order: Vec<SidebarTopNavItem>,
    pub top_nav_hidden: BTreeSet<SidebarTopNavItem>,
    pub top_nav_customized: bool,
    pub hover_peek_enabled: bool,
    pub auto_follow_active_session: bool,
    pub show_session_activity_time: bool,
    pub auto_collapse_on_stage_page: bool,
    pub right_workbench_style: RightWorkbenchStyle,
    pub right_panel_split_policy: RightPanelSplitPolicy,
    pub right_unified_pin_file_tree: bool,
    pub right_tools: Vec<RightWorkbenchToolRowSnapshot>,
    pub right_tools_customized: bool,
}

impl Default for LayoutSettingsSnapshot {
    fn default() -> Self {
        Self {
            sidebar_layout_style: SidebarLayoutStyle::default(),
            multi_instance_layout: SidebarMultiInstanceLayout::default(),
            paired_instance_count: 0,
            top_nav_order: Vec::new(),
            top_nav_hidden: BTreeSet::new(),
            top_nav_customized: false,
            hover_peek_enabled: true,
            auto_follow_active_session: true,
            show_session_activity_time: true,
            auto_collapse_on_stage_page: false,
            right_workbench_style: RightWorkbenchStyle::default(),
            right_panel_split_policy: RightPanelSplitPolicy::default(),
            right_unified_pin_file_tree: false,
            right_tools: Vec::new(),
            right_tools_customized: false,
        }
    }
}

/// Snapshot of the multi-instance switcher in the Settings header bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsInstanceSwitcherSnapshot {
    pub active_runtime_id: String,
    pub active_label: String,
    pub active_is_local: bool,
    pub active_is_connecting: bool,
    pub options: Vec<SettingsInstanceOption>,
}

// ---------------------------------------------------------------------------
// Root Snapshot
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsSnapshot {
    pub revision: u64,
    pub locale: SettingsLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<SettingsThemePalette>,
    pub ui_appearance: SettingsUiAppearance,
    pub active_section: SettingsSection,
    pub can_undo: bool,
    /// Display name of the currently focused remote runtime, or `None` when
    /// Settings is operating on the local runtime.
    pub remote_authority_label: Option<String>,
    /// Multi-instance switcher metadata for the Settings header bar.
    pub instance_switcher: Arc<SettingsInstanceSwitcherSnapshot>,
    /// Bumped whenever the desktop host triggers FocusSettingsSearch (`/` or Cmd/Ctrl+F).
    pub focus_search_seq: u64,
    /// Bumped when the dialog opens fresh to reset scroll & local transient state.
    pub open_seq: u64,
    /// Optional target setting title to scroll to and highlight (e.g. "Software update").
    pub scroll_to_target: Option<(u64, String)>,
    pub now_ms: i64,

    // Persisted settings state slices
    pub appearance: AppearanceUiState,
    pub layout: LayoutSettingsSnapshot,
    pub desktop_behavior: DesktopBehaviorUiState,
    pub network_proxy: NetworkProxyUiState,
    pub workbench: WorkbenchUiState,
    pub sidebar_hierarchy: SidebarHierarchyMode,
    pub sidebar_top_nav_customized: bool,
    pub repo_hub_sidebar_disabled: bool,
    pub bot_workspace_enabled: bool,
    pub show_bot_created_worktrees: bool,
    pub bot_show_unread_badge: bool,
    pub bot_inspector_width: u32,
    pub bot_sidebar_has_organization: bool,
    pub bot_sidebar_pinned_count: usize,
    pub bot_sidebar_group_count: usize,
    pub editor_autosave: EditorAutosaveMode,
    pub editor_autosave_delay_ms: u64,
    pub project_location_override_count: usize,
    pub session: SessionUiState,
    pub message_reactions_enabled: bool,
    pub composer_queue_mode: ComposerQueueSendMode,
    pub composer_send_key: MessageSendKey,
    pub auto_continue_override_count: usize,
    pub has_remembered_runtime: bool,
    pub terminal: TerminalPreferencesUiState,
    pub browser: BrowserUiState,
    pub computer: ComputerUiState,
    pub phone: PhoneUiState,
    pub speech: SpeechUiState,
    pub speech_provider_profiles: Arc<[(String, String)]>,
    pub helper_ai: HelperAiUiState,
    pub developer: DeveloperUiState,

    // General & Appearance auxiliary catalogs
    pub available_font_families: Arc<[String]>,
    pub available_shells: Arc<[(String, String)]>,
    pub background_image_resolved_path: Option<String>,
    pub active_light_theme_id: String,
    pub active_dark_theme_id: String,
    pub active_light_swatch: ThemeSwatchColors,
    pub active_dark_swatch: ThemeSwatchColors,
    pub theme_palette_cards: Arc<[ThemePaletteCardSnapshot]>,
    pub proxy_testing: bool,
    pub gateway_user_agent_mode: GatewayUserAgentMode,
    pub gateway_user_agent_busy: bool,
    pub gateway_user_agent_available: bool,
    pub local_clients: LocalClientsStatusSnapshot,
    pub phone_devices: Arc<PhoneDevicesSnapshot>,
    pub compute_workers: Arc<ComputeWorkersSnapshot>,

    // Domain snapshots (Arc-shared to avoid deep cloning unchanged domains)
    pub connections: Arc<ConnectionsSnapshot>,
    pub operator_access: Arc<OperatorAccessSnapshot>,
    pub im_channels: Arc<ImChannelsSnapshot>,
    pub archived: Arc<ArchivedSnapshot>,
    pub helper_ai_catalog: Arc<HelperAiCatalogSnapshot>,
    pub helper_ai_test: HelperAiTestSnapshot,
    pub browser_meta: Arc<BrowserSettingsSnapshot>,
    pub computer_meta: Arc<ComputerSettingsSnapshot>,
    pub speech_meta: Arc<SpeechRuntimeMetaSnapshot>,
    pub relay_server_allows_live_preview: bool,
    pub shortcuts: Arc<ShortcutsSnapshot>,
    pub storage_usage: StorageUsageSnapshot,
    pub storage_pending: bool,
    pub has_data_dir: bool,
    pub rc_import_available: bool,
    pub about: Arc<AboutSettingsSnapshot>,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: SettingsLocale::En,
            dark_mode: true,
            theme_palette: None,
            ui_appearance: SettingsUiAppearance::default(),
            active_section: SettingsSection::General,
            can_undo: false,
            remote_authority_label: None,
            instance_switcher: Arc::new(SettingsInstanceSwitcherSnapshot::default()),
            focus_search_seq: 0,
            open_seq: 0,
            scroll_to_target: None,
            now_ms: 0,
            appearance: AppearanceUiState::default(),
            layout: LayoutSettingsSnapshot::default(),
            desktop_behavior: DesktopBehaviorUiState::default(),
            network_proxy: NetworkProxyUiState::default(),
            workbench: WorkbenchUiState::default(),
            sidebar_hierarchy: SidebarHierarchyMode::default(),
            sidebar_top_nav_customized: false,
            repo_hub_sidebar_disabled: false,
            bot_workspace_enabled: true,
            show_bot_created_worktrees: false,
            bot_show_unread_badge: true,
            bot_inspector_width: 360,
            bot_sidebar_has_organization: false,
            bot_sidebar_pinned_count: 0,
            bot_sidebar_group_count: 0,
            editor_autosave: EditorAutosaveMode::default(),
            editor_autosave_delay_ms: 1000,
            project_location_override_count: 0,
            session: SessionUiState::default(),
            message_reactions_enabled: true,
            composer_queue_mode: ComposerQueueSendMode::default(),
            composer_send_key: MessageSendKey::default(),
            auto_continue_override_count: 0,
            has_remembered_runtime: false,
            terminal: TerminalPreferencesUiState::default(),
            browser: BrowserUiState::default(),
            computer: ComputerUiState::default(),
            phone: PhoneUiState::default(),
            speech: SpeechUiState::default(),
            speech_provider_profiles: Arc::from([]),
            helper_ai: HelperAiUiState::default(),
            developer: DeveloperUiState::default(),
            available_font_families: Arc::from([]),
            available_shells: Arc::from([]),
            background_image_resolved_path: None,
            active_light_theme_id: String::new(),
            active_dark_theme_id: String::new(),
            active_light_swatch: ThemeSwatchColors::default(),
            active_dark_swatch: ThemeSwatchColors::default(),
            theme_palette_cards: Arc::from([]),
            proxy_testing: false,
            gateway_user_agent_mode: GatewayUserAgentMode::PassThrough,
            gateway_user_agent_busy: false,
            gateway_user_agent_available: false,
            local_clients: LocalClientsStatusSnapshot::Loading,
            phone_devices: Arc::new(PhoneDevicesSnapshot::default()),
            compute_workers: Arc::new(ComputeWorkersSnapshot::default()),
            connections: Arc::new(ConnectionsSnapshot::default()),
            operator_access: Arc::new(OperatorAccessSnapshot::default()),
            im_channels: Arc::new(ImChannelsSnapshot::default()),
            archived: Arc::new(ArchivedSnapshot::default()),
            helper_ai_catalog: Arc::new(HelperAiCatalogSnapshot::default()),
            helper_ai_test: HelperAiTestSnapshot::Idle,
            browser_meta: Arc::new(BrowserSettingsSnapshot::default()),
            computer_meta: Arc::new(ComputerSettingsSnapshot::default()),
            speech_meta: Arc::new(SpeechRuntimeMetaSnapshot::default()),
            relay_server_allows_live_preview: true,
            shortcuts: Arc::new(ShortcutsSnapshot::default()),
            storage_usage: StorageUsageSnapshot::Unloaded,
            storage_pending: false,
            has_data_dir: true,
            rc_import_available: false,
            about: Arc::new(AboutSettingsSnapshot::default()),
        }
    }
}

// ---------------------------------------------------------------------------
// Commands (NSH → Desktop Host)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCommand {
    // Shell & Dialog lifecycle
    SelectSection(SettingsSection),
    UndoChanges,
    CloseDialog,
    SwitchRuntimeInstance(String),
    OpenExternalUrl(String),
    CopyToClipboard {
        text: String,
        notice: Option<String>,
    },

    // General
    SetLocale(LocaleMode),
    SetCloseBehavior(CloseBehavior),
    SetStartupDestination(StartupDestination),
    SetLaunchAtLogin(bool),
    OpenOnboarding,
    OpenOnboardingNsh,
    SetNetworkProxyMode(NetworkProxyMode),
    SetNetworkProxyUrl(String),
    SetNetworkProxyBypass(String),
    TestNetworkProxy,
    SetGatewayUserAgentMode(GatewayUserAgentMode),
    SetNotificationsEnabled(bool),
    SetLocalClientsEnabled(bool),
    RefreshLocalClients,

    // Compute workers
    RefreshComputeWorkers,
    SetComputeWorkerEnabled {
        device_id: String,
        enabled: bool,
    },
    CancelComputeJob {
        job_id: String,
    },
    CreateComputeWorkerPairing,

    // Appearance
    SetThemeMode(ThemeMode),
    SetThemePair {
        light_id: Option<String>,
        dark_id: Option<String>,
    },
    SetThemeVariant {
        is_dark: bool,
        theme_id: String,
    },
    PickBackgroundImage,
    ClearBackgroundImage,
    SetBackgroundImageFit(BackgroundImageFit),
    SetBackgroundImageDimPercent(u8),
    SetBackgroundImageBlurPercent(u8),
    SetSidebarFrostedGlass(bool),
    SetSidebarFrostedGlassOpacityPercent(u16),
    SetWindowScalePercent(u16),
    SetReducedMotion(bool),
    SetShowHomeArena(bool),
    SetPauseInactiveAnimation(bool),
    SetHighContrast(bool),
    SetInterfaceFontFamily(Option<String>),
    SetInterfaceFontSize(u16),
    SetInterfaceFontWeight(u16),
    SetCodeFontFamily(Option<String>),
    SetCodeFontSize(u16),
    SetCodeFontWeight(u16),
    SetTerminalLigatures(bool),
    SetTerminalOpacityPercent(u16),

    // Layout
    SetWorkspaceSurfaceStyle(WorkspaceSurfaceStyle),
    SetSidebarLayoutStyle(SidebarLayoutStyle),
    SetSidebarMultiInstanceLayout(SidebarMultiInstanceLayout),
    MoveSidebarTopNavItem {
        item: SidebarTopNavItem,
        move_up: bool,
    },
    SetSidebarTopNavItemVisible {
        item: SidebarTopNavItem,
        visible: bool,
    },
    SetSidebarHoverPeekEnabled(bool),
    SetSidebarAutoFollowSession(bool),
    SetSidebarShowActivityTime(bool),
    SetSidebarAutoCollapseOnStage(bool),
    SetRightWorkbenchStyle(RightWorkbenchStyle),
    SetRightPanelSplitPolicy(RightPanelSplitPolicy),
    SetRightUnifiedPinFileTree(bool),
    MoveRightWorkbenchTool {
        id: String,
        move_up: bool,
    },
    SetRightWorkbenchToolVisible {
        id: String,
        visible: bool,
    },
    ResetRightWorkbenchTools,
    SetBottomTerminalSpan(BottomTerminalSpan),
    SetTopbarShowHistoryButtons(bool),
    SetTopbarShowCapabilityPills(bool),

    // Workbench
    SetSidebarHierarchy(SidebarHierarchyMode),
    ResetSidebarTopNavOrder,
    SetSidebarModeTabOrder(SidebarModeTabOrder),
    SetShowGitChangeCount(bool),
    SetDefaultNewSessionLocation(NewSessionLocation),
    ClearProjectLocationOverrides,
    SetPreviewWindowMode(PreviewWindowMode),
    SetWorkspaceStateScope(WorkspaceStateScope),
    SetRememberLayout(bool),
    ResetWorkbenchLayout,
    SetEditorAutosaveMode(EditorAutosaveMode),
    SetEditorAutosaveDelayMs(u64),
    SetEditorTabDisplayMode(EditorTabDisplayMode),
    SetBotWorkspaceEnabled(bool),
    SetShowBotCreatedWorktrees(bool),
    SetBotShowUnreadBadge(bool),
    SetBotInspectorWidth(u32),
    ResetBotSidebarOrganization,
    SetRepoHubSidebarDisabled(bool),
    SetRepoHubDefaultTab(RepoHubDefaultTab),
    SetRepoHubComposerReferences(bool),
    SetRepoHubGitBranchCard(bool),

    // Session
    SetTurnPreviewRail(bool),
    SetShowAgentGenerationStatus(bool),
    SetSessionContentWidth(SessionContentWidthMode),
    SetReasoningDisplayMode(ReasoningDisplayMode),
    SetReasoningExpandedByDefault(bool),
    SetReasoningExpansionMode(ReasoningExpansionMode),
    SetEnhancedCommandExecutionDisplay(bool),
    SetEnhancedFileOperationDisplay(bool),
    SetAutoCollapseToolCalls(bool),
    SetMessageReactionsEnabled(bool),
    SetAutoUpdateSessionTitle(bool),
    SetPredictSessionInput(bool),
    SetIntelligentUiMode(IntelligentUiMode),
    SetInlineCodeHighlightEnabled(bool),
    SetFileHoverPreviewEnabled(bool),
    SetComposerQueueMode(ComposerQueueSendMode),
    SetComposerSendKey(MessageSendKey),
    SetAutoContinueEnabledByDefault(bool),
    ClearAutoContinueOverrides,
    SetNotifyAgentCompleted(bool),
    SetNotifyAgentNeedsInput(bool),
    SetNotifyAgentFailed(bool),
    ClearRememberedRuntime,
    OpenAgentManagement,

    // Archived
    SetAutoArchiveAfterDays(Option<u8>),
    RefreshArchived,
    LoadMoreArchived,
    RestoreArchivedSession(String),
    RestoreArchivedSessionAndOpen(String),
    RestoreArchivedFolder(String),
    RestoreArchivedGroup(String),
    DeleteArchivedSession(String),
    DeleteArchivedFolder(String),
    DeleteArchivedGroup(String),
    RestoreSelectedArchived(Vec<ArchivedSelectionKey>),
    DeleteSelectedArchived(Vec<ArchivedSelectionKey>),
    DeleteAllArchived,
    OpenArchivedSessionPreview(String),
    LoadOlderArchivedPreview(String),
    CloseArchivedSessionPreview,

    // Helper AI
    SetHelperAiSource(HelperAiSource),
    SetHelperAiGatewayModel(Option<String>),
    SetHelperAiProviderProfile(Option<String>),
    SetHelperAiProviderModel(Option<String>),
    SetHelperAiAgentId(Option<String>),
    SetHelperAiAgentModel(Option<String>),
    SetHelperAiTemperatureTenths(u8),
    SetHelperAiMaxOutputTokens(u32),
    SetHelperAiTimeoutSecs(u16),
    SetHelperAiIncludeProjectContext(bool),
    RefreshHelperAiCatalog,
    TestHelperAi,

    // Terminal
    SetTerminalOpenMode(TerminalOpenMode),
    SetTerminalShell(Option<String>),
    SetTerminalWorkingDirectory(TerminalWorkingDirectory),

    // Browser
    SetBrowserLinkOpenMode(BrowserLinkOpenMode),
    SetBrowserStartPage(BrowserStartPage),
    SetBrowserStartPageUrl(String),
    SetBrowserSearchEngine(BrowserSearchEngine),
    SetBrowserSearchEngineUrl(String),
    SetBrowserCaptureQuality(BrowserCaptureQuality),
    SetBrowserDownloadsEnabled(bool),
    ScanBrowserProfiles,
    ImportBrowserProfile {
        browser_id: String,
        profile_dir: String,
    },
    ClearBrowserData,

    // Computer
    SetComputerEnabled(bool),
    SetComputerVirtualDesktop(bool),
    InstallComputerDriver,
    InstallPinnedComputerDriver,
    UpgradeComputerDriver,
    RollbackComputerDriver,
    SetComputerDriverPinned(bool),
    RecheckComputerDriver,
    OpenComputerPanel,
    SetComputerPanelMode(ComputerPanelMode),
    SetComputerAutoOpenPanel(bool),
    SetComputerAutoOpenPanelInSayGo(bool),
    SetComputerApprovalPolicy(ComputerApprovalPolicy),
    SetComputerAllowSelfTarget(bool),
    SetComputerCallTimeoutMs(u64),
    SetComputerWaylandOptIn(Option<bool>),

    // Phone
    RefreshPhoneDevices,
    SetPhoneDeviceAllowed {
        device_id: String,
        allowed: bool,
    },
    RenamePhoneDevice {
        device_id: String,
        name: String,
    },
    RevokePhoneDevice(String),
    RestorePhoneDevice(String),
    DeletePhoneDevice(String),
    OpenPhonePairing,
    SetPhoneLivePreviewEnabled(bool),
    SetPhoneLivePreviewRoute(PhoneLivePreviewRoute),
    SetPhoneLivePreviewMaxWidth(u32),

    // Speech
    SetSpeechEnabled(bool),
    SetSpeechSttSource(SpeechSttSource),
    SetSpeechBuiltinModel(String),
    SetSpeechAcceleration(SpeechAcceleration),
    SetSpeechIdleUnloadSecs(Option<u32>),
    SetSpeechLocalBaseUrl(String),
    SetSpeechProvider {
        profile_id: Option<String>,
        model: String,
    },
    SetSpeechLanguage(Option<String>),
    DownloadSpeechModel(String),
    CancelSpeechDownload,
    LinkSpeechLocalModel(String),
    DeleteSpeechModel(String),
    UnloadSpeechWorker,
    RefreshSpeechStatus,

    // Shortcuts
    SaveShortcut {
        action: String,
        binding: String,
    },
    ResetShortcut(String),
    ResetAllShortcuts,
    ClearShortcutValidationError,

    // Connections
    ConnectionsRefreshDiscovery,
    ConnectionsProbeAndAddSsh(String),
    ConnectionsLoadWslDistros,
    ConnectionsConnectWsl {
        distro: String,
        port_raw: String,
    },
    ConnectionsCloseWslDialog,
    ConnectionsSubmitPairing {
        entry: String,
        server_url: String,
    },
    ConnectionsClosePairingDialog,
    ConnectionsGenerateBootstrap(String),
    ConnectionsClearBootstrap,
    ConnectionsOpenEditSsh(String),
    ConnectionsConnectOrReconnect {
        id: String,
        transport: ConnectionTransport,
    },
    ConnectionsDisconnect {
        id: String,
        transport: ConnectionTransport,
    },
    ConnectionsUpdateSshRuntime(String),
    ConnectionsUninstallSshRuntime {
        profile_id: String,
        remove_home: bool,
    },
    ConnectionsRemove {
        id: String,
        transport: ConnectionTransport,
    },
    ConnectionsResumeSshProvisioning(String),
    ConnectionsCancelSshProvisioning,
    ConnectionsRetrySshProvisioning(String),
    ConnectionsOpenSshProgress(String),
    ConnectionsCloseSshProgress,
    ConnectionsRequestSshLog(String),
    ConnectionsCloseSshLog,
    ConnectionsOpenWslProgress,
    ConnectionsCloseWslProgress,
    ConnectionsRetryWslProvisioning {
        distro: String,
        port: u16,
    },

    // Operator Access
    OperatorRefresh,
    OperatorSaveConfig {
        enabled: bool,
        bind_address: String,
        port: u16,
        public_mode: bool,
        allowed_hosts_csv: String,
        allowed_origins_csv: String,
        default_rate_limit_per_minute: u32,
    },
    OperatorIssueToken {
        name: String,
        scopes: Vec<String>,
        ttl_days: u32,
        default_approval_policy: Option<OperatorApprovalDefault>,
        allowed_workspaces_csv: String,
        allowed_agents_csv: String,
        rate_limit_per_minute: Option<u32>,
    },
    OperatorUpdatePrincipal {
        principal_id: String,
        name: String,
        scopes: Vec<String>,
        default_approval_policy: Option<OperatorApprovalDefault>,
        allowed_workspaces_csv: String,
        allowed_agents_csv: String,
        rate_limit_per_minute: Option<u32>,
    },
    OperatorRevealSecret(String),
    OperatorCopySecret(String),
    OperatorHideSecret(String),
    OperatorRotateToken(String),
    OperatorRevokePrincipal(String),
    OperatorDeletePrincipal(String),
    OperatorDismissIssuedBanner,

    // IM Channels
    ImChannelsRefresh,
    ImChannelsCreateTelegram {
        name: String,
        bot_token: String,
        chat_id: String,
        topic_mode: bool,
    },
    ImChannelsCreatePlugin {
        name: String,
        plugin_id: String,
        channel_id: String,
        chat_id: Option<String>,
        require_mention_in_groups: bool,
    },
    ImChannelsSetEnabled {
        channel_id: String,
        enabled: bool,
    },
    ImChannelsTest(String),
    ImChannelsDelete(String),
    ImChannelsGeneratePairingCode(String),
    ImChannelsRevokeIdentity {
        channel_id: String,
        identity_id: String,
    },
    ImChannelsUnbindSession {
        channel_id: String,
        binding_id: String,
    },
    ImChannelsSetDefaultSession {
        channel_id: String,
        session_id: Option<String>,
    },
    ImChannelsSetReplyLanguage {
        channel_id: String,
        language: ImReplyLanguage,
    },

    // Data & Diagnostics
    RefreshStorageUsage,
    ClearSessionsAndAttachments,
    ClearTerminalData,
    OpenDataDirectory,
    ImportRcData,
    ClearDiagnosticData,
    OpenUsageStatistics,
    OpenDiagnosticsManagement,

    // Developer
    SetShowFpsMonitor(bool),
    SetImChannelsBeta(bool),
    SetWorkflowsBeta(bool),

    // About
    AboutTriggerUpdateAction,
    SetUpdateChannel(UpdateChannelPreference),
    SetAutoUpdate(bool),
    SetShowUpdatePrompts(bool),
    OpenWhatsNew,
    SetShowWhatsNewAfterUpdate(bool),
    SetAgentUpdatesAutoCheck(bool),
    SetAgentUpdatesCheckInterval(AgentUpdateCheckInterval),
    SetAgentUpdatesShowPrompts(bool),
    SetAgentUpdatesNotifyOs(bool),
    SetAgentUpdatesAutoMode(AgentAutoUpdateMode),
    CheckAgentUpdatesNow,
}

// ---------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------

/// Typed snapshot + command bridge for the desktop Settings surface.
pub type SettingsBridge = vibex_nsh_ui::NshBridge<Arc<SettingsSnapshot>, SettingsCommand>;

/// Optional map helper for operator scope lookup / formatting.
pub type OperatorScopeMap = BTreeMap<String, Vec<String>>;
