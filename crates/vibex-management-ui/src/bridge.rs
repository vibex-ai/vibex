//! Arc-sharded state snapshots, typed commands, and pure domain helpers for
//! the NSH Config Center (`vibex-management-ui`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vibex_core::{
    AgentAuthMethodKind, AgentAutoUpdateMode, AgentBuiltinTool, AgentInstallStatus,
    AgentManagedInstallProgress, AgentManagedInstallStatus, AgentPerAgentUpdatePolicy,
    AgentProgramPreference, GatewayKeyState, GatewayTokenWindow, GatewayUserAgentMode,
    InstalledPlugin, MarketEnvRequirement, McpMarketEntry, McpMarketSearchNotice,
    McpMarketTransportFilter, McpServer, McpServerDiscoveryResponse, McpServerEnvEntry,
    McpServerHeaderEntry, McpServerScopeKind, McpServerTransportKind, ModelCatalogAvailability,
    PluginAdvisory, PluginAutoUpdatePolicy, PluginCategory, PluginCheckReport,
    PluginDetailResponse, PluginId, PluginLifecycleState, PluginMarketDetail, PluginMarketEntry,
    PluginUpdateCandidate, Prompt, PromptStatus, ProviderKind, ProviderModelWireApi,
    ProviderReasoningEffortLevel, PublishedPluginsResponse, RouteStrategy, Skill,
    SkillDiscoveryResponse, SkillMarketDocument, SkillMarketEntry, SkillMarketSort,
};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{NshBridge, NshLocale, NshThemePalette, NshUiAppearance, format_bytes};

/// Page size used by both MCP and Skill markets (matches desktop contract).
pub const MARKET_PAGE_SIZE: usize = 20;

/// Maximum bundle file rows shown before collapsing into an overflow notice.
pub const SKILL_BUNDLE_VISIBLE_ROWS: usize = 4;

/// Typed bidirectional bridge between GPUI `ManagementCenter` and NSH
/// `ManagementRoot`.
pub type ManagementBridge = NshBridge<ManagementSnapshot, ManagementCommand>;

/// Summary counts and live status shown in the left Nav Rail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NavSummarySlice {
    pub agents_count: usize,
    pub providers_count: usize,
    pub mcp_count: usize,
    pub skills_count: usize,
    pub prompts_count: usize,
    pub plugins_count: usize,
    pub plugins_attention: bool,
    pub gateway_running: bool,
    pub gateway_port: Option<u16>,
    pub remote_label: Option<String>,
}

/// Minimal added-agent descriptor used for agent logo clusters and enablement
/// matrices across MCP and Skills.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentTargetInfo {
    pub id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub added: bool,
}

/// Seed values used to initialize local NSH draft Signals when opening the MCP
/// create/edit form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpEditorDraftInit {
    pub editing_id: Option<String>,
    pub transport: McpServerTransportKind,
    pub scope: McpServerScopeKind,
    pub name: String,
    pub command: String,
    pub args_text: String,
    pub url: String,
    pub env_text: String,
    pub headers_text: String,
    pub description: String,
}

impl Default for McpEditorDraftInit {
    fn default() -> Self {
        Self {
            editing_id: None,
            transport: McpServerTransportKind::Stdio,
            scope: McpServerScopeKind::User,
            name: String::new(),
            command: String::new(),
            args_text: String::new(),
            url: String::new(),
            env_text: String::new(),
            headers_text: String::new(),
            description: String::new(),
        }
    }
}

/// Seed values used to initialize local NSH draft Signals when opening the
/// Skill create/edit form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillEditorDraftInit {
    pub editing_id: Option<String>,
    pub name: String,
    pub description: String,
    pub body: String,
}

/// Seed values used to initialize local NSH draft Signals when selecting a
/// Prompt or creating a new one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptEditorDraftInit {
    pub selected_id: Option<String>,
    pub name: String,
    pub body: String,
}

/// Sharded MCP state pushed from the desktop runtime host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpSlice {
    pub loading: bool,
    pub busy_action: Option<String>,
    pub servers: Vec<McpServer>,
    pub selected_id: Option<String>,
    /// `(server_id, formatted_message, failed)`
    pub validation: Option<(String, String, bool)>,
    pub editor_open: bool,
    pub editor_nonce: u64,
    pub editor_init: McpEditorDraftInit,
    /// Authoritative host-side unsaved flag for `ManagementSection::Mcp`.
    pub dirty: bool,
    /// Bumped when a host-side section switch is blocked by unsaved MCP edits.
    pub pending_discard_nonce: u64,
    /// Target section that triggered the host-side MCP unsaved-changes guard.
    pub pending_discard_section: Option<ManagementSection>,
    pub import_open: bool,
    pub discovery: Option<McpServerDiscoveryResponse>,
    pub market_open: bool,
    pub market_query_nonce: u64,
    pub market_query_seed: String,
    pub market_transport: Option<McpMarketTransportFilter>,
    pub market_entries: Vec<McpMarketEntry>,
    pub market_page: usize,
    pub market_has_more: bool,
    pub market_total: usize,
    pub market_loading: bool,
    pub market_error: Option<String>,
    pub market_effective_queries: Vec<String>,
    pub market_search_notice: Option<McpMarketSearchNotice>,
    pub market_install_target: Option<McpMarketEntry>,
    pub market_install_nonce: u64,
    pub market_install_agents: BTreeSet<String>,
}

impl Default for McpSlice {
    fn default() -> Self {
        Self {
            loading: false,
            busy_action: None,
            servers: Vec::new(),
            selected_id: None,
            validation: None,
            editor_open: false,
            editor_nonce: 0,
            editor_init: McpEditorDraftInit::default(),
            dirty: false,
            pending_discard_nonce: 0,
            pending_discard_section: None,
            import_open: false,
            discovery: None,
            market_open: false,
            market_query_nonce: 0,
            market_query_seed: String::new(),
            market_transport: None,
            market_entries: Vec::new(),
            market_page: 1,
            market_has_more: false,
            market_total: 0,
            market_loading: false,
            market_error: None,
            market_effective_queries: Vec::new(),
            market_search_notice: None,
            market_install_target: None,
            market_install_nonce: 0,
            market_install_agents: BTreeSet::new(),
        }
    }
}

/// Sharded Skills state pushed from the desktop runtime host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillsSlice {
    pub loading: bool,
    pub busy_action: Option<String>,
    pub skills: Vec<Skill>,
    pub selected_id: Option<String>,
    /// `(skill_id, formatted_message, failed)`
    pub validation: Option<(String, String, bool)>,
    pub editor_open: bool,
    pub editor_nonce: u64,
    pub editor_init: SkillEditorDraftInit,
    /// Authoritative host-side unsaved flag for `ManagementSection::Skills`.
    pub dirty: bool,
    /// Bumped when a host-side section switch is blocked by unsaved Skill edits.
    pub pending_discard_nonce: u64,
    /// Target section that triggered the host-side Skill unsaved-changes guard.
    pub pending_discard_section: Option<ManagementSection>,
    pub import_open: bool,
    pub discovery: Option<SkillDiscoveryResponse>,
    pub market_open: bool,
    pub market_query_nonce: u64,
    pub market_query_seed: String,
    pub market_sort: SkillMarketSort,
    pub market_entries: Vec<SkillMarketEntry>,
    pub market_summaries: BTreeMap<String, String>,
    pub market_summary_pending: BTreeSet<String>,
    pub market_page: usize,
    pub market_next_cursor: Option<String>,
    pub market_loading: bool,
    pub market_loading_more: bool,
    pub market_error: Option<String>,
    pub market_install_target: Option<SkillMarketEntry>,
    pub market_install_nonce: u64,
    pub market_install_agents: BTreeSet<String>,
    pub market_document: Option<SkillMarketDocument>,
    pub market_preview_loading: bool,
    pub market_install_armed: bool,
}

impl Default for SkillsSlice {
    fn default() -> Self {
        Self {
            loading: false,
            busy_action: None,
            skills: Vec::new(),
            selected_id: None,
            validation: None,
            editor_open: false,
            editor_nonce: 0,
            editor_init: SkillEditorDraftInit::default(),
            dirty: false,
            pending_discard_nonce: 0,
            pending_discard_section: None,
            import_open: false,
            discovery: None,
            market_open: false,
            market_query_nonce: 0,
            market_query_seed: String::new(),
            market_sort: SkillMarketSort::Recommended,
            market_entries: Vec::new(),
            market_summaries: BTreeMap::new(),
            market_summary_pending: BTreeSet::new(),
            market_page: 1,
            market_next_cursor: None,
            market_loading: false,
            market_loading_more: false,
            market_error: None,
            market_install_target: None,
            market_install_nonce: 0,
            market_install_agents: BTreeSet::new(),
            market_document: None,
            market_preview_loading: false,
            market_install_armed: false,
        }
    }
}

/// Sharded Prompts state pushed from the desktop runtime host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptsSlice {
    pub loading: bool,
    pub busy_action: Option<String>,
    pub prompts: Vec<Prompt>,
    pub selected_id: Option<String>,
    pub editor_nonce: u64,
    pub editor_init: PromptEditorDraftInit,
    /// Authoritative host-side unsaved flag for `ManagementSection::PromptsHooks`.
    pub dirty: bool,
    /// Bumped when a host-side section switch is blocked by unsaved prompt edits.
    pub pending_discard_nonce: u64,
    /// Target section that triggered the host-side unsaved-changes guard.
    pub pending_discard_section: Option<ManagementSection>,
}

// ── Plugins Section Projections ──────────────────────────────────────────────

/// Active sub-view inside the Config Center `Plugins` tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluginsSubView {
    #[default]
    Discover,
    Installed,
    Published,
}

/// Active tab inside the sticky-breadcrumb 5-Tab Plugin Detail Workbench.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluginDetailTab {
    #[default]
    Overview,
    Settings,
    Permissions,
    Versions,
    Diagnostics,
}

/// Marketplace sorting order for Discover results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluginMarketSort {
    #[default]
    Popular,
    RecentlyUpdated,
    Newest,
}

/// Risk tier grouping used on the Permissions detail tab and upgrade review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginPermissionRiskTier {
    Read,
    Modify,
    Operate,
}

/// Conflict reported when the target directory or slug already exists on disk
/// while starting "Create plugin with AI".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginCreateConflictView {
    pub slug: String,
    pub target_dir: String,
    pub suggested_slug: String,
    pub can_continue_existing: bool,
}

/// Active transient theme live try-on state docked as a floating strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginThemePreviewBannerView {
    pub plugin_id: String,
    pub plugin_name: String,
    pub theme_id: String,
    pub theme_name: String,
    pub installed: bool,
}

/// Redacted runtime diagnostic log entry projected from `PluginHost`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginDiagnosticLogItem {
    pub timestamp_ms: i64,
    pub level: String,
    pub source: String,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginRpcTraceItem {
    pub timestamp_ms: i64,
    pub method: String,
    pub status: String,
    pub duration_ms: u64,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginKvPreviewItem {
    pub key: String,
    pub value_preview: String,
}

/// Live per-plugin runtime sandbox metrics & recent redacted diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginRuntimeDiagnosticsView {
    pub active_mounts: usize,
    pub total_mounts: u64,
    pub rpc_allowed_count: u64,
    pub rpc_denied_count: u64,
    pub error_count: u64,
    pub reload_count: u64,
    pub last_error: Option<String>,
    pub warm_worker_active: bool,
    pub warm_worker_hits: u64,
    pub warm_worker_misses: u64,
    pub recent_logs: Vec<PluginDiagnosticLogItem>,
    pub rpc_traces: Vec<PluginRpcTraceItem>,
    pub kv_entries: Vec<PluginKvPreviewItem>,
}

/// Starter template kind selected inside the `Create with AI` plugin modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluginCreateStarterTemplate {
    #[default]
    NativeUi,
    Theme,
    Connector,
    CloudAssistant,
    McpBundle,
}

/// Active OAuth 2.0 Device Flow authorization dialog state (shared by GitHub
/// Publisher sign-in when `plugin_id` is `None` and plugin connector
/// `grantFlow: "device_code"` when `plugin_id` is `Some(...)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginDeviceAuthView {
    pub plugin_id: Option<String>,
    pub provider_name: Option<String>,
    pub device_code_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval_secs: u64,
    pub expires_at_ms: i64,
    pub state: vibex_core::PluginPublisherDeviceAuthState,
    pub message: Option<String>,
    pub polling: bool,
}

/// Active Native Publish Confirmation Card state.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginPublishModalState {
    pub source_dir_nonce: u64,
    pub source_dir_seed: String,
    pub visibility: vibex_core::PluginVisibility,
    pub release_notes: String,
    pub submit_registry_pr: bool,
    pub report: Option<PluginCheckReport>,
    pub files: Vec<String>,
    pub checking: bool,
    pub busy: bool,
    pub published_result: Option<vibex_core::PublishedPluginVersion>,
}

/// Active pre-install permission review modal state populated from
/// `PluginBackend::inspect_plugin_install`.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingPluginInstallReview {
    pub review_nonce: u64,
    pub plugin_id: Option<String>,
    pub version: Option<String>,
    pub source_uri: Option<String>,
    pub apply_theme: bool,
    pub plan: vibex_core::PluginInstallPlan,
}

/// Sharded Plugins & Marketplace state pushed from the desktop runtime host.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginsSlice {
    /// `true` when managing the embedded local runtime; `false` when driving a
    /// paired remote or external runtime (disables host-local folder pickers,
    /// AI scaffolding, local-folder publishing, and loopback OAuth).
    pub is_local_authority: bool,
    /// `true` when Vibex Desktop is currently running in plugin Safe Mode
    /// (`--safe-mode` or automatic crash-loop recovery).
    pub safe_mode: bool,
    /// `true` when Safe Mode was entered automatically by the crash-loop boot
    /// sentinel after consecutive unclean startups.
    pub auto_safe_mode: bool,
    pub sub_view: PluginsSubView,
    pub loading: bool,
    pub busy_action: Option<String>,
    pub busy_plugin_id: Option<String>,
    pub busy_message: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub installed: Vec<InstalledPlugin>,
    pub advisories: Vec<PluginAdvisory>,
    pub idle_plugin_ids: Vec<PluginId>,
    pub update_candidates: Vec<PluginUpdateCandidate>,
    pub favorite_plugin_ids: BTreeSet<String>,
    pub market_entries: Vec<PluginMarketEntry>,
    pub market_total: usize,
    pub market_has_more: bool,
    pub market_next_cursor: Option<String>,
    pub market_catalog_generated_at_ms: Option<i64>,
    pub market_stale: bool,
    pub market_loading: bool,
    pub market_loading_more: bool,
    pub market_error: Option<String>,
    pub market_query_nonce: u64,
    pub market_query_seed: String,
    pub market_category: Option<PluginCategory>,
    pub market_official_only: bool,
    pub market_sort: PluginMarketSort,
    pub selected_detail_id: Option<String>,
    pub installed_detail: Option<PluginDetailResponse>,
    pub market_detail: Option<PluginMarketDetail>,
    pub detail_loading: bool,
    pub pending_install_review: Option<PendingPluginInstallReview>,
    pub pending_update_review: Option<PluginUpdateCandidate>,
    pub import_modal_open: bool,
    pub import_path_nonce: u64,
    pub import_path_seed: String,
    pub import_report: Option<PluginCheckReport>,
    pub published: Option<PublishedPluginsResponse>,
    pub published_loading: bool,
    pub theme_preview: Option<PluginThemePreviewBannerView>,
    pub runtime_diagnostics: Option<PluginRuntimeDiagnosticsView>,
    pub create_ai_modal_open: bool,
    pub create_ai_default_parent_dir: String,
    pub create_ai_draft_nonce: u64,
    pub create_ai_template_seed: PluginCreateStarterTemplate,
    pub create_ai_slug_seed: String,
    pub create_ai_name_seed: String,
    pub create_ai_parent_dir_nonce: u64,
    pub create_ai_parent_dir_seed: String,
    pub create_ai_validation_error: Option<String>,
    pub create_ai_conflict: Option<PluginCreateConflictView>,
    pub device_auth: Option<PluginDeviceAuthView>,
    pub publish_modal: Option<PluginPublishModalState>,
    /// Connected Cloud Assistant accounts used to display live connected-Bot
    /// counts on connector plugin detail pages.
    pub cloud_assistant_accounts: Vec<vibex_core::CloudAssistantAccountView>,
}

impl Default for PluginsSlice {
    fn default() -> Self {
        Self {
            is_local_authority: true,
            safe_mode: false,
            auto_safe_mode: false,
            sub_view: PluginsSubView::default(),
            loading: false,
            busy_action: None,
            busy_plugin_id: None,
            busy_message: None,
            error: None,
            notice: None,
            installed: Vec::new(),
            advisories: Vec::new(),
            idle_plugin_ids: Vec::new(),
            update_candidates: Vec::new(),
            favorite_plugin_ids: BTreeSet::new(),
            market_entries: Vec::new(),
            market_total: 0,
            market_has_more: false,
            market_next_cursor: None,
            market_catalog_generated_at_ms: None,
            market_stale: false,
            market_loading: false,
            market_loading_more: false,
            market_error: None,
            market_query_nonce: 0,
            market_query_seed: String::new(),
            market_category: None,
            market_official_only: false,
            market_sort: PluginMarketSort::default(),
            selected_detail_id: None,
            installed_detail: None,
            market_detail: None,
            detail_loading: false,
            pending_install_review: None,
            pending_update_review: None,
            import_modal_open: false,
            import_path_nonce: 0,
            import_path_seed: String::new(),
            import_report: None,
            published: None,
            published_loading: false,
            theme_preview: None,
            runtime_diagnostics: None,
            create_ai_modal_open: false,
            create_ai_default_parent_dir: String::new(),
            create_ai_draft_nonce: 0,
            create_ai_template_seed: PluginCreateStarterTemplate::NativeUi,
            create_ai_slug_seed: String::new(),
            create_ai_name_seed: String::new(),
            create_ai_parent_dir_nonce: 0,
            create_ai_parent_dir_seed: String::new(),
            create_ai_validation_error: None,
            create_ai_conflict: None,
            device_auth: None,
            publish_modal: None,
            cloud_assistant_accounts: Vec::new(),
        }
    }
}

// ── Agents Section Projections (Phase 2) ─────────────────────────────────────

/// Action available on a built-in tool glyph in an Agent sidebar card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentBuiltinToolAction {
    #[default]
    None,
    Toggle,
    OpenComputerSettings,
}

/// Built-in tool indicator (Browser, Computer, Phone) shown on an enabled Agent
/// sidebar card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentBuiltinToolState {
    pub tool: AgentBuiltinTool,
    pub enabled: bool,
    pub action: AgentBuiltinToolAction,
    pub tooltip: String,
}

/// One visible Agent row projected into the Agents sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSidebarItem {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub added: bool,
    pub enabled: bool,
    pub installed: bool,
    pub managed: bool,
    pub is_custom: bool,
    pub install_status: AgentInstallStatus,
    pub managed_status: AgentManagedInstallStatus,
    pub status_label: String,
    pub supports_model_providers: bool,
    pub provider_profile_count: usize,
    pub show_install_prompt: bool,
    pub pending: bool,
    pub update_pinned: bool,
    pub update_suppressed: bool,
    pub tools: Vec<AgentBuiltinToolState>,
}

/// Installation & version card projection for the selected Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInstallView {
    pub managed: bool,
    pub can_switch_program_preference: bool,
    pub installed: bool,
    pub install_status: AgentInstallStatus,
    pub managed_status: AgentManagedInstallStatus,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub rollback_version: Option<String>,
    pub resolved_origin_summary: String,
    pub user_cli_upgrade_command: Option<String>,
    pub program_preference: AgentProgramPreference,
    pub can_configure_update_policy: bool,
    pub global_auto_update_mode: AgentAutoUpdateMode,
    pub update_policy: AgentPerAgentUpdatePolicy,
    pub last_error_message: Option<String>,
    pub installing_or_upgrading: bool,
    pub checking_update: bool,
    pub rolling_back: bool,
    pub uninstalling: bool,
    pub preference_updating: bool,
    pub probing: bool,
    pub can_install: bool,
    pub can_check_update: bool,
    pub can_upgrade: bool,
    pub can_rollback: bool,
    pub can_uninstall: bool,
}

/// Semantic tone for an Agent authentication status badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentAuthStatusTone {
    Success,
    Warning,
    Danger,
    Info,
    #[default]
    Muted,
}

/// One environment variable credential field inside an Agent authentication
/// method.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAuthEnvVarView {
    pub input_key: String,
    pub name: String,
    pub label: Option<String>,
    pub secret: bool,
    pub optional: bool,
    pub configured: bool,
    pub clearing: bool,
}

/// One visible authentication method reported by an Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAuthMethodView {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: AgentAuthMethodKind,
    pub authenticated: bool,
    pub locked: bool,
    pub drivable: bool,
    pub active_operation_id: Option<String>,
    pub cancelling: bool,
    pub terminal_running: bool,
    pub credential_link: Option<String>,
    pub environment: Vec<AgentAuthEnvVarView>,
}

/// Remote browser OAuth handoff card state inside Agent authentication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAuthBrowserHandoffView {
    pub url: String,
    pub callback_port: Option<u16>,
    pub bridge_port: Option<u16>,
    pub bridge_error: Option<String>,
    pub submit_error: Option<String>,
    pub submitting: bool,
    pub nonce: u64,
}

/// Lifecycle state of an active CLI authentication terminal session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentAuthTerminalStatus {
    Running,
    Succeeded,
    Failed,
    Ready,
}

/// Status projection of the GPUI interactive CLI authentication terminal slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAuthTerminalView {
    pub status: AgentAuthTerminalStatus,
    pub modal_open: bool,
}

/// Native credentials / Account & Authentication card projection for the
/// selected Agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentAuthView {
    pub available: bool,
    pub loading: bool,
    pub pending: bool,
    pub status_label: String,
    pub status_tone: AgentAuthStatusTone,
    pub account_summary: Option<String>,
    pub native_authenticated: bool,
    pub authenticated_method_visible: bool,
    pub supports_logout: bool,
    pub supports_reauthentication: bool,
    pub reauthenticating: bool,
    pub externally_managed_credentials: bool,
    pub logout_loading: bool,
    pub verify_loading: bool,
    pub models_loading: bool,
    pub logout_preview_affected_count: Option<usize>,
    pub model_catalog_count: Option<usize>,
    pub has_context: bool,
    pub has_catalog: bool,
    pub methods: Vec<AgentAuthMethodView>,
    pub browser_handoff: Option<AgentAuthBrowserHandoffView>,
    pub terminal: Option<AgentAuthTerminalView>,
    pub error: Option<String>,
}

/// Default model source summary & stale-default repair state for the selected
/// Agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentDefaultSourceView {
    pub effective_summary: String,
    pub effective_kind_badge: Option<String>,
    pub stale_warning: Option<String>,
    pub can_clear_stale: bool,
}

/// One ordered route group bound to the selected Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentRouteGroupItem {
    pub id: String,
    pub display_name: String,
    pub enabled: bool,
    pub is_default: bool,
    pub model_summary: String,
    pub model_tooltip: Option<String>,
    pub shared_agent_names: Vec<String>,
    pub member_count: usize,
}

/// One ordered provider profile belonging to the selected Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProviderProfileItem {
    pub id: String,
    pub shared_provider_id: Option<String>,
    pub display_name: String,
    pub kind: ProviderKind,
    pub brand_identity: String,
    pub is_default: bool,
    pub endpoint_summary: String,
    pub model_count: usize,
    pub primary_model: Option<String>,
    pub testing: bool,
    /// `(formatted_message, failed)`
    pub test_status: Option<(String, bool)>,
}

/// Complete detail projection for the currently selected Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedAgentDetailView {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub added: bool,
    pub enabled: bool,
    pub status_label: String,
    pub managed: bool,
    pub is_custom: bool,
    pub show_install_prompt: bool,
    pub supports_model_providers: bool,
    pub supports_native_provider_import: bool,
    pub installation_pending: bool,
    pub installation_pending_title: String,
    pub installation_pending_subtitle: String,
    pub install_progress: Option<AgentManagedInstallProgress>,
    pub tools: Vec<AgentBuiltinToolState>,
    pub install: AgentInstallView,
    pub auth: AgentAuthView,
    pub default_source: AgentDefaultSourceView,
    pub route_groups: Vec<AgentRouteGroupItem>,
    pub provider_profiles: Vec<AgentProviderProfileItem>,
    pub selected_profile_id: Option<String>,
    pub selected_route_group_id: Option<String>,
    pub mutating: bool,
}

/// Sharded Agents section state pushed from the desktop runtime host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentsSlice {
    pub loading: bool,
    pub details_ready: bool,
    pub busy: bool,
    pub items: Vec<AgentSidebarItem>,
    pub selected_agent_id: Option<String>,
    pub selected_detail: Option<SelectedAgentDetailView>,
    pub detail_open: bool,
    pub custom_agent_editor_open: bool,
    pub custom_agent_editor_nonce: u64,
    pub error: Option<String>,
    pub notice: Option<String>,
}

/// Form payload sent when creating a custom ACP Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomAgentSubmit {
    pub id: String,
    pub label: String,
    pub description: String,
    pub command: String,
    pub args: String,
    pub env_text: String,
}

// ── Providers, Route Groups & Gateway Projections (Phase 3) ────────────────────

/// Maximum number of Agent logos displayed on a sidebar Provider / Route Group card
/// before overflowing into a `+N` badge.
pub const MAX_SIDEBAR_AGENT_LOGOS: usize = 5;

/// Maximum number of members allowed in one Route Group pipeline.
pub const MAX_ROUTE_GROUP_MEMBERS: usize = vibex_core::MAX_ROUTE_MEMBERS;

/// Active detail selection in the Providers & Gateway workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProviderWorkspaceSelection {
    #[default]
    Gateway,
    Provider(String),
    RouteGroup(String),
    CreateProvider,
    CreateRouteGroup,
}

/// Sub-tab inside the Shared Provider detail view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderDetailTab {
    #[default]
    Overview,
    Keys,
    Models,
    Settings,
}

/// Sub-tab inside the Route Group detail view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RouteGroupDetailTab {
    #[default]
    Overview,
    Members,
    Settings,
}

/// Sub-tab inside the Model Gateway detail view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GatewayDetailTab {
    #[default]
    Overview,
    Routing,
    Keys,
    Settings,
}

/// Shared traffic aggregation window across Provider, Route Group, and Gateway.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrafficRangeKind {
    OneHour,
    #[default]
    TwentyFourHours,
    SevenDays,
}

impl TrafficRangeKind {
    pub const ALL: [Self; 3] = [Self::OneHour, Self::TwentyFourHours, Self::SevenDays];

    pub const fn window_ms(self) -> i64 {
        match self {
            Self::OneHour => 60 * 60 * 1_000,
            Self::TwentyFourHours => 24 * 60 * 60 * 1_000,
            Self::SevenDays => 7 * 24 * 60 * 60 * 1_000,
        }
    }
}

/// Sidebar status filter for Shared Providers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderFilterKind {
    #[default]
    All,
    Enabled,
    Disabled,
    NeedsKey,
    Warning,
    Shared,
    OneAgent,
}

impl ProviderFilterKind {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Enabled,
        Self::Disabled,
        Self::NeedsKey,
        Self::Warning,
        Self::Shared,
        Self::OneAgent,
    ];
}

/// Sidebar sort mode for Shared Providers (favorites always sort first).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderSortKind {
    #[default]
    Name,
    RecentlyUpdated,
    MostAgents,
    Health,
}

impl ProviderSortKind {
    pub const ALL: [Self; 4] = [
        Self::Name,
        Self::RecentlyUpdated,
        Self::MostAgents,
        Self::Health,
    ];
}

/// Preset category in Step 1 of Add Provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PresetCategoryKind {
    Vendor,
    Relay,
    Local,
    UserDefined,
}

/// Outcome filter in Gateway Routing Request Records table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RouteRequestOutcomeFilter {
    #[default]
    All,
    Succeeded,
    Failover,
    Failed,
}

impl RouteRequestOutcomeFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Succeeded, Self::Failover, Self::Failed];
}

/// One-click route group template kind in the Members palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteTemplateKind {
    Stable,
    Lightweight,
    LowLatency,
    SameModel,
}

/// Semantic health tone for a Provider or Gateway state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderHealthTone {
    Pass,
    Warn,
    Fail,
    Skipped,
    #[default]
    Unknown,
}

impl ProviderHealthTone {
    /// Severity rank for Health sorting (`Fail > Warn > Pass > Skipped > Unknown`).
    pub const fn sort_rank(self) -> u8 {
        match self {
            Self::Fail => 4,
            Self::Warn => 3,
            Self::Pass => 2,
            Self::Skipped => 1,
            Self::Unknown => 0,
        }
    }
}

/// Aggregate traffic counters rendered identically on Provider, Route Group, and
/// Gateway Overview tabs (strictly zero price/cost/quota fields).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrafficMetricsView {
    pub total: usize,
    pub succeeded: usize,
    pub tokens: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub failovers: usize,
    pub p50_ms: Option<i64>,
    pub p95_ms: Option<i64>,
    pub top_error: Option<(u16, usize)>,
}

/// One ranked entry in the Gateway Overview Top 5 Providers / Top 5 Models bar lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedTrafficRowView {
    pub label: String,
    pub requests: usize,
    pub tokens: u64,
}

/// Sidebar row for one Shared Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSidebarItem {
    pub id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub enabled: bool,
    pub favorite: bool,
    pub needs_key: bool,
    pub has_enabled_model: bool,
    pub route_groups_only: bool,
    pub updated_at_ms: i64,
    pub health_tone: ProviderHealthTone,
    pub health_label: String,
    pub endpoint_url: String,
    pub wire_api: Option<ProviderModelWireApi>,
    pub primary_model: Option<String>,
    pub model_ids: Vec<String>,
    pub key_names: Vec<String>,
    pub bound_agent_ids: Vec<String>,
}

/// Compact upstream member preview carried on a Route Group overview card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupSidebarMember {
    pub provider_name: String,
    pub model_id: String,
    pub enabled: bool,
}

/// Sidebar row for one Route Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupSidebarItem {
    pub id: String,
    pub display_name: String,
    pub enabled: bool,
    pub hidden: bool,
    pub strategy: RouteStrategy,
    pub agent_model_id: Option<String>,
    pub enabled_member_count: usize,
    pub total_member_count: usize,
    pub rule_count: usize,
    pub members: Vec<RouteGroupSidebarMember>,
    pub bound_agent_ids: Vec<String>,
}

/// One recommended Route Group shown in the sidebar bottom sheet drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecommendedRouteGroupView {
    pub key: String,
    pub display_name: String,
    pub reason: String,
    pub strategy: RouteStrategy,
    pub member_summaries: Vec<String>,
}

/// `models.dev` catalog freshness footer projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCatalogFooterView {
    pub availability: Option<ModelCatalogAvailability>,
    pub summary_label: String,
    pub refreshing: bool,
}

/// One regional variant on a Provider preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderPresetRegionView {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub endpoints: Vec<(ProviderModelWireApi, String)>,
    pub models_url: Option<String>,
    pub signup_url: Option<String>,
}

/// One selectable Provider preset in Step 1 of Add Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderPresetView {
    pub id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub wire_api: ProviderModelWireApi,
    pub category: PresetCategoryKind,
    pub is_user_defined: bool,
    pub no_key: bool,
    pub website: Option<String>,
    pub signup_url: Option<String>,
    pub plan_note: Option<String>,
    pub base_url: String,
    pub endpoints: Vec<(ProviderModelWireApi, String)>,
    pub models_url: Option<String>,
    pub catalog_id: Option<String>,
    pub icon: Option<String>,
    pub models: Vec<String>,
    pub default_model: Option<String>,
    pub regions: Vec<ProviderPresetRegionView>,
}

/// Initial seed values for the unified Provider Form (Create Step 2 or Provider Settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderFormSeed {
    pub preset_id: Option<String>,
    pub preset_display_name: Option<String>,
    pub region_id: Option<String>,
    pub display_name: String,
    pub category: String,
    pub note: String,
    pub website: String,
    pub wire_api: ProviderModelWireApi,
    pub no_key: bool,
    pub signup_url: Option<String>,
    pub base_url: String,
    pub protocol_urls: Vec<(ProviderModelWireApi, String)>,
    pub models_url: String,
    pub login_url: String,
    pub proxy_url: String,
    pub direct_connect: bool,
    pub proxy_service: String,
    pub headers_json: String,
    pub catalog_id: String,
    pub icon: String,
    pub route_groups_only: bool,
    pub create_models: Vec<String>,
    pub create_default_model: String,
}

impl Default for ProviderFormSeed {
    fn default() -> Self {
        Self {
            preset_id: None,
            preset_display_name: None,
            region_id: None,
            display_name: String::new(),
            category: String::new(),
            note: String::new(),
            website: String::new(),
            wire_api: ProviderModelWireApi::OpenaiChatCompletions,
            no_key: false,
            signup_url: None,
            base_url: String::new(),
            protocol_urls: Vec::new(),
            models_url: String::new(),
            login_url: String::new(),
            proxy_url: String::new(),
            direct_connect: false,
            proxy_service: String::new(),
            headers_json: String::new(),
            catalog_id: String::new(),
            icon: String::new(),
            route_groups_only: false,
            create_models: Vec::new(),
            create_default_model: String::new(),
        }
    }
}

/// Interactive Agent binding capsule state for a Shared Provider or Route Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderAgentBindingView {
    pub agent_id: String,
    pub label: String,
    pub brand_identity: String,
    pub bound: bool,
    pub is_default: bool,
    /// True if unbinding this source would leave the Agent with zero model sources.
    pub is_sole_source: bool,
}

/// Reference from a Shared Provider Overview to one Route Group using it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRouteGroupRefView {
    pub id: String,
    pub display_name: String,
    pub priority: usize,
    pub strategy: RouteStrategy,
    pub enabled: bool,
}

/// One API Key credential row on a Shared Provider's Keys tab or Gateway Keys tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCredentialView {
    pub id: String,
    pub profile_id: String,
    pub display_name: Option<String>,
    pub masked_hint: String,
    pub can_reveal: bool,
    pub revealed_secret: Option<String>,
    pub revealing: bool,
    pub enabled: bool,
    pub preferred: bool,
    pub tokens_used: u64,
    pub status_tag: Option<String>,
    pub status_tone: ProviderHealthTone,
    pub key_state: Option<GatewayKeyState>,
    pub cooldown_until_label: Option<String>,
    pub last_error: Option<String>,
    pub testing: bool,
    pub test_result: Option<(String, bool)>,
    pub max_concurrency: Option<u32>,
    pub max_rpm: Option<u32>,
    pub scope_proxy_json: String,
    pub proxy_url_configured: bool,
    pub proxy_testing: bool,
    pub proxy_test_result: Option<(String, bool)>,
}

/// One capability suggestion reported by Gateway or `models.dev` for a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCapabilitySuggestionView {
    pub field_key: String,
    pub label: String,
    pub summary: String,
    pub detail: Option<String>,
}

/// One configured model on a Shared Provider's Models tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelView {
    pub id: String,
    pub display_name: Option<String>,
    pub enabled: bool,
    pub is_default: bool,
    pub wire_api: Option<ProviderModelWireApi>,
    pub effective_wire_api: ProviderModelWireApi,
    /// Tri-state reasoning support: `None` = Inherit/Unknown, `Some(true)` = Supported, `Some(false)` = Unsupported.
    pub reasoning: Option<bool>,
    pub reasoning_efforts: Vec<ProviderReasoningEffortLevel>,
    pub reasoning_efforts_text: String,
    pub catalog_suggested_efforts: Vec<ProviderReasoningEffortLevel>,
    /// Tri-state capabilities: `None` = Inherit/Unknown, `Some(true)` = Supported, `Some(false)` = Unsupported.
    pub supports_image: Option<bool>,
    pub supports_pdf: Option<bool>,
    pub supports_temperature: Option<bool>,
    pub context_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub suggestions: Vec<ModelCapabilitySuggestionView>,
}

/// One probed endpoint latency row on Provider Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderEndpointProbeView {
    pub url: String,
    pub is_current: bool,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub status_code: Option<u16>,
    pub detail: Option<String>,
}

/// One extra-body key/value pair on Provider Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderExtraBodyRow {
    pub key: String,
    pub value_json: String,
}

/// Complete detail projection for the selected Shared Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderDetailView {
    pub id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub enabled: bool,
    pub favorite: bool,
    pub route_groups_only: bool,
    pub catalog_id: Option<String>,
    pub category: Option<String>,
    pub endpoint_url: String,
    pub model_count: usize,
    pub enabled_model_count: usize,
    pub key_count: usize,
    pub ready_key_count: usize,
    pub health_tone: ProviderHealthTone,
    pub health_label: String,
    pub testing: bool,
    pub test_result: Option<(String, bool)>,
    pub fetching_models: bool,
    pub traffic: TrafficMetricsView,
    pub agent_bindings: Vec<ProviderAgentBindingView>,
    pub route_groups: Vec<ProviderRouteGroupRefView>,
    pub credentials: Vec<ProviderCredentialView>,
    pub models: Vec<ProviderModelView>,
    pub form_seed: ProviderFormSeed,
    pub form_nonce: u64,
    // Behaviour immediate controls (Settings tab)
    pub auth_header_mode: String,
    pub user_agent_mode: String,
    pub preselect_fetched_models: bool,
    pub allow_insecure_tls: bool,
    pub allow_insecure_tls_locked: bool,
    pub extra_body: Vec<ProviderExtraBodyRow>,
    pub probing_endpoints: bool,
    pub endpoint_probes: Vec<ProviderEndpointProbeView>,
    pub overrides_json: String,
}

/// One member in a Route Group pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupMemberView {
    pub provider_id: String,
    pub provider_name: String,
    pub provider_brand: String,
    pub model_id: String,
    pub weight: u32,
    pub reasoning_effort: Option<ProviderReasoningEffortLevel>,
    pub enabled: bool,
    pub available: bool,
}

/// One Provider option in the Route Group Members "Add models" palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutePaletteProviderView {
    pub provider_id: String,
    pub provider_name: String,
    pub provider_brand: String,
    pub enabled: bool,
    pub models: Vec<String>,
}

/// One multi-provider suggested model in the Route Group Members palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutePaletteSuggestionView {
    pub model_id: String,
    pub provider_ids: Vec<String>,
    pub provider_names: Vec<String>,
}

/// Seed for editing or authoring a Route Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupFormSeed {
    pub editing_id: Option<String>,
    pub display_name: String,
    pub strategy: RouteStrategy,
    pub pin_session: bool,
    pub auto_failover: bool,
    pub first_token_timeout_ms: String,
    pub patience_ms: String,
    pub context_tokens: String,
    pub token_limit_amount: String,
    pub token_limit_window: GatewayTokenWindow,
    pub hidden: bool,
    pub use_as_sink: bool,
    pub members: Vec<RouteGroupMemberView>,
}

impl Default for RouteGroupFormSeed {
    fn default() -> Self {
        Self {
            editing_id: None,
            display_name: String::new(),
            strategy: RouteStrategy::Ordered,
            pin_session: true,
            auto_failover: true,
            first_token_timeout_ms: String::new(),
            patience_ms: String::new(),
            context_tokens: String::new(),
            token_limit_amount: String::new(),
            token_limit_window: GatewayTokenWindow::Day,
            hidden: false,
            use_as_sink: false,
            members: Vec::new(),
        }
    }
}

/// Complete detail projection for the selected Route Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupDetailView {
    pub id: String,
    pub display_name: String,
    pub enabled: bool,
    pub hidden: bool,
    pub strategy: RouteStrategy,
    pub enabled_member_count: usize,
    pub total_member_count: usize,
    pub model_names: Vec<String>,
    pub traffic: TrafficMetricsView,
    pub members: Vec<RouteGroupMemberView>,
    pub agent_bindings: Vec<ProviderAgentBindingView>,
    pub form_seed: RouteGroupFormSeed,
    pub form_nonce: u64,
}

/// One served model group on the Gateway Overview tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayServedGroupView {
    pub route_id: Option<String>,
    pub group_name: String,
    pub models: Vec<String>,
}

/// Static 3-Column Topology projection for Gateway Overview (Agents -> Gateway -> Targets).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GatewayTopologyView {
    pub agents: Vec<(String, String, String)>,
    pub targets: Vec<(String, String, bool)>,
}

/// Grouped keys for one upstream Provider on the Gateway Keys tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayUpstreamKeysView {
    pub provider_id: String,
    pub provider_name: String,
    pub provider_brand: String,
    pub enabled: bool,
    pub keys: Vec<ProviderCredentialView>,
}

/// Gateway Settings form seed & live state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewaySettingsView {
    pub token_limit_amount: String,
    pub token_limit_window: GatewayTokenWindow,
    pub has_token_limit: bool,
    pub translate_openai_chat: bool,
    pub translate_openai_responses: bool,
    pub translate_anthropic_messages: bool,
    pub translate_google_gemini: bool,
    pub user_agent_mode: GatewayUserAgentMode,
    pub error_rate_alert_pct: String,
    pub latency_alert_ms: String,
    pub connect_timeout_ms: String,
    pub request_timeout_ms: String,
    pub stream_idle_timeout_ms: String,
    pub rate_limit_cooldown_ms: String,
    pub upstream_error_cooldown_ms: String,
    pub proxy_error_cooldown_ms: String,
    pub nonce: u64,
}

impl Default for GatewaySettingsView {
    fn default() -> Self {
        Self {
            token_limit_amount: String::new(),
            token_limit_window: GatewayTokenWindow::Day,
            has_token_limit: false,
            translate_openai_chat: true,
            translate_openai_responses: true,
            translate_anthropic_messages: true,
            translate_google_gemini: true,
            user_agent_mode: GatewayUserAgentMode::PassThrough,
            error_rate_alert_pct: String::new(),
            latency_alert_ms: String::new(),
            connect_timeout_ms: String::new(),
            request_timeout_ms: String::new(),
            stream_idle_timeout_ms: String::new(),
            rate_limit_cooldown_ms: String::new(),
            upstream_error_cooldown_ms: String::new(),
            proxy_error_cooldown_ms: String::new(),
            nonce: 0,
        }
    }
}

/// Complete Gateway Overview + Keys + Settings projection (low-frequency).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GatewayDetailView {
    pub display_name: String,
    pub enabled: bool,
    pub state_label: String,
    pub state_tone: ProviderHealthTone,
    pub base_url: Option<String>,
    pub uptime_label: Option<String>,
    pub ready_keys: usize,
    pub total_keys: usize,
    pub route_group_count: usize,
    pub served_model_count: usize,
    pub traffic: TrafficMetricsView,
    pub top_providers: Vec<RankedTrafficRowView>,
    pub top_models: Vec<RankedTrafficRowView>,
    pub topology: GatewayTopologyView,
    pub served_groups: Vec<GatewayServedGroupView>,
    pub upstream_keys: Vec<GatewayUpstreamKeysView>,
    pub settings: GatewaySettingsView,
}

/// One candidate model inside the Root-layer Fetch-and-Choose Modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelImportCandidate {
    pub id: String,
    pub display_name: Option<String>,
    pub wire_api: Option<ProviderModelWireApi>,
    pub already_configured: bool,
    pub reasoning: bool,
    pub vision: bool,
    pub context_tokens: Option<u64>,
}

/// Root-layer Fetch-and-Choose Models Modal state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelImportModalView {
    pub nonce: u64,
    pub profile_id: String,
    pub provider_name: String,
    pub candidates: Vec<ProviderModelImportCandidate>,
    pub preselected_ids: BTreeSet<String>,
}

/// Sharded low-frequency Providers & Gateway state pushed from desktop runtime.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProvidersSlice {
    pub loading: bool,
    pub busy: bool,
    pub selection: ProviderWorkspaceSelection,
    pub provider_tab: ProviderDetailTab,
    pub route_group_tab: RouteGroupDetailTab,
    pub gateway_tab: GatewayDetailTab,
    pub traffic_range: TrafficRangeKind,
    pub gateway_display_name: String,
    pub gateway_base_url: Option<String>,
    pub gateway_state_label: String,
    pub gateway_state_tone: ProviderHealthTone,
    pub gateway_enabled: bool,
    pub providers: Vec<ProviderSidebarItem>,
    pub route_groups: Vec<RouteGroupSidebarItem>,
    pub recommended_route_groups: Vec<RecommendedRouteGroupView>,
    pub catalog_footer: ModelCatalogFooterView,
    pub presets: Vec<ProviderPresetView>,
    pub dismissed_user_presets_count: usize,
    pub create_seed: ProviderFormSeed,
    pub create_nonce: u64,
    pub create_fetching_models: bool,
    pub create_fetched_models: Vec<String>,
    pub create_route_group_seed: RouteGroupFormSeed,
    pub create_route_group_nonce: u64,
    pub palette_providers: Vec<RoutePaletteProviderView>,
    pub palette_suggestions: Vec<RoutePaletteSuggestionView>,
    pub selected_provider: Option<ProviderDetailView>,
    pub selected_route_group: Option<RouteGroupDetailView>,
    pub gateway_detail: GatewayDetailView,
    pub model_import_modal: Option<ProviderModelImportModalView>,
    pub error: Option<String>,
    pub notice: Option<String>,
}

/// One attempt inside a Gateway request trace (used by `route_stage_canvas` and Trace panel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayRouteAttemptView {
    pub provider_id: String,
    pub provider_name: String,
    pub model_id: String,
    pub succeeded: bool,
    pub status: Option<u16>,
    pub latency_ms: Option<i64>,
    pub error_reason: Option<String>,
    pub failure_tag: Option<String>,
}

/// One row in Gateway Routing Request Records table & live route stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayLiveRequestView {
    pub id: String,
    pub started_at_ms: i64,
    pub time_label: String,
    pub agent_id: String,
    pub agent_label: String,
    pub requested_model_label: String,
    pub route_group_label: Option<String>,
    pub answered_provider_id: Option<String>,
    pub answered_provider_name: String,
    pub answered_model_id: String,
    pub succeeded: bool,
    pub failover_count: usize,
    pub status: Option<u16>,
    pub latency_ms: Option<i64>,
    pub ttft_ms: Option<i64>,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub tokens_per_sec: Option<u32>,
    pub error_message: Option<String>,
    pub attempts: Vec<GatewayRouteAttemptView>,
}

/// One currently in-flight Gateway request animated in `route_stage_canvas`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayInflightView {
    pub request_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub requested_model_label: String,
    pub provider_id: String,
    pub provider_name: String,
    pub started_at_ms: i64,
    pub attempt_index: usize,
    pub failed_provider_ids: Vec<String>,
}

/// One local day bucket selector item (`Live` + last 7 local days).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayRequestDayOption {
    pub key: String,
    pub label: String,
}

/// High-frequency Gateway live stream slice, sharded independently from
/// `ProvidersSlice` so `apply_gateway_event` updates never re-clone or re-render
/// provider forms, keys, or models.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GatewayLiveSlice {
    pub event_seq: u64,
    pub inflight_count: usize,
    pub inflight: Vec<GatewayInflightView>,
    pub requests: Vec<GatewayLiveRequestView>,
    pub total_requests: usize,
    pub rerouted_requests: usize,
    pub failed_requests: usize,
    pub has_more_older: bool,
    pub loading_requests: bool,
    pub active_day_key: String,
    pub day_options: Vec<GatewayRequestDayOption>,
    pub pinned_request_id: Option<String>,
    pub replay_nonce: u64,
}

/// One candidate row inside the NSH Native Provider Import modal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeImportCandidateView {
    pub item_id: String,
    pub display_name: String,
    pub subtitle: String,
    pub brand_slug: String,
    pub status_note: Option<String>,
    pub status_tone: ProviderHealthTone,
}

/// One source tab (e.g., Codex, Claude, CC-Switch) inside the Native Provider Import modal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeImportSourceGroupView {
    pub source_id: String,
    pub label: String,
    pub brand_slug: String,
    pub items: Vec<NativeImportCandidateView>,
}

/// Projection for the root-layer NSH Native Provider Import modal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderNativeImportModalView {
    pub generation: u64,
    pub scoped_to_agent: bool,
    pub scanning: bool,
    pub empty_message: Option<String>,
    pub sources: Vec<NativeImportSourceGroupView>,
}

/// Active tab inside the NSH Agent Add-Configuration picker modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentProviderModalTab {
    #[default]
    Providers,
    RouteGroups,
}

/// Opening step of the NSH Agent Add/Edit Model Provider modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentProviderModalMode {
    #[default]
    Picker,
    Form,
    CreateRouteGroup,
}

/// One existing shared Provider row shown in the Agent Add-Configuration picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPickerProviderItem {
    pub id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub subtitle: String,
    pub in_use: bool,
}

/// One existing Route Group row shown in the Agent Add-Configuration picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPickerRouteGroupItem {
    pub id: String,
    pub display_name: String,
    pub subtitle: String,
    pub in_use: bool,
}

/// One model row edited inside the NSH Agent Model Provider modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProfileModelItem {
    pub id: String,
    pub display_name: Option<String>,
    pub configured: bool,
    pub enabled: bool,
    pub wire_api: Option<ProviderModelWireApi>,
    pub reasoning: Option<bool>,
    pub reasoning_efforts: Vec<ProviderReasoningEffortLevel>,
    pub reasoning_efforts_text: String,
    pub supports_image: Option<bool>,
    pub supports_pdf: Option<bool>,
    pub supports_temperature: Option<bool>,
    pub context_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// Root-layer NSH modal state for Agent "Add Configuration" (`Picker`) and
/// "Add / Edit Model Provider" (`Form`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentProviderModalView {
    pub nonce: u64,
    pub agent_id: String,
    pub agent_label: String,
    pub initial_mode: AgentProviderModalMode,
    pub initial_tab: AgentProviderModalTab,
    pub editing_profile_id: Option<String>,
    pub shared_profile_id: Option<String>,
    pub agent_owns_catalog: bool,
    pub shows_api_key: bool,
    pub non_api_key_credential_title: Option<String>,
    pub non_api_key_credential_detail: Option<String>,
    pub shows_model: bool,
    pub fixed_endpoint: Option<String>,
    pub supported_wire_apis: Vec<ProviderModelWireApi>,
    pub existing_providers: Vec<AgentPickerProviderItem>,
    pub route_groups: Vec<AgentPickerRouteGroupItem>,
    pub presets: Vec<ProviderPresetView>,
    pub palette_providers: Vec<RoutePaletteProviderView>,
    pub palette_suggestions: Vec<RoutePaletteSuggestionView>,
    pub display_name: String,
    pub note: String,
    pub website_url: String,
    pub base_url: String,
    pub secret_configured: bool,
    pub secret_loaded: Option<String>,
    pub protocol_base_urls: Vec<(ProviderModelWireApi, String)>,
    pub headers: Vec<(String, String)>,
    pub configured_models: Vec<AgentProfileModelItem>,
    pub fetched_nonce: u64,
    pub fetched_models: Vec<AgentProfileModelItem>,
    pub fetching_models: bool,
    pub saving: bool,
    pub testing: bool,
    pub detecting_apis: bool,
    pub detected_wire_api: Option<ProviderModelWireApi>,
    pub error: Option<String>,
}

/// Complete form payload submitted from the NSH Agent Model Provider modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProfileModalSubmit {
    pub agent_id: String,
    pub editing_profile_id: Option<String>,
    pub preset_id: Option<String>,
    pub no_key: bool,
    pub display_name: String,
    pub note: String,
    pub website_url: String,
    pub base_url: String,
    pub api_key: String,
    pub secret_edited: bool,
    pub secret_clear: bool,
    pub protocol_base_urls: Vec<(ProviderModelWireApi, String)>,
    pub headers: Vec<(String, String)>,
    pub detected_wire_api: Option<ProviderModelWireApi>,
    pub configured_models: Vec<AgentProfileModelItem>,
}

/// Complete Arc-sharded snapshot sent from GPUI `ManagementCenter` into NSH
/// `ManagementRoot`.
#[derive(Clone, Debug, PartialEq)]
pub struct ManagementSnapshot {
    pub revision: u64,
    /// Monotonic sequence incremented each time the user opens Config Center
    /// from the sidebar so the page replays its staggered entrance reveal.
    pub enter_seq: u64,
    /// Whether Config Center is currently presented on screen. While `false`,
    /// the retained surface parks its reveal channels at their hidden start
    /// keyframes so returning from the sidebar never flashes stale content.
    pub page_visible: bool,
    pub theme: NshThemePalette,
    pub appearance: NshUiAppearance,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub active_section: ManagementSection,
    pub refreshing: bool,
    pub nav: Arc<NavSummarySlice>,
    pub agents: Arc<Vec<AgentTargetInfo>>,
    pub agents_section: Arc<AgentsSlice>,
    pub providers_section: Arc<ProvidersSlice>,
    pub gateway_live: Arc<GatewayLiveSlice>,
    pub native_import_modal: Option<Arc<ProviderNativeImportModalView>>,
    pub agent_provider_modal: Option<Arc<AgentProviderModalView>>,
    /// Runtime-fetched market & installed resource icons encoded as
    /// `data:<mime>;base64,...` URIs keyed by MCP market `entry.id` or asset URL.
    pub market_icons: Arc<BTreeMap<String, String>>,
    pub mcp: Arc<McpSlice>,
    pub skills: Arc<SkillsSlice>,
    pub prompts: Arc<PromptsSlice>,
    pub plugins: Arc<PluginsSlice>,
}

impl Default for ManagementSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            enter_seq: 0,
            page_visible: true,
            theme: NshThemePalette::default_for_mode(false),
            appearance: NshUiAppearance::default(),
            locale: NshLocale::En,
            dark_mode: false,
            active_section: ManagementSection::Agents,
            refreshing: false,
            nav: Arc::new(NavSummarySlice::default()),
            agents: Arc::new(Vec::new()),
            agents_section: Arc::new(AgentsSlice::default()),
            providers_section: Arc::new(ProvidersSlice::default()),
            gateway_live: Arc::new(GatewayLiveSlice::default()),
            native_import_modal: None,
            agent_provider_modal: None,
            market_icons: Arc::new(BTreeMap::new()),
            mcp: Arc::new(McpSlice::default()),
            skills: Arc::new(SkillsSlice::default()),
            prompts: Arc::new(PromptsSlice::default()),
            plugins: Arc::new(PluginsSlice::default()),
        }
    }
}

/// Form payload sent when saving a new or edited MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpEditorSubmit {
    pub editing_id: Option<String>,
    pub transport: McpServerTransportKind,
    pub scope: McpServerScopeKind,
    pub name: String,
    pub command: String,
    pub args_text: String,
    pub url: String,
    pub env_text: String,
    pub headers_text: String,
    pub description: String,
}

/// Form payload sent when saving a new or edited Skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillEditorSubmit {
    pub editing_id: Option<String>,
    pub name: String,
    pub description: String,
    pub body: String,
}

/// Form payload sent when creating or updating a Shared Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderFormSubmit {
    pub profile_id: Option<String>,
    pub preset_id: Option<String>,
    pub region_id: Option<String>,
    pub display_name: String,
    pub category: String,
    pub note: String,
    pub website: String,
    pub wire_api: ProviderModelWireApi,
    pub api_key: String,
    pub base_url: String,
    pub protocol_urls: Vec<(ProviderModelWireApi, String)>,
    pub models_url: String,
    pub login_url: String,
    pub proxy_url: String,
    pub direct_connect: bool,
    pub proxy_service: String,
    pub headers_json: String,
    pub catalog_id: String,
    pub icon: String,
    pub route_groups_only: bool,
    pub create_models: Vec<String>,
    pub create_default_model: String,
}

/// Form payload sent when saving inline edits to one Shared Provider model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelEditSubmit {
    pub profile_id: String,
    pub model_id: String,
    pub display_name: String,
    pub wire_api: Option<ProviderModelWireApi>,
    pub reasoning: Option<bool>,
    pub reasoning_efforts: Vec<ProviderReasoningEffortLevel>,
    pub reasoning_efforts_text: String,
    pub supports_image: Option<bool>,
    pub supports_pdf: Option<bool>,
    pub supports_temperature: Option<bool>,
    pub context_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// Immediate Settings -> Behaviour patch on a Shared Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderBehaviourPatch {
    AuthHeaderMode(String),
    UserAgentMode(String),
    RouteGroupsOnly(bool),
    PreselectFetchedModels(bool),
    AllowInsecureTls(bool),
}

/// One member submitted inside a Route Group pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupMemberSubmit {
    pub provider_id: String,
    pub model_id: String,
    pub weight: u32,
    pub reasoning_effort: Option<ProviderReasoningEffortLevel>,
    pub enabled: bool,
}

/// Form payload sent when creating or updating a Route Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupFormSubmit {
    pub editing_id: Option<String>,
    pub display_name: String,
    pub strategy: RouteStrategy,
    pub pin_session: bool,
    pub auto_failover: bool,
    pub first_token_timeout_ms: String,
    pub patience_ms: String,
    pub context_tokens: String,
    pub token_limit_amount: String,
    pub token_limit_window: GatewayTokenWindow,
    pub hidden: bool,
    pub use_as_sink: bool,
    pub members: Vec<RouteGroupMemberSubmit>,
}

/// Form payload sent when saving Gateway Alerts & Timeouts settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewaySettingsSubmit {
    pub error_rate_alert_pct: String,
    pub latency_alert_ms: String,
    pub connect_timeout_ms: String,
    pub request_timeout_ms: String,
    pub stream_idle_timeout_ms: String,
    pub rate_limit_cooldown_ms: String,
    pub upstream_error_cooldown_ms: String,
    pub proxy_error_cooldown_ms: String,
}

/// Commands emitted from NSH `ManagementRoot` back to the GPUI host controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagementCommand {
    // ── Global / Navigation ──────────────────────────────────────────────
    SelectSection {
        section: ManagementSection,
        discard_dirty: bool,
    },
    RefreshAll,
    OpenExternalUrl {
        url: String,
    },
    CopyToClipboard {
        text: String,
        notice: String,
    },

    // ── Agents ───────────────────────────────────────────────────────────
    SelectAgent {
        agent_id: String,
    },
    CloseAgentDetail,
    ToggleAgentEnabled {
        agent_id: String,
        enabled: bool,
    },
    SetAgentAdded {
        agent_id: String,
        added: bool,
    },
    ProbeAgent {
        agent_id: String,
    },
    ToggleAgentBuiltinTool {
        agent_id: String,
        tool: AgentBuiltinTool,
        enabled: bool,
    },
    OpenComputerSettings,
    OpenCustomAgentEditor,
    CloseCustomAgentEditor,
    CreateCustomAgent(CustomAgentSubmit),
    InstallManagedAgent {
        agent_id: String,
        upgrading: bool,
    },
    CheckManagedAgentUpdate {
        agent_id: String,
    },
    RollbackManagedAgent {
        agent_id: String,
    },
    UninstallManagedAgent {
        agent_id: String,
    },
    SetAgentProgramPreference {
        agent_id: String,
        preference: AgentProgramPreference,
    },
    SetAgentUpdateModeOverride {
        agent_id: String,
        mode_override: Option<AgentAutoUpdateMode>,
    },
    SetAgentUpdatePinned {
        agent_id: String,
        pinned: bool,
    },
    ClearAgentSkippedVersion {
        agent_id: String,
    },
    RefreshAgentAuth,
    VerifyAgentAuth,
    RefreshAgentAuthModels,
    BeginAgentReauthentication,
    CancelAgentReauthentication,
    RequestAgentLogout,
    CancelAgentLogout,
    ConfirmAgentLogout,
    ToggleAgentAuthClearEnv {
        key: String,
    },
    AuthenticateAgent {
        method_id: String,
        env_values: BTreeMap<String, String>,
    },
    CancelAgentAuthentication {
        agent_id: String,
        operation_id: String,
    },
    SubmitAgentAuthManualCallback {
        callback_url: String,
    },
    FocusAgentAuthTerminal,
    CloseAgentAuthTerminal,
    ClearAgentDefaultModelSource {
        agent_id: String,
    },
    OpenAgentProfileCreator {
        agent_id: String,
        route_groups_tab: bool,
    },
    OpenAgentNativeImport {
        agent_id: String,
    },
    SelectAgentRouteGroup {
        route_id: String,
    },
    SetAgentDefaultRouteGroup {
        agent_id: String,
        route_id: String,
    },
    EditAgentRouteGroup {
        route_id: String,
    },
    UnbindAgentRouteGroup {
        route_id: String,
    },
    ReorderAgentRouteGroups {
        agent_id: String,
        ordered_route_ids: Vec<String>,
    },
    SelectAgentProviderProfile {
        profile_id: String,
    },
    SetAgentDefaultProviderProfile {
        agent_id: String,
        profile_id: String,
    },
    EditAgentSharedProvider {
        shared_provider_id: String,
    },
    EditAgentProviderProfile {
        profile_id: String,
    },
    DuplicateAgentProviderProfile {
        profile_id: String,
    },
    TestAgentProviderProfile {
        profile_id: String,
    },
    DeleteAgentProviderProfile {
        profile_id: String,
    },
    ReorderAgentProviderProfiles {
        agent_id: String,
        ordered_profile_ids: Vec<String>,
    },
    CloseAgentProviderModal,
    BindAgentExistingProvider {
        agent_id: String,
        shared_provider_id: String,
    },
    BindAgentExistingRouteGroup {
        agent_id: String,
        route_id: String,
    },
    OpenAgentNewRouteGroupFromPicker {
        agent_id: String,
    },
    OpenSharedProviderFromAgentModal {
        shared_provider_id: String,
    },
    FetchAgentProfileModalModels {
        agent_id: String,
        editing_profile_id: Option<String>,
        preset_id: Option<String>,
        base_url: String,
        api_key: String,
        protocol_base_urls: Vec<(ProviderModelWireApi, String)>,
        headers: Vec<(String, String)>,
        configured_models: Vec<AgentProfileModelItem>,
    },
    TestAgentProfileModalConnection(Box<AgentProfileModalSubmit>),
    DetectAgentProfileModalApis {
        agent_id: String,
        base_url: String,
        api_key: String,
        no_key: bool,
        protocol_base_urls: Vec<(ProviderModelWireApi, String)>,
        headers: Vec<(String, String)>,
    },
    SaveAgentProfileModal(Box<AgentProfileModalSubmit>),
    SaveAgentRouteGroupModal {
        agent_id: String,
        submit: Box<RouteGroupFormSubmit>,
    },

    // ── MCP ──────────────────────────────────────────────────────────────
    SelectMcpServer {
        id: String,
    },
    OpenMcpEditor {
        server_id: Option<String>,
    },
    CloseMcpEditor,
    SaveMcpEditor(McpEditorSubmit),
    SetMcpDirty {
        dirty: bool,
    },
    DeleteMcpServer {
        id: String,
    },
    ValidateMcpServer {
        id: String,
    },
    SetMcpAgentEnabled {
        id: String,
        agent_id: String,
        enabled: bool,
    },
    SetMcpAllAgentsEnabled {
        id: String,
        enabled: bool,
    },
    OpenMcpImport,
    CloseMcpImport,
    DiscoverMcpServers,
    ImportMcpDiscovery {
        discovery_id: String,
    },
    OpenMcpMarket,
    CloseMcpMarket,
    McpMarketQueryChanged {
        query: String,
        immediate: bool,
    },
    SetMcpMarketTransport {
        transport: Option<McpMarketTransportFilter>,
    },
    SetMcpMarketPage {
        page: usize,
    },
    BeginMcpMarketInstall {
        entry_id: String,
    },
    CancelMcpMarketInstall,
    ConfirmMcpMarketInstall {
        env_values: BTreeMap<String, String>,
        enable_agent_ids: Vec<String>,
    },

    // ── Skills ───────────────────────────────────────────────────────────
    SelectSkill {
        id: String,
    },
    OpenSkillEditor {
        skill_id: Option<String>,
    },
    CloseSkillEditor,
    SaveSkillEditor(SkillEditorSubmit),
    SetSkillDirty {
        dirty: bool,
    },
    DeleteSkill {
        id: String,
    },
    ValidateSkill {
        id: String,
    },
    SetSkillAgentEnabled {
        id: String,
        agent_id: String,
        enabled: bool,
    },
    SetSkillAllAgentsEnabled {
        id: String,
        enabled: bool,
    },
    OpenSkillImport,
    CloseSkillImport,
    DiscoverSkills,
    ImportSkillDiscovery {
        discovery_id: String,
    },
    OpenSkillMarket,
    CloseSkillMarket,
    SkillMarketQueryChanged {
        query: String,
        immediate: bool,
    },
    SetSkillMarketSort {
        sort: SkillMarketSort,
    },
    SetSkillMarketPage {
        page: usize,
    },
    LoadMoreSkillMarket,
    BeginSkillMarketInstall {
        entry_id: String,
    },
    CancelSkillMarketInstall,
    ConfirmSkillMarketInstall {
        enable_agent_ids: Vec<String>,
    },

    // ── Prompts ──────────────────────────────────────────────────────────
    SelectPrompt {
        id: String,
    },
    NewPrompt,
    SavePrompt {
        selected_id: Option<String>,
        name: String,
        body: String,
    },
    SetPromptStatus {
        id: String,
        status: PromptStatus,
    },
    DeletePrompt {
        id: String,
    },
    SetPromptDirty {
        dirty: bool,
    },

    // ── Providers & Gateway Workspace (Phase 3) ──────────────────────────
    SelectWorkspaceGateway,
    SelectWorkspaceProvider {
        profile_id: String,
    },
    SelectWorkspaceRouteGroup {
        route_id: String,
    },
    SetProviderDetailTab {
        tab: ProviderDetailTab,
    },
    SetRouteGroupDetailTab {
        tab: RouteGroupDetailTab,
    },
    SetGatewayDetailTab {
        tab: GatewayDetailTab,
    },
    SetTrafficRange {
        range: TrafficRangeKind,
    },
    OpenCreateProviderPage {
        preset_id: Option<String>,
    },
    CancelCreateProviderPage,
    OpenCreateRouteGroupPage,
    CancelCreateRouteGroupPage,
    ImportSharedProviders,
    RefreshModelCatalog,
    ToggleProviderFavorite {
        profile_id: String,
    },
    BatchSetWorkspaceEnabled {
        provider_ids: Vec<String>,
        route_ids: Vec<String>,
        enabled: bool,
    },
    BatchDeleteWorkspaceRecords {
        provider_ids: Vec<String>,
        route_ids: Vec<String>,
    },
    DismissUserPreset {
        preset_id: String,
    },
    RestoreDismissedPresets,
    FetchDraftProviderModels {
        wire_api: ProviderModelWireApi,
        base_url: String,
        models_url: Option<String>,
        api_key: Option<String>,
        proxy_url: Option<String>,
        direct_connect: bool,
        headers_json: String,
    },
    SaveProviderForm(Box<ProviderFormSubmit>),

    // Shared Provider Actions
    SetSharedProviderEnabled {
        profile_id: String,
        enabled: bool,
    },
    TestSharedProvider {
        profile_id: String,
    },
    FetchSharedProviderModels {
        profile_id: String,
    },
    CloseModelImportModal,
    ConfirmModelImportModal {
        profile_id: String,
        selected_model_ids: Vec<String>,
    },
    DeleteSharedProvider {
        profile_id: String,
    },
    BindSharedProviderAgent {
        profile_id: String,
        agent_id: String,
        bound: bool,
    },
    BindSharedProviderAllAgents {
        profile_id: String,
        bound: bool,
    },
    SetAgentDefaultSharedProvider {
        profile_id: String,
        agent_id: String,
    },

    // Shared Provider Keys
    AddProviderKey {
        profile_id: String,
        secret: String,
        display_name: Option<String>,
    },
    AddProviderKeysBatch {
        profile_id: String,
        lines: Vec<String>,
    },
    ReplaceProviderKey {
        profile_id: String,
        credential_id: String,
        secret: String,
    },
    RevealProviderKey {
        profile_id: String,
        credential_id: String,
        reveal: bool,
    },
    TestProviderKey {
        profile_id: String,
        credential_id: String,
    },
    SetProviderKeyEnabled {
        profile_id: String,
        credential_id: String,
        enabled: bool,
    },
    PreferProviderKey {
        profile_id: String,
        credential_id: String,
    },
    RemoveProviderKey {
        profile_id: String,
        credential_id: String,
    },
    SaveProviderKeyLimits {
        profile_id: String,
        credential_id: String,
        max_concurrency: Option<u32>,
        max_rpm: Option<u32>,
    },
    SaveProviderKeyScopeProxy {
        profile_id: String,
        credential_id: String,
        scope_proxy_json: String,
    },
    TestProviderKeyProxy {
        profile_id: String,
        credential_id: String,
    },

    // Shared Provider Models
    SetProviderModelEnabled {
        profile_id: String,
        model_id: String,
        enabled: bool,
    },
    SetAllProviderModelsEnabled {
        profile_id: String,
        enabled: bool,
    },
    SetProviderDefaultModel {
        profile_id: String,
        model_id: String,
    },
    SaveProviderModelEdit(ProviderModelEditSubmit),
    RequestProviderModelSuggestion {
        profile_id: String,
        model_id: String,
    },
    AdoptProviderModelSuggestion {
        profile_id: String,
        model_id: String,
        field_key: Option<String>,
    },
    AddCustomProviderModel {
        profile_id: String,
        model_id: String,
    },
    DeleteProviderModel {
        profile_id: String,
        model_id: String,
    },

    // Shared Provider Settings (Advanced)
    PatchProviderBehaviour {
        profile_id: String,
        patch: ProviderBehaviourPatch,
    },
    SaveProviderExtraBody {
        profile_id: String,
        rows: Vec<ProviderExtraBodyRow>,
    },
    ProbeProviderEndpoints {
        profile_id: String,
    },
    AdoptFastestProviderEndpoint {
        profile_id: String,
        url: String,
    },
    SaveProviderOverridesJson {
        profile_id: String,
        overrides_json: String,
    },

    // Route Groups
    SetRouteGroupEnabled {
        route_id: String,
        enabled: bool,
    },
    DuplicateRouteGroup {
        route_id: String,
    },
    DeleteRouteGroup {
        route_id: String,
    },
    SaveRouteGroupForm(RouteGroupFormSubmit),
    BindRouteGroupAgent {
        route_id: String,
        agent_id: String,
        bound: bool,
    },
    BindRouteGroupAllAgents {
        route_id: String,
        bound: bool,
    },
    SetAgentDefaultRouteGroupSource {
        route_id: String,
        agent_id: String,
    },
    CreateRecommendedRouteGroup {
        key: String,
    },
    DismissRecommendedRouteGroups,

    // Gateway
    SetGatewayEnabled {
        enabled: bool,
    },
    RenameGateway {
        display_name: String,
    },
    SelectGatewayRequestDay {
        day_key: String,
    },
    LoadOlderGatewayRequests,
    ClearGatewayRequests,
    PinGatewayRequest {
        request_id: Option<String>,
    },
    ReplayGatewayRequest {
        request_id: String,
    },
    RetryGatewayKey {
        profile_id: String,
        credential_id: String,
    },
    SaveGatewayTokenLimit {
        amount: String,
        window: GatewayTokenWindow,
    },
    ClearGatewayTokenLimit,
    SetGatewayProtocolTranslation {
        protocol: String,
        enabled: bool,
    },
    SetGatewayUserAgentMode {
        mode: GatewayUserAgentMode,
    },
    SaveGatewaySettings(GatewaySettingsSubmit),

    // Native Provider Import Modal
    CloseNativeImportModal,
    ConfirmNativeImport {
        item_ids: Vec<String>,
    },

    // ── Plugins & Marketplace ────────────────────────────────────────────
    SetPluginsSubView {
        sub_view: PluginsSubView,
    },
    RefreshPluginsInstalled,
    RefreshPublishedPlugins,
    SearchPluginMarket {
        query: String,
        category: Option<PluginCategory>,
        official_only: bool,
        sort: PluginMarketSort,
    },
    RefreshPluginMarket,
    LoadMorePluginMarket,
    TogglePluginFavorite {
        plugin_id: String,
    },
    OpenPluginDetail {
        plugin_id: String,
        from_market: bool,
    },
    ClosePluginDetail,
    RequestPluginInstall {
        plugin_id: Option<String>,
        version: Option<String>,
        source_uri: Option<String>,
        apply_theme: bool,
    },
    ClosePluginInstallReview,
    InstallPlugin {
        plugin_id: Option<String>,
        version: Option<String>,
        source_uri: Option<String>,
        approved_permissions: Vec<String>,
        apply_theme: bool,
    },
    CheckLocalPlugin {
        directory: String,
    },
    AttachLocalPlugin {
        directory: String,
    },
    SetPluginEnabled {
        plugin_id: String,
        enabled: bool,
    },
    SetPluginToolsExposed {
        plugin_id: String,
        expose: bool,
    },
    SetPluginAutoUpdate {
        plugin_id: String,
        policy: PluginAutoUpdatePolicy,
    },
    SavePluginSettings {
        plugin_id: String,
        values: BTreeMap<String, serde_json::Value>,
    },
    SavePluginSecret {
        plugin_id: String,
        setting_key: String,
        plaintext_value: Option<String>,
    },
    ConnectPluginOAuth {
        plugin_id: String,
    },
    DisconnectPluginOAuth {
        plugin_id: String,
    },
    SetPluginPermissions {
        plugin_id: String,
        grants: BTreeMap<String, bool>,
    },
    CheckPluginUpdates,
    OpenPluginUpdateReview {
        plugin_id: String,
    },
    ClosePluginUpdateReview,
    ApplyPluginUpdate {
        plugin_id: String,
        target_version: Option<String>,
        approved_new_permissions: bool,
    },
    SwitchPluginVersion {
        plugin_id: String,
        target_version: String,
        approved_new_permissions: bool,
    },
    PinPluginVersion {
        plugin_id: String,
        pinned_version: Option<String>,
    },
    UninstallPlugin {
        plugin_id: String,
        purge_settings: bool,
    },
    MarkPluginsKept {
        plugin_ids: Vec<String>,
    },
    BatchDisablePlugins {
        plugin_ids: Vec<String>,
    },
    BatchUninstallPlugins {
        plugin_ids: Vec<String>,
    },
    TryPluginTheme {
        plugin_id: String,
        theme_slug: String,
    },
    ApplyPluginTheme {
        plugin_id: String,
    },
    RevertPluginThemePreview,
    OpenPluginImportModal,
    ClosePluginImportModal,
    PickLocalPluginFolder,
    PickLocalPluginArchive,
    OpenPluginView {
        plugin_id: String,
        view_id: String,
    },
    /// Navigates to Bot Space and opens the 1-step Connect Cloud Assistant
    /// dialog pre-selected to `connector_id`.
    OpenConnectCloudAssistant {
        connector_id: vibex_core::CloudAssistantConnectorId,
    },
    StartCreatePluginWithAi,
    CloseCreatePluginWithAi,
    PickCreatePluginParentFolder,
    ClearCreatePluginStatus,
    EnterPluginAuthoringMode {
        template: PluginCreateStarterTemplate,
        slug: String,
        name: String,
        parent_dir: Option<String>,
        reuse_existing_dir: bool,
    },
    StartPublisherDeviceAuth,
    PollPublisherDeviceAuth {
        device_code_id: String,
    },
    CancelPublisherDeviceAuth,
    SignOutPublisher,
    OpenPluginPublishModal {
        source_dir: Option<String>,
    },
    ClosePluginPublishModal,
    PickPublishPluginFolder,
    CheckPublishPluginFolder {
        directory: String,
    },
    ConfirmPublishPlugin {
        source_dir: String,
        visibility: vibex_core::PluginVisibility,
        release_notes: String,
        submit_registry_pr: bool,
    },
    SetPublishedPluginVisibility {
        plugin_id: String,
        visibility: vibex_core::PluginVisibility,
    },
    WithdrawPublishedPluginVersion {
        plugin_id: String,
        version: String,
    },
    RevealLocalPluginFolder {
        directory: String,
    },
    ReloadLocalPlugin {
        plugin_id: String,
        directory: String,
    },
    CopyPluginDiagnostics {
        plugin_id: String,
        payload: String,
    },
    ClearPluginDiagnostics {
        plugin_id: String,
    },
    SimulatePluginWebhook {
        plugin_id: String,
        hook_id: String,
    },
    FilterMarketByPublisher {
        publisher: String,
    },
    ExitPluginSafeMode,
}

// ── Plugin Pure Domain Helpers ───────────────────────────────────────────────

/// Splits filtered installed plugins into two tiers:
/// - Active / attention-required rows (Enabled, PendingApproval, Error, DisabledByAdvisory, Incompatible)
/// - Turned-off rows (`Disabled`), folded into a collapsible drawer unless every
///   filtered result is turned off (so searching for a disabled plugin still shows it directly).
pub fn group_installed_plugins<'a>(
    plugins: &'a [&'a InstalledPlugin],
) -> (Vec<&'a InstalledPlugin>, Vec<&'a InstalledPlugin>) {
    let mut active = Vec::new();
    let mut turned_off = Vec::new();
    for plugin in plugins {
        if plugin.lifecycle_state == PluginLifecycleState::Disabled {
            turned_off.push(*plugin);
        } else {
            active.push(*plugin);
        }
    }
    if active.is_empty() && !turned_off.is_empty() {
        return (turned_off, Vec::new());
    }
    (active, turned_off)
}

/// Classifies a canonical plugin capability key into one of three risk tiers.
pub fn classify_plugin_permission_tier(capability_key: &str) -> PluginPermissionRiskTier {
    if capability_key.ends_with(".read")
        || capability_key == "storage"
        || capability_key == "notifications"
        || capability_key == "theme.provide"
        || capability_key == "ui.commands"
    {
        PluginPermissionRiskTier::Read
    } else if capability_key.ends_with(".write")
        || capability_key == "clipboard"
        || capability_key == "theme.control"
        || capability_key == "agent.send"
    {
        PluginPermissionRiskTier::Modify
    } else {
        PluginPermissionRiskTier::Operate
    }
}

/// Extracts a display-safe host label from an outbound URL for the external
/// link confirmation dialog. Returns `None` if the URL has embedded credentials
/// (`user:pass@`) or is not a valid `https://` URL.
pub fn parse_safe_external_link_host(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    let rest = trimmed.strip_prefix("https://")?;
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = authority.split(':').next().unwrap_or_default().trim();
    if host.is_empty() || host.chars().any(char::is_control) {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

// ── Pure Domain Helpers (Shared by NSH Views & Host Controller) ──────────────

/// Extract the `market-icon:<url>` tag URL from a resource's tag list, if any.
pub fn resource_market_icon_url(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find_map(|tag| tag.strip_prefix("market-icon:"))
        .map(str::trim)
        .filter(|url| !url.is_empty())
}

/// Normalize a Prompt draft before saving or comparing for dirty status.
/// Mirrors `apps/desktop/src/management.rs::normalized_prompt_draft`.
pub fn normalized_prompt_draft(name: &str, body: &str, locale: NshLocale) -> (String, String) {
    let trimmed_name = name.trim();
    let display_name = if trimmed_name.is_empty() {
        locale
            .tr("Reusable prompt", "可复用提示词", "可重複使用提示詞")
            .to_string()
    } else {
        trimmed_name.to_string()
    };
    let trimmed_body = body.trim();
    let body_value = if trimmed_body.is_empty() {
        locale
            .tr(
                "Review this workspace.",
                "请检查当前工作区。",
                "請檢查目前工作區。",
            )
            .to_string()
    } else {
        body.to_string()
    };
    (display_name, body_value)
}

fn text_matches_ignoring_crlf(saved: &str, draft: &str) -> bool {
    saved == draft || saved.replace("\r\n", "\n") == draft.replace("\r\n", "\n")
}

/// Compute whether the MCP editor draft differs from its initial seed values.
pub fn mcp_draft_differs_from(baseline: &McpEditorDraftInit, draft: &McpEditorDraftInit) -> bool {
    baseline.transport != draft.transport
        || baseline.scope != draft.scope
        || baseline.name != draft.name
        || baseline.command != draft.command
        || !text_matches_ignoring_crlf(&baseline.args_text, &draft.args_text)
        || baseline.url != draft.url
        || !text_matches_ignoring_crlf(&baseline.env_text, &draft.env_text)
        || !text_matches_ignoring_crlf(&baseline.headers_text, &draft.headers_text)
        || baseline.description != draft.description
}

/// Compute whether the Skill editor draft differs from its initial seed values.
pub fn skill_draft_differs_from(
    baseline: &SkillEditorDraftInit,
    draft: &SkillEditorDraftInit,
) -> bool {
    baseline.name != draft.name
        || baseline.description != draft.description
        || !text_matches_ignoring_crlf(&baseline.body, &draft.body)
}

/// Compute whether the Prompt editor draft differs from the saved record.
pub fn prompt_draft_differs_from(
    saved: Option<&Prompt>,
    name: &str,
    body: &str,
    locale: NshLocale,
) -> bool {
    match saved {
        None => !name.trim().is_empty() || !body.trim().is_empty(),
        Some(prompt) => {
            if prompt.display_name == name && text_matches_ignoring_crlf(&prompt.body, body) {
                return false;
            }
            let (saved_name, saved_body) =
                normalized_prompt_draft(&prompt.display_name, &prompt.body, locale);
            let (norm_name, norm_body) = normalized_prompt_draft(name, body, locale);
            saved_name != norm_name || !text_matches_ignoring_crlf(&saved_body, &norm_body)
        }
    }
}

/// Produce a clean single/two-line preview snippet of a Prompt body.
pub fn prompt_body_preview(body: &str) -> String {
    let compact: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() > 120 {
        let head: String = compact.chars().take(117).collect();
        format!("{head}...")
    } else {
        compact
    }
}

/// Parse newline-separated CLI arguments for stdio MCP servers.
pub fn parse_mcp_args_lines(input: &str) -> Vec<String> {
    input
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Parse `KEY=VALUE` lines for MCP environment variables (blank or malformed
/// lines are skipped cleanly, matching existing desktop behavior).
pub fn parse_mcp_env_lines(input: &str) -> Vec<McpServerEnvEntry> {
    input
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let (key, value) = trimmed.split_once('=')?;
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some(McpServerEnvEntry {
                name: key.to_string(),
                value: value.trim().to_string(),
            })
        })
        .collect()
}

/// Parse `Key: Value` or `Key=Value` lines for HTTP/SSE MCP headers.
/// Returns `Err(1-based line number)` on the first malformed line.
pub fn parse_mcp_header_lines(input: &str) -> Result<Vec<McpServerHeaderEntry>, usize> {
    let mut out = Vec::new();
    for (idx, line) in input.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let split = trimmed.split_once(':').or_else(|| trimmed.split_once('='));
        let Some((key, value)) = split else {
            return Err(idx + 1);
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(idx + 1);
        }
        out.push(McpServerHeaderEntry {
            name: key.to_string(),
            value: value.trim().to_string(),
        });
    }
    Ok(out)
}

/// Return the normalized query for Skill Market search (`< 2` chars means
/// browse mode, returning `None`).
pub fn skill_market_search_query(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() < 2 {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Slice one 1-based page from a local slice of market entries.
pub fn market_page_slice<T>(entries: &[T], page: usize, page_size: usize) -> &[T] {
    let size = page_size.max(1);
    let start = page.saturating_sub(1).saturating_mul(size);
    if start >= entries.len() {
        &[]
    } else {
        let end = (start + size).min(entries.len());
        &entries[start..end]
    }
}

/// Reduce an RFC3339 market timestamp (e.g. `2026-04-02T12:34:56Z`) to a short
/// calendar date (`2026-04-02`).
pub fn market_timestamp_date(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 && trimmed.as_bytes()[4] == b'-' && trimmed.as_bytes()[7] == b'-' {
        Some(&trimmed[..10])
    } else {
        None
    }
}

/// Render a human-readable command or endpoint preview for an MCP Market entry.
pub fn mcp_market_command_preview(entry: &McpMarketEntry) -> String {
    match entry.transport {
        McpServerTransportKind::Stdio => {
            let mut parts = Vec::new();
            if let Some(cmd) = entry.command.as_deref().filter(|s| !s.trim().is_empty()) {
                parts.push(cmd.trim().to_string());
            }
            for arg in &entry.args {
                if arg.contains(' ') {
                    parts.push(format!("\"{arg}\""));
                } else {
                    parts.push(arg.clone());
                }
            }
            parts.join(" ")
        }
        McpServerTransportKind::Http | McpServerTransportKind::Sse => {
            entry.url.as_deref().unwrap_or_default().trim().to_string()
        }
    }
}

/// Render a short single-line command or endpoint summary for an installed MCP
/// server.
pub fn mcp_server_endpoint_summary(server: &McpServer) -> String {
    match server.transport_kind {
        McpServerTransportKind::Stdio => {
            let mut parts = Vec::new();
            if let Some(cmd) = server.command.as_deref().filter(|s| !s.trim().is_empty()) {
                parts.push(cmd.trim().to_string());
            }
            for arg in &server.args {
                parts.push(arg.clone());
            }
            parts.join(" ")
        }
        McpServerTransportKind::Http | McpServerTransportKind::Sse => {
            server.url.as_deref().unwrap_or_default().trim().to_string()
        }
    }
}

/// Resolve the GitHub repository URL for a Skill Market entry's `owner/repo`
/// source.
pub fn skill_market_repo_url(entry: &SkillMarketEntry) -> Option<String> {
    let source = entry.source.trim();
    if source.starts_with("https://") || source.starts_with("http://") {
        Some(source.to_string())
    } else if source.contains('/') && !source.contains(' ') {
        Some(format!("https://github.com/{source}"))
    } else {
        None
    }
}

/// Extract the registry entry ID from an installed MCP server's `market:<id>` tag.
pub fn mcp_market_entry_id(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find_map(|tag| tag.strip_prefix("market:"))
        .map(str::trim)
        .filter(|entry_id| !entry_id.is_empty())
}

/// Extract the host[:port] component from an `http://` or `https://` URL.
pub fn extract_url_host(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?.trim();
    if host.is_empty() { None } else { Some(host) }
}

/// Format a Unix epoch millisecond timestamp as a UTC calendar date
/// (`YYYY-MM-DD`). Returns `None` for non-positive timestamps.
pub fn format_epoch_ms_date(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    let days = ms / 86_400_000;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    Some(format!("{year:04}-{m:02}-{d:02}"))
}

/// Concise localized summary of an MCP catalog entry's environment / header
/// configuration requirements for detail header cards.
pub fn format_mcp_market_env_summary(env: &[MarketEnvRequirement], locale: NshLocale) -> String {
    if env.is_empty() {
        return locale.tr("Zero-config", "免配置", "免設定").to_string();
    }
    let required = env.iter().filter(|e| e.required).count();
    let has_secret = env.iter().any(|e| e.secret);
    let total = env.len();

    if required > 0 && has_secret {
        locale.tr_fmt(
            "{n} required · secret",
            "{n} 项必填 · 含密钥",
            "{n} 項必填 · 含金鑰",
            &[("n", required.to_string())],
        )
    } else if required > 0 {
        locale.tr_fmt(
            "{n} required",
            "{n} 项必填",
            "{n} 項必填",
            &[("n", required.to_string())],
        )
    } else if has_secret {
        locale.tr_fmt(
            "{n} optional · secret",
            "{n} 项可选 · 含密钥",
            "{n} 項可選 · 含金鑰",
            &[("n", total.to_string())],
        )
    } else {
        locale.tr_fmt(
            "{n} optional",
            "{n} 项可选",
            "{n} 項可選",
            &[("n", total.to_string())],
        )
    }
}

/// Concise localized summary of an installed MCP server's configured env vars,
/// headers, and secret references.
pub fn format_mcp_server_params_summary(server: &McpServer, locale: NshLocale) -> String {
    let mut parts = Vec::new();
    if !server.env.is_empty() {
        parts.push(locale.tr_fmt(
            "{n} env",
            "{n} 环境变量",
            "{n} 環境變數",
            &[("n", server.env.len().to_string())],
        ));
    }
    if !server.headers.is_empty() {
        parts.push(locale.tr_fmt(
            "{n} headers",
            "{n} 请求头",
            "{n} 請求標頭",
            &[("n", server.headers.len().to_string())],
        ));
    }
    if !server.secret_references.is_empty() {
        parts.push(locale.tr_fmt(
            "{n} secrets",
            "{n} 密钥",
            "{n} 金鑰",
            &[("n", server.secret_references.len().to_string())],
        ));
    }
    if parts.is_empty() {
        locale.tr("None", "无", "無").to_string()
    } else {
        parts.join(" · ")
    }
}

/// Compact localized summary of a Skill Markdown document's byte size and line
/// count.
pub fn format_skill_content_summary(content: &str, locale: NshLocale) -> Option<String> {
    if content.trim().is_empty() {
        return None;
    }
    let size = format_bytes(content.len() as u64);
    let lines = content.lines().count().max(1);
    Some(locale.tr_fmt(
        "{size} · {lines} lines",
        "{size} · {lines} 行",
        "{size} · {lines} 行",
        &[("size", size), ("lines", lines.to_string())],
    ))
}

/// Filter out internal registry tracking tags (`market:*`) and blanks so detail
/// cards only show user-facing tags.
pub fn user_facing_tags(tags: &[String]) -> Vec<&str> {
    tags.iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|tag| !tag.is_empty() && !tag.starts_with("market:"))
        .collect()
}

/// Derive a repository URL for an installed Skill when its `source_uri` points
/// to a marketplace slug (`market:<owner>/<repo>/<skill>`) or an HTTP(S) URL.
pub fn skill_installed_repo_url(source_uri: Option<&str>) -> Option<String> {
    let raw = source_uri?.trim();
    if raw.starts_with("https://") || raw.starts_with("http://") {
        return Some(raw.to_string());
    }
    let entry_id = raw.strip_prefix("market:")?.trim();
    let mut parts = entry_id.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if owner.is_empty() || repo.is_empty() {
        None
    } else {
        Some(format!("https://github.com/{owner}/{repo}"))
    }
}

/// Derive the publisher avatar URL from a market-installed Skill's
/// `source_uri` (`market:<owner>/<repo>/<skill>`).
pub fn skill_market_icon_url_for_source_uri(source_uri: &str) -> Option<String> {
    let entry_id = source_uri.strip_prefix("market:")?;
    let owner = entry_id.split('/').next()?.trim();
    (!owner.is_empty()).then(|| format!("https://github.com/{owner}.png?size=96"))
}

/// Case-insensitive filter for an Agent sidebar entry matching against label,
/// id, or description.
pub fn agent_matches_search(item: &AgentSidebarItem, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    item.label.to_lowercase().contains(&needle)
        || item.id.to_lowercase().contains(&needle)
        || item
            .description
            .as_deref()
            .is_some_and(|desc| desc.to_lowercase().contains(&needle))
}

/// Move the element at `index` up (`delta = -1`) or down (`delta = 1`) in
/// `ids`, returning `Some(new_ids)` when the move changes the ordering.
pub fn reorder_ids_by_step(ids: &[String], index: usize, move_up: bool) -> Option<Vec<String>> {
    if ids.len() < 2 || index >= ids.len() {
        return None;
    }
    let target = if move_up {
        index.checked_sub(1)?
    } else {
        let next = index + 1;
        if next >= ids.len() {
            return None;
        }
        next
    };
    let mut next = ids.to_vec();
    next.swap(index, target);
    Some(next)
}

// ── Providers & Gateway Pure Domain Helpers (Phase 3) ────────────────────────

/// Case-insensitive search across a Shared Provider's display name, endpoint
/// URL, configured model IDs, and API key display names.
pub fn provider_matches_search(item: &ProviderSidebarItem, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    item.display_name.to_lowercase().contains(&needle)
        || item.endpoint_url.to_lowercase().contains(&needle)
        || item
            .model_ids
            .iter()
            .any(|id| id.to_lowercase().contains(&needle))
        || item
            .key_names
            .iter()
            .any(|name| name.to_lowercase().contains(&needle))
}

/// Filter predicate for a Shared Provider sidebar entry.
pub fn provider_matches_filter(item: &ProviderSidebarItem, filter: ProviderFilterKind) -> bool {
    match filter {
        ProviderFilterKind::All => true,
        ProviderFilterKind::Enabled => item.enabled,
        ProviderFilterKind::Disabled => !item.enabled,
        ProviderFilterKind::NeedsKey => item.needs_key,
        ProviderFilterKind::Warning => item.needs_key || !item.has_enabled_model,
        ProviderFilterKind::Shared => item.bound_agent_ids.len() > 1,
        ProviderFilterKind::OneAgent => item.bound_agent_ids.len() == 1,
    }
}

/// Sort Shared Providers with **favorites always pinned first**, then according
/// to `sort` (ties broken deterministically by case-insensitive display name).
pub fn sort_provider_sidebar_items(items: &mut [ProviderSidebarItem], sort: ProviderSortKind) {
    items.sort_by(|a, b| {
        b.favorite
            .cmp(&a.favorite)
            .then_with(|| match sort {
                ProviderSortKind::Name => a
                    .display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase()),
                ProviderSortKind::RecentlyUpdated => b.updated_at_ms.cmp(&a.updated_at_ms),
                ProviderSortKind::MostAgents => {
                    b.bound_agent_ids.len().cmp(&a.bound_agent_ids.len())
                }
                ProviderSortKind::Health => {
                    b.health_tone.sort_rank().cmp(&a.health_tone.sort_rank())
                }
            })
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
    });
}

/// Classify a Provider preset into `UserDefined`, `Local`, `Relay`, or `Vendor`.
pub fn classify_preset_category(
    id: &str,
    is_user_defined: bool,
    no_key: bool,
    base_url: &str,
) -> PresetCategoryKind {
    if is_user_defined {
        return PresetCategoryKind::UserDefined;
    }
    let lower_id = id.trim().to_lowercase();
    let lower_url = base_url.trim().to_lowercase();
    if no_key
        || lower_id.contains("ollama")
        || lower_id.contains("lmstudio")
        || lower_url.contains("127.0.0.1")
        || lower_url.contains("localhost")
        || lower_url.contains("[::1]")
    {
        return PresetCategoryKind::Local;
    }
    const RELAY_IDS: &[&str] = &[
        "openrouter",
        "opencode-go",
        "opencode-zen",
        "clinepass",
        "commandcode",
        "requesty",
        "portkey",
        "aihubmix",
        "vercel-gateway",
        "helicone",
        "modelscope",
        "anyrouter",
        "opendesign",
        "aiapi-network",
        "tencent-coding-plan",
        "volcengine-coding-plan",
        "alibaba-coding-plan",
    ];
    if RELAY_IDS.contains(&lower_id.as_str()) {
        PresetCategoryKind::Relay
    } else {
        PresetCategoryKind::Vendor
    }
}

/// Case-insensitive search across a Provider preset's id, name, website,
/// plan note, models, and endpoint URLs.
pub fn preset_matches_search(preset: &ProviderPresetView, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    preset.id.to_lowercase().contains(&needle)
        || preset.display_name.to_lowercase().contains(&needle)
        || preset.base_url.to_lowercase().contains(&needle)
        || preset
            .website
            .as_deref()
            .is_some_and(|w| w.to_lowercase().contains(&needle))
        || preset
            .plan_note
            .as_deref()
            .is_some_and(|n| n.to_lowercase().contains(&needle))
        || preset
            .models
            .iter()
            .any(|m| m.to_lowercase().contains(&needle))
        || preset
            .endpoints
            .iter()
            .any(|(_, u)| u.to_lowercase().contains(&needle))
}

/// Validate a proxy URL scheme (`http://`, `https://`, `socks5://`, `socks5h://`).
/// Empty or whitespace-only strings are valid (meaning inherit system proxy).
pub fn validate_proxy_url(raw: &str) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let valid_scheme = trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("socks5://")
        || trimmed.starts_with("socks5h://");
    if !valid_scheme {
        return Err("Proxy URL must start with http://, https://, socks5://, or socks5h://");
    }
    let rest = trimmed.split_once("://").map(|(_, r)| r).unwrap_or("");
    if rest.trim().is_empty() || rest.chars().any(char::is_whitespace) {
        return Err("Proxy URL is missing a valid host");
    }
    Ok(())
}

/// Nearest-rank percentile (`p` in `0.0..=1.0`, e.g. `0.5` for p50, `0.95` for p95).
pub fn nearest_rank_percentile(mut samples: Vec<i64>, p: f64) -> Option<i64> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let clamped = p.clamp(0.0, 1.0);
    let rank = ((samples.len() as f64) * clamped).ceil() as usize;
    let idx = rank.saturating_sub(1).min(samples.len() - 1);
    samples.get(idx).copied()
}

/// Domain invariant from `docs/specs/surfaces/provider-workbench.md`:
/// `Allow self-signed TLS` MUST be disabled (locked off) for catalogued
/// non-local providers (`catalog_id.is_some() && category != Some("local")`).
pub fn provider_tls_override_locked(catalog_id: Option<&str>, category: Option<&str>) -> bool {
    vibex_core::provider_tls_override_locked(catalog_id, category)
}

/// Safe human-readable model label stripping internal `group/<route_id>/` routing prefix.
pub fn served_model_safe_label(requested: &str) -> String {
    match vibex_core::route_group_model_ref(requested) {
        Some(parsed) => parsed.model_id.trim().to_string(),
        None => requested.to_string(),
    }
}

/// Compact token counter matching Gateway / Provider traffic displays (`1.2K`, `3.4M`, `0`).
pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.2}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Case-insensitive search across a Route Group sidebar item.
pub fn route_group_matches_search(item: &RouteGroupSidebarItem, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    item.display_name.to_lowercase().contains(&needle)
        || item
            .agent_model_id
            .as_deref()
            .is_some_and(|m| m.to_lowercase().contains(&needle))
        || item.members.iter().any(|m| {
            m.provider_name.to_lowercase().contains(&needle)
                || m.model_id.to_lowercase().contains(&needle)
        })
}

/// Compact wire protocol label suitable for tight overview card subtitles.
pub fn wire_api_compact_label(wire: ProviderModelWireApi) -> &'static str {
    match wire {
        ProviderModelWireApi::OpenaiChatCompletions => "OpenAI",
        ProviderModelWireApi::OpenaiResponses => "Responses",
        ProviderModelWireApi::AnthropicMessages => "Anthropic",
        ProviderModelWireApi::MistralConversations => "Mistral",
        ProviderModelWireApi::GoogleGenerativeAi => "Gemini",
        ProviderModelWireApi::GoogleVertex => "Vertex",
        ProviderModelWireApi::AwsBedrockConverse => "Bedrock",
    }
}

/// Format wire API enum into a crisp human-readable badge label.
pub fn wire_api_short_label(wire: ProviderModelWireApi) -> &'static str {
    match wire {
        ProviderModelWireApi::OpenaiChatCompletions => "OpenAI Chat",
        ProviderModelWireApi::OpenaiResponses => "OpenAI Responses",
        ProviderModelWireApi::AnthropicMessages => "Anthropic",
        ProviderModelWireApi::MistralConversations => "Mistral",
        ProviderModelWireApi::GoogleGenerativeAi => "Gemini",
        ProviderModelWireApi::GoogleVertex => "Vertex AI",
        ProviderModelWireApi::AwsBedrockConverse => "Bedrock",
    }
}

/// Format reasoning effort enum into a short label.
pub fn reasoning_effort_label(effort: ProviderReasoningEffortLevel) -> &'static str {
    match effort {
        ProviderReasoningEffortLevel::Off => "off",
        ProviderReasoningEffortLevel::Minimal => "minimal",
        ProviderReasoningEffortLevel::Low => "low",
        ProviderReasoningEffortLevel::Medium => "medium",
        ProviderReasoningEffortLevel::High => "high",
        ProviderReasoningEffortLevel::Xhigh => "xhigh",
        ProviderReasoningEffortLevel::Max => "max",
    }
}

#[cfg(test)]
mod tests {
    use super::PluginsSlice;

    #[test]
    fn plugins_slice_defaults_to_local_authority_and_supports_remote_flag() {
        let local = PluginsSlice::default();
        assert!(local.is_local_authority);

        let remote = PluginsSlice {
            is_local_authority: false,
            ..PluginsSlice::default()
        };
        assert!(!remote.is_local_authority);
    }
}
