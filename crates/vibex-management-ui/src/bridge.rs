//! Arc-sharded state snapshots, typed commands, and pure domain helpers for
//! the NSH Config Center (`vibex-management-ui`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vibex_core::{
    AgentAuthMethodKind, AgentBuiltinTool, AgentInstallStatus, AgentManagedInstallStatus,
    AgentProgramPreference, McpMarketEntry, McpMarketTransportFilter, McpServer,
    McpServerDiscoveryResponse, McpServerEnvEntry, McpServerHeaderEntry, McpServerScopeKind,
    McpServerTransportKind, Prompt, PromptStatus, ProviderKind, Skill, SkillDiscoveryResponse,
    SkillMarketDocument, SkillMarketEntry, SkillMarketSort,
};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{NshBridge, NshLocale, NshThemePalette, NshUiAppearance};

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
    pub import_open: bool,
    pub discovery: Option<SkillDiscoveryResponse>,
    pub market_open: bool,
    pub market_query_nonce: u64,
    pub market_query_seed: String,
    pub market_sort: SkillMarketSort,
    pub market_entries: Vec<SkillMarketEntry>,
    pub market_summaries: BTreeMap<String, String>,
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
            import_open: false,
            discovery: None,
            market_open: false,
            market_query_nonce: 0,
            market_query_seed: String::new(),
            market_sort: SkillMarketSort::Recommended,
            market_entries: Vec::new(),
            market_summaries: BTreeMap::new(),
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
    pub install_status: AgentInstallStatus,
    pub managed_status: AgentManagedInstallStatus,
    pub status_label: String,
    pub supports_model_providers: bool,
    pub provider_profile_count: usize,
    pub show_install_prompt: bool,
    pub pending: bool,
    pub tools: Vec<AgentBuiltinToolState>,
}

/// Installation & version card projection for the selected Agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInstallView {
    pub managed: bool,
    pub is_builtin: bool,
    pub installed: bool,
    pub install_status: AgentInstallStatus,
    pub managed_status: AgentManagedInstallStatus,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub rollback_version: Option<String>,
    pub resolved_origin_summary: String,
    pub user_cli_upgrade_command: Option<String>,
    pub program_preference: AgentProgramPreference,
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
    pub supports_model_providers: bool,
    pub supports_native_provider_import: bool,
    pub installation_pending: bool,
    pub installation_pending_title: String,
    pub installation_pending_subtitle: String,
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

/// Complete Arc-sharded snapshot sent from GPUI `ManagementCenter` into NSH
/// `ManagementRoot`.
#[derive(Clone, Debug, PartialEq)]
pub struct ManagementSnapshot {
    pub revision: u64,
    pub theme: NshThemePalette,
    pub appearance: NshUiAppearance,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub active_section: ManagementSection,
    pub refreshing: bool,
    pub nav: Arc<NavSummarySlice>,
    pub agents: Arc<Vec<AgentTargetInfo>>,
    pub agents_section: Arc<AgentsSlice>,
    /// Runtime-fetched market & installed resource icons encoded as
    /// `data:<mime>;base64,...` URIs keyed by MCP market `entry.id` or asset URL.
    pub market_icons: Arc<BTreeMap<String, String>>,
    pub mcp: Arc<McpSlice>,
    pub skills: Arc<SkillsSlice>,
    pub prompts: Arc<PromptsSlice>,
}

impl Default for ManagementSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            theme: NshThemePalette::default_for_mode(false),
            appearance: NshUiAppearance::default(),
            locale: NshLocale::En,
            dark_mode: false,
            active_section: ManagementSection::Agents,
            refreshing: false,
            nav: Arc::new(NavSummarySlice::default()),
            agents: Arc::new(Vec::new()),
            agents_section: Arc::new(AgentsSlice::default()),
            market_icons: Arc::new(BTreeMap::new()),
            mcp: Arc::new(McpSlice::default()),
            skills: Arc::new(SkillsSlice::default()),
            prompts: Arc::new(PromptsSlice::default()),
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

    // ── MCP ──────────────────────────────────────────────────────────────
    SelectMcpServer {
        id: String,
    },
    OpenMcpEditor {
        server_id: Option<String>,
    },
    CloseMcpEditor,
    SaveMcpEditor(McpEditorSubmit),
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
    DiscoverMcpServers,
    ImportMcpDiscovery {
        discovery_id: String,
    },
    OpenMcpMarket,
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
    DiscoverSkills,
    ImportSkillDiscovery {
        discovery_id: String,
    },
    OpenSkillMarket,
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
            let (norm_name, norm_body) = normalized_prompt_draft(name, body, locale);
            prompt.display_name != norm_name || prompt.body != norm_body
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
