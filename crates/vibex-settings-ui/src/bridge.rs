//! Typed bidirectional bridge between the desktop GPUI host and the NSH
//! Settings UI (`vibex-settings-ui`).
//!
//! Host → NSH pushes dirty-gated immutable [`SettingsSnapshot`] updates (using
//! `Arc` for large collections). NSH → Host emits strongly-typed
//! [`SettingsCommand`] actions executed on GPUI / Tokio by the desktop host.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use vibex_core::{BrowserCaptureQuality, ComputerApprovalPolicy, IntelligentUiMode};
use vibex_desktop_model::{
    AppearanceUiState, BackgroundImageFit, BrowserSearchEngine, BrowserStartPage, BrowserUiState,
    CloseBehavior, ComposerQueueSendMode, ComputerPanelMode, ComputerUiState,
    DesktopBehaviorUiState, DeveloperUiState, EditorAutosaveMode, HelperAiSource, HelperAiUiState,
    LocaleMode, MessageSendKey, NetworkProxyMode, NetworkProxyUiState, NewSessionLocation,
    PhoneLivePreviewRoute, PhoneUiState, PreviewWindowMode, ReasoningDisplayMode,
    ReasoningExpansionMode, SessionContentWidthMode, SessionUiState, SidebarHierarchyMode,
    StartupDestination, TerminalOpenMode, TerminalPreferencesUiState, TerminalWorkingDirectory,
    ThemeMode, UpdateChannelPreference, WorkbenchUiState, WorkspaceStateScope,
};

use crate::theme::{SettingsThemePalette, ThemeRgba};

// ---------------------------------------------------------------------------
// Locale
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsLocale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl SettingsLocale {
    pub const fn from_shared(locale: vibex_ui::locale::Locale) -> Self {
        match locale {
            vibex_ui::locale::Locale::En => Self::En,
            vibex_ui::locale::Locale::ZhCn => Self::ZhCn,
            vibex_ui::locale::Locale::ZhTw => Self::ZhTw,
            vibex_ui::locale::Locale::Ja => Self::Ja,
            vibex_ui::locale::Locale::Ko => Self::Ko,
            vibex_ui::locale::Locale::De => Self::De,
            vibex_ui::locale::Locale::Fr => Self::Fr,
            vibex_ui::locale::Locale::Es => Self::Es,
            vibex_ui::locale::Locale::PtBr => Self::PtBr,
            vibex_ui::locale::Locale::Ru => Self::Ru,
        }
    }

    pub const fn shared(self) -> vibex_ui::locale::Locale {
        match self {
            Self::En => vibex_ui::locale::Locale::En,
            Self::ZhCn => vibex_ui::locale::Locale::ZhCn,
            Self::ZhTw => vibex_ui::locale::Locale::ZhTw,
            Self::Ja => vibex_ui::locale::Locale::Ja,
            Self::Ko => vibex_ui::locale::Locale::Ko,
            Self::De => vibex_ui::locale::Locale::De,
            Self::Fr => vibex_ui::locale::Locale::Fr,
            Self::Es => vibex_ui::locale::Locale::Es,
            Self::PtBr => vibex_ui::locale::Locale::PtBr,
            Self::Ru => vibex_ui::locale::Locale::Ru,
        }
    }

    pub fn tr(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        self.shared().text(en, zh_cn, zh_tw)
    }

    pub fn tr_fmt(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut out = self.tr(en, zh_cn, zh_tw).to_string();
        for (k, v) in args {
            out = out.replace(&format!("{{{k}}}"), v);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Sections & Navigation Taxonomy
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Appearance,
    Workbench,
    Connections,
    OperatorAccess,
    Channels,
    Session,
    Archived,
    HelperAi,
    Terminal,
    Browser,
    Computer,
    Phone,
    ComputeWorkers,
    Shortcuts,
    Data,
    Developer,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 18] = [
        Self::General,
        Self::Appearance,
        Self::Shortcuts,
        Self::Workbench,
        Self::Session,
        Self::Archived,
        Self::HelperAi,
        Self::Terminal,
        Self::Browser,
        Self::Computer,
        Self::Phone,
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
            Self::Shortcuts => locale.tr("Shortcuts", "快捷键", "快捷鍵"),
            Self::Workbench => locale.tr("Workbench", "工作台", "工作台"),
            Self::Session => locale.tr("Session", "会话", "工作階段"),
            Self::Archived => locale.tr("Archived", "归档", "封存"),
            Self::HelperAi => locale.tr("Helper AI", "辅助 AI", "輔助 AI"),
            Self::Terminal => locale.tr("Terminal", "终端", "終端機"),
            Self::Browser => locale.tr("Browser", "浏览器", "瀏覽器"),
            Self::Computer => locale.tr("Computer", "电脑操作", "電腦操作"),
            Self::Phone => locale.tr("Phone", "手机", "手機"),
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
            SettingsSection::Shortcuts,
        ],
    },
    NavGroupSpec {
        label: Some(("WORKSPACE", "工作区", "工作區")),
        sections: &[
            SettingsSection::Workbench,
            SettingsSection::Session,
            SettingsSection::Archived,
            SettingsSection::HelperAi,
        ],
    },
    NavGroupSpec {
        label: Some(("TOOLS & CONTROL", "工具与控制", "工具與控制")),
        sections: &[
            SettingsSection::Terminal,
            SettingsSection::Browser,
            SettingsSection::Computer,
            SettingsSection::Phone,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsUiAppearance {
    pub interface_font_size_px: u16,
    pub code_font_size_px: u16,
    pub window_scale_percent: u16,
    pub ui_font_family: Option<String>,
    pub code_font_family: Option<String>,
    pub reduced_motion: bool,
}

impl Default for SettingsUiAppearance {
    fn default() -> Self {
        Self {
            interface_font_size_px: 14,
            code_font_size_px: 13,
            window_scale_percent: 100,
            ui_font_family: None,
            code_font_family: None,
            reduced_motion: false,
        }
    }
}

impl SettingsUiAppearance {
    pub fn ui_font_scale(&self) -> f32 {
        (f32::from(self.interface_font_size_px) / 14.0).clamp(0.75, 1.5)
    }

    /// Proportional interface zoom factor for `nsh_platform_gpui::AppView::set_ui_scale`.
    pub fn ui_scale(&self) -> f32 {
        (f32::from(self.window_scale_percent.clamp(75, 200)) / 100.0).clamp(0.75, 2.0)
    }

    /// Relative typography scale for `nsh_platform_gpui::AppView::set_font_scale`
    /// when paired with [`Self::ui_scale`].
    pub fn font_scale(&self) -> f32 {
        self.ui_font_scale()
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImChannelsSnapshot {
    pub has_backend: bool,
    pub loading: bool,
    pub creating: bool,
    pub busy_channel_id: Option<String>,
    pub error: Option<String>,
    pub create_close_seq: u64,
    pub last_created_channel_id: Option<String>,
    pub channels: Vec<ImChannelRow>,
    pub recent_sessions: Vec<ImRecentSessionOption>,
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
    pub permissions_summary: Option<String>,
    pub platform_note: String,
    pub show_wayland_setting: bool,
    pub wayland_detail: Option<String>,
    pub capabilities: Vec<ComputerCapabilityRow>,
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
    pub issues_url: String,
    pub discussions_url: String,
    pub website_url: String,
    pub docs_url: String,
    pub license_url: String,
    pub source_url: String,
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
    /// Bumped whenever the desktop host triggers FocusSettingsSearch (`/` or Cmd/Ctrl+F).
    pub focus_search_seq: u64,
    /// Bumped when the dialog opens fresh to reset scroll & local transient state.
    pub open_seq: u64,
    /// Optional target setting title to scroll to and highlight (e.g. "Software update").
    pub scroll_to_target: Option<(u64, String)>,
    pub now_ms: i64,

    // Persisted settings state slices
    pub appearance: AppearanceUiState,
    pub desktop_behavior: DesktopBehaviorUiState,
    pub network_proxy: NetworkProxyUiState,
    pub workbench: WorkbenchUiState,
    pub sidebar_hierarchy: SidebarHierarchyMode,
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
    pub local_clients: LocalClientsStatusSnapshot,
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
            focus_search_seq: 0,
            open_seq: 0,
            scroll_to_target: None,
            now_ms: 0,
            appearance: AppearanceUiState::default(),
            desktop_behavior: DesktopBehaviorUiState::default(),
            network_proxy: NetworkProxyUiState::default(),
            workbench: WorkbenchUiState::default(),
            sidebar_hierarchy: SidebarHierarchyMode::default(),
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
            local_clients: LocalClientsStatusSnapshot::Loading,
            compute_workers: Arc::new(ComputeWorkersSnapshot::default()),
            connections: Arc::new(ConnectionsSnapshot::default()),
            operator_access: Arc::new(OperatorAccessSnapshot::default()),
            im_channels: Arc::new(ImChannelsSnapshot::default()),
            archived: Arc::new(ArchivedSnapshot::default()),
            helper_ai_catalog: Arc::new(HelperAiCatalogSnapshot::default()),
            helper_ai_test: HelperAiTestSnapshot::Idle,
            browser_meta: Arc::new(BrowserSettingsSnapshot::default()),
            computer_meta: Arc::new(ComputerSettingsSnapshot::default()),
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
    SetNetworkProxyMode(NetworkProxyMode),
    SetNetworkProxyUrl(String),
    SetNetworkProxyBypass(String),
    TestNetworkProxy,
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

    // Workbench
    SetSidebarHierarchy(SidebarHierarchyMode),
    SetShowGitChangeCount(bool),
    SetDefaultNewSessionLocation(NewSessionLocation),
    ClearProjectLocationOverrides,
    SetPreviewWindowMode(PreviewWindowMode),
    SetWorkspaceStateScope(WorkspaceStateScope),
    SetRememberLayout(bool),
    ResetWorkbenchLayout,
    SetEditorAutosaveMode(EditorAutosaveMode),
    SetEditorAutosaveDelayMs(u64),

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
    RecheckComputerDriver,
    OpenComputerPanel,
    SetComputerPanelMode(ComputerPanelMode),
    SetComputerAutoOpenPanel(bool),
    SetComputerApprovalPolicy(ComputerApprovalPolicy),
    SetComputerAllowSelfTarget(bool),
    SetComputerCallTimeoutMs(u64),
    SetComputerWaylandOptIn(Option<bool>),

    // Phone
    SetPhoneLivePreviewEnabled(bool),
    SetPhoneLivePreviewRoute(PhoneLivePreviewRoute),
    SetPhoneLivePreviewMaxWidth(u32),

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
    SetVibexBotBeta(bool),
    SetRepoHubBeta(bool),

    // About
    AboutTriggerUpdateAction,
    SetUpdateChannel(UpdateChannelPreference),
    SetAutoUpdate(bool),
    SetShowUpdatePrompts(bool),
}

// ---------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------

pub struct SettingsBridge {
    latest: Mutex<SettingsSnapshot>,
    subscribers: Mutex<Vec<UnboundedSender<SettingsSnapshot>>>,
    commands: UnboundedSender<SettingsCommand>,
    reduced_motion: AtomicBool,
}

impl SettingsBridge {
    pub fn new(initial: SettingsSnapshot) -> (Arc<Self>, UnboundedReceiver<SettingsCommand>) {
        let (cmd_tx, cmd_rx) = unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            subscribers: Mutex::new(Vec::new()),
            commands: cmd_tx,
            reduced_motion: AtomicBool::new(false),
        });
        (bridge, cmd_rx)
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion.load(Ordering::Relaxed)
    }

    pub fn push_snapshot(&self, snapshot: SettingsSnapshot) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = snapshot.clone();
        }
        if let Ok(mut subs) = self.subscribers.lock() {
            subs.retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
        }
    }

    pub fn latest_snapshot(&self) -> SettingsSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<SettingsSnapshot> {
        let (tx, rx) = unbounded();
        if let Ok(mut subs) = self.subscribers.lock() {
            subs.push(tx);
        }
        rx
    }

    pub fn send(&self, cmd: SettingsCommand) {
        let _ = self.commands.unbounded_send(cmd);
    }

    /// Snapshot-free helper for unit tests verifying reduced motion & state.
    pub fn has_subscribers(&self) -> bool {
        self.subscribers
            .lock()
            .map(|subs| !subs.is_empty())
            .unwrap_or(false)
    }
}

/// Optional map helper for operator scope lookup / formatting.
pub type OperatorScopeMap = BTreeMap<String, Vec<String>>;
