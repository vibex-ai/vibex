//! Native mobile Config Center (`配置中心`) screen.
//!
//! Mobile-adapted counterpart to desktop `vibex-management-ui` using borderless
//! layered tonal cards, brand logos, and bottom-sheet inspection/editing:
//! - Five sections inside a sleek recessed horizontal tab strip:
//!   `Agents`, `Providers`, `MCP`, `Skills`, and `Prompts`.
//! - Clean Agent rows (brand logo, name, runtime origin/version, status pill,
//!   and toggle switch — no verbose Agent descriptions).
//! - Hero Model Gateway card with 3-column live telemetry, Route Groups, and
//!   Shared Model Providers with vendor brand icons and live connection testing.
//! - MCP & Skills management with enable toggles, validation, per-Agent
//!   enablement matrices, and two-step delete confirmation.
//! - Reusable Prompts list with inline create/edit/copy/delete bottom sheet.

use std::rc::Rc;

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    copy, layout, theme,
    ui::{
        action, field, markdown,
        sheet::{bottom_sheet, sheet_body, sheet_header},
        surface,
    },
};

/// Collapsed preview budget for long Skill Markdown documents (`SKILL.md`).
const SKILL_DOC_PREVIEW_LINES: usize = 14;
const SKILL_DOC_PREVIEW_CHARS: usize = 900;

/// Semantic tone for Config Center status pills and banners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManagementTone {
    #[default]
    Neutral,
    Success,
    Warning,
    Danger,
    Accent,
}

impl ManagementTone {
    pub(crate) fn color(self) -> Hsla {
        match self {
            Self::Neutral => theme::text_muted(),
            Self::Success => theme::accent_success(),
            Self::Warning => theme::accent_yellow(),
            Self::Danger => theme::accent_red(),
            Self::Accent => theme::accent_blue(),
        }
    }
}

/// Top-level sections inside mobile Config Center.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ManagementTabView {
    #[default]
    Agents,
    Providers,
    Mcp,
    Skills,
    Prompts,
}

impl ManagementTabView {
    pub const ALL: [Self; 5] = [
        Self::Agents,
        Self::Providers,
        Self::Mcp,
        Self::Skills,
        Self::Prompts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Agents => copy::text("Agents", "Agent", "Agent"),
            Self::Providers => copy::text("Providers", "供应商", "供應商"),
            Self::Mcp => copy::text("MCP", "MCP", "MCP"),
            Self::Skills => copy::text("Skills", "Skills", "Skills"),
            Self::Prompts => copy::text("Prompts", "提示词", "提示詞"),
        }
    }

    fn icon(self) -> ImageSrc {
        match self {
            Self::Agents => icon!("bot"),
            Self::Providers => icon!("server"),
            Self::Mcp => icon!("plug-zap"),
            Self::Skills => icon!("sparkles"),
            Self::Prompts => icon!("file-text"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AgentFilterMode {
    #[default]
    All,
    Enabled,
    Updates,
}

/// One Agent row + detail data in Config Center.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentItemView {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub added: bool,
    pub enabled: bool,
    pub installed: bool,
    pub managed: bool,
    pub is_custom: bool,
    pub status_label: String,
    pub status_tone: ManagementTone,
    pub origin_summary: String,
    pub installed_version: Option<String>,
    pub available_version: Option<String>,
    pub has_update: bool,
    pub install_busy: bool,
    pub can_install_managed: bool,
    pub last_error: Option<String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
}

/// Gateway live summary card shown at the top of the Providers tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GatewaySummaryView {
    pub available: bool,
    pub enabled: bool,
    pub running: bool,
    pub status_label: String,
    pub status_tone: ManagementTone,
    pub port: Option<u16>,
    pub route_count: usize,
    pub degraded_routes: usize,
    pub ready_keys: usize,
    pub cooling_keys: usize,
    pub invalid_keys: usize,
    pub model_count: usize,
    pub notice: Option<String>,
}

/// One endpoint belonging to a Shared Model Provider (read-only on mobile).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderEndpointView {
    pub url: String,
    pub protocol: Option<String>,
}

/// One masked credential belonging to a Shared Model Provider (never raw secrets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCredentialView {
    pub display_name: String,
    pub masked_hint: String,
    pub status_label: String,
    pub status_tone: ManagementTone,
}

/// One Shared Model Provider entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderItemView {
    pub id: String,
    pub display_name: String,
    pub vendor_hint: Option<String>,
    pub enabled: bool,
    pub status_label: String,
    pub status_tone: ManagementTone,
    pub default_model_id: Option<String>,
    pub model_count: usize,
    pub credential_count: usize,
    pub endpoints: Vec<ProviderEndpointView>,
    pub credentials: Vec<ProviderCredentialView>,
    pub models: Vec<String>,
}

/// One member inside a Model Route Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupMemberView {
    pub provider_name: String,
    pub model_id: String,
    pub enabled: bool,
    pub weight: u32,
}

/// One Model Route Group entry (read-only inspection on mobile).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteGroupItemView {
    pub id: String,
    pub display_name: String,
    pub description: Option<String>,
    pub strategy_label: String,
    pub strategy_guidance: String,
    pub agent_model_id: Option<String>,
    pub members: Vec<RouteGroupMemberView>,
}

/// One Agent toggle inside an MCP or Skill enablement matrix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentMatrixRowView {
    pub agent_id: String,
    pub agent_label: String,
    pub enabled: bool,
}

/// One MCP Server entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerItemView {
    pub id: String,
    pub display_name: String,
    pub icon_uri: Option<String>,
    pub icon_svg: Option<String>,
    pub transport_label: String,
    pub scope_label: String,
    pub endpoint_summary: String,
    pub description: Option<String>,
    pub enabled: bool,
    pub enabled_agent_count: usize,
    pub agent_matrix: Vec<AgentMatrixRowView>,
}

/// One Skill entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillItemView {
    pub id: String,
    pub display_name: String,
    pub icon_uri: Option<String>,
    pub icon_svg: Option<String>,
    pub source_label: String,
    pub scope_label: String,
    pub description: Option<String>,
    pub content_preview: Option<String>,
    pub enabled: bool,
    pub enabled_agent_count: usize,
    pub agent_matrix: Vec<AgentMatrixRowView>,
}

/// One Prompt entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptItemView {
    pub id: String,
    pub display_name: String,
    pub body: String,
    pub preview: String,
    pub enabled: bool,
    pub scope_label: String,
}

/// Live test/validation feedback banner scoped to one item id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFeedbackView {
    pub item_id: String,
    pub message: String,
    pub tone: ManagementTone,
}

type Action = Rc<dyn Fn()>;
type IdAction = Rc<dyn Fn(String)>;
type ToggleAction = Rc<dyn Fn(String, bool)>;
type MatrixToggleAction = Rc<dyn Fn(String, String, bool)>;
type SavePromptAction = Rc<dyn Fn(Option<String>, String, String, bool)>;
type OpenPromptEditor = Rc<dyn Fn(Option<&PromptItemView>)>;

/// Reactive state and callbacks for the mobile Config Center page.
#[derive(Clone)]
pub struct ManagementHost {
    pub open: Signal<bool>,
    pub active_tab: Signal<ManagementTabView>,
    pub loading: Signal<bool>,
    pub busy: Signal<bool>,
    pub runtime_label: Signal<Option<SharedString>>,
    pub error: Signal<Option<SharedString>>,
    pub notice: Signal<Option<SharedString>>,
    pub actionable_update_count: Signal<usize>,
    pub agents: Signal<Vec<AgentItemView>>,
    pub gateway: Signal<GatewaySummaryView>,
    pub providers: Signal<Vec<ProviderItemView>>,
    pub routes: Signal<Vec<RouteGroupItemView>>,
    pub mcp_servers: Signal<Vec<McpServerItemView>>,
    pub skills: Signal<Vec<SkillItemView>>,
    pub prompts: Signal<Vec<PromptItemView>>,
    pub item_feedback: Signal<Option<ItemFeedbackView>>,
    pub on_open: Action,
    pub on_close: Action,
    pub on_select_tab: Rc<dyn Fn(ManagementTabView)>,
    pub on_refresh: Action,
    pub on_clear_error: Action,
    pub on_clear_notice: Action,
    // Agents
    pub on_toggle_agent: ToggleAction,
    pub on_refresh_agent: IdAction,
    pub on_check_agent_update: IdAction,
    pub on_install_agent: IdAction,
    // Providers & Gateway
    pub on_toggle_gateway: Rc<dyn Fn(bool)>,
    pub on_toggle_provider: ToggleAction,
    pub on_test_provider: IdAction,
    // MCP
    pub on_toggle_mcp: ToggleAction,
    pub on_toggle_mcp_agent: MatrixToggleAction,
    pub on_validate_mcp: IdAction,
    pub on_delete_mcp: IdAction,
    // Skills
    pub on_toggle_skill: ToggleAction,
    pub on_toggle_skill_agent: MatrixToggleAction,
    pub on_validate_skill: IdAction,
    pub on_delete_skill: IdAction,
    // Prompts
    pub on_save_prompt: SavePromptAction,
    pub on_toggle_prompt: ToggleAction,
    pub on_delete_prompt: IdAction,
}

impl ManagementHost {
    /// Inert placeholder host used by headless fixture tests.
    pub fn empty() -> Self {
        let noop: Action = Rc::new(|| {});
        let noop_id: IdAction = Rc::new(|_| {});
        let noop_toggle: ToggleAction = Rc::new(|_, _| {});
        let noop_matrix: MatrixToggleAction = Rc::new(|_, _, _| {});
        Self {
            open: signal(false),
            active_tab: signal(ManagementTabView::Agents),
            loading: signal(false),
            busy: signal(false),
            runtime_label: signal(None),
            error: signal(None),
            notice: signal(None),
            actionable_update_count: signal(0),
            agents: signal(Vec::new()),
            gateway: signal(GatewaySummaryView::default()),
            providers: signal(Vec::new()),
            routes: signal(Vec::new()),
            mcp_servers: signal(Vec::new()),
            skills: signal(Vec::new()),
            prompts: signal(Vec::new()),
            item_feedback: signal(None),
            on_open: noop.clone(),
            on_close: noop.clone(),
            on_select_tab: Rc::new(|_| {}),
            on_refresh: noop.clone(),
            on_clear_error: noop.clone(),
            on_clear_notice: noop,
            on_toggle_agent: noop_toggle.clone(),
            on_refresh_agent: noop_id.clone(),
            on_check_agent_update: noop_id.clone(),
            on_install_agent: noop_id.clone(),
            on_toggle_gateway: Rc::new(|_| {}),
            on_toggle_provider: noop_toggle.clone(),
            on_test_provider: noop_id.clone(),
            on_toggle_mcp: noop_toggle.clone(),
            on_toggle_mcp_agent: noop_matrix.clone(),
            on_validate_mcp: noop_id.clone(),
            on_delete_mcp: noop_id.clone(),
            on_toggle_skill: noop_toggle.clone(),
            on_toggle_skill_agent: noop_matrix,
            on_validate_skill: noop_id.clone(),
            on_delete_skill: noop_id.clone(),
            on_save_prompt: Rc::new(|_, _, _, _| {}),
            on_toggle_prompt: noop_toggle,
            on_delete_prompt: noop_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ActiveSheet {
    None,
    Agent(String),
    Provider(String),
    Route(String),
    Mcp(String),
    Skill(String),
    Prompt { id: Option<String> },
}

/// Full-height native mobile Config Center page mounted in `ShellPage::Home`.
pub fn management_page(host: ManagementHost) -> impl IntoElement {
    let active_tab = host.active_tab;
    let loading = host.loading;
    let busy = host.busy;
    let runtime_label = host.runtime_label;
    let error = host.error;
    let notice = host.notice;
    let agents = host.agents;
    let gateway = host.gateway;
    let providers = host.providers;
    let routes = host.routes;
    let mcp_servers = host.mcp_servers;
    let skills = host.skills;
    let prompts = host.prompts;
    let item_feedback = host.item_feedback;

    // Local UI state for search, filters, active detail/editor sheet, and delete confirm.
    let search_query = signal(String::new());
    let agent_filter = signal(AgentFilterMode::All);
    let active_sheet = signal(ActiveSheet::None);
    let confirm_delete_id = signal(None::<String>);
    let skill_content_expanded = signal(false);
    let prompt_title = signal(String::new());
    let prompt_body = signal(String::new());
    let prompt_enabled = signal(true);
    let prompt_preview_mode = signal(false);

    let last_tab = stored(active_tab.get_untracked());
    effect(move || {
        let current = active_tab.get();
        if last_tab.replace(current) != current {
            search_query.set(String::new());
            confirm_delete_id.set(None);
            skill_content_expanded.set(false);
            active_sheet.set(ActiveSheet::None);
        }
    });

    let open_prompt_editor: OpenPromptEditor = Rc::new(move |existing| {
        confirm_delete_id.set(None);
        if let Some(p) = existing {
            prompt_title.set(p.display_name.clone());
            prompt_body.set(p.body.clone());
            prompt_enabled.set(p.enabled);
            prompt_preview_mode.set(!p.body.trim().is_empty());
            active_sheet.set(ActiveSheet::Prompt {
                id: Some(p.id.clone()),
            });
        } else {
            prompt_title.set(String::new());
            prompt_body.set(String::new());
            prompt_enabled.set(true);
            prompt_preview_mode.set(false);
            active_sheet.set(ActiveSheet::Prompt { id: None });
        }
    });

    let on_close = host.on_close.clone();
    let on_select_tab = host.on_select_tab.clone();
    let on_refresh = host.on_refresh.clone();
    let on_clear_error = host.on_clear_error.clone();
    let on_clear_notice = host.on_clear_notice.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .bg(theme::block_page)
        .pt_safe_area()
        .px_safe_area()
        .pb_keyboard_plus(px(theme::SPACING_SM))
        .test_id("management-page")
        // Header bar
        .child(
            view()
                .flex_shrink_0()
                .min_h(px(theme::HEADER_HEIGHT))
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    surface::round_button(
                        icon!("chevron-left"),
                        copy::text("Back", "返回", "返回"),
                        move || {
                            dismiss_keyboard();
                            if !matches!(active_sheet.get_untracked(), ActiveSheet::None) {
                                active_sheet.set(ActiveSheet::None);
                                confirm_delete_id.set(None);
                                skill_content_expanded.set(false);
                            } else {
                                on_close();
                            }
                        },
                    )
                    .test_id("management-back-button"),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(copy::text("Config Center", "配置中心", "配置中心"))
                                .truncate()
                                .text_size(px(theme::font_heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                let host_name = runtime_label.get();
                                let gw = gateway.get();
                                let mut parts = Vec::new();
                                if let Some(name) = host_name
                                    && !name.is_empty()
                                {
                                    parts.push(name.to_string());
                                }
                                if gw.running {
                                    if let Some(port) = gw.port {
                                        parts.push(format!(
                                            "{} :{port}",
                                            copy::text("Gateway", "网关", "閘道")
                                        ));
                                    } else {
                                        parts.push(
                                            copy::text("Gateway on", "网关运行中", "閘道執行中")
                                                .to_string(),
                                        );
                                    }
                                }
                                if parts.is_empty() {
                                    active_tab.get().label().to_string()
                                } else {
                                    parts.join(" · ")
                                }
                            })
                            .truncate()
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted),
                        ),
                )
                .child(
                    surface::round_button(
                        icon!("refresh"),
                        copy::text("Refresh", "刷新", "重新整理"),
                        move || on_refresh(),
                    )
                    .disabled(move || loading.get())
                    .test_id("management-refresh-button"),
                ),
        )
        // Recessed 5-tab pill strip matching desktop NSH Config Center aesthetic
        .child(
            scroll()
                .horizontal()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .p(px(3.0))
                        .rounded(px(12.0))
                        .bg(theme::fill)
                        .children(ManagementTabView::ALL.into_iter().map({
                            let on_select_tab = on_select_tab.clone();
                            move |tab| {
                                let on_select_tab = on_select_tab.clone();
                                let selected = move || active_tab.get() == tab;
                                let count = move || match tab {
                                    ManagementTabView::Agents => {
                                        agents.with(|v| v.iter().filter(|a| a.enabled).count())
                                    }
                                    ManagementTabView::Providers => {
                                        providers.with(Vec::len) + routes.with(Vec::len)
                                    }
                                    ManagementTabView::Mcp => mcp_servers.with(Vec::len),
                                    ManagementTabView::Skills => skills.with(Vec::len),
                                    ManagementTabView::Prompts => prompts.with(Vec::len),
                                };
                                let gw_dot = move || {
                                    tab == ManagementTabView::Providers
                                        && gateway.with(|g| g.running)
                                };
                                button()
                                    .test_id(match tab {
                                        ManagementTabView::Agents => "management-tab-agents",
                                        ManagementTabView::Providers => "management-tab-providers",
                                        ManagementTabView::Mcp => "management-tab-mcp",
                                        ManagementTabView::Skills => "management-tab-skills",
                                        ManagementTabView::Prompts => "management-tab-prompts",
                                    })
                                    .h(px(32.0))
                                    .px(px(11.0))
                                    .rounded(px(9.0))
                                    .flex_shrink_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .bg(move || {
                                        if selected() {
                                            theme::block_surface()
                                        } else {
                                            clear_bg()
                                        }
                                    })
                                    .active(|s| s.opacity(0.75))
                                    .on_press(move || {
                                        dismiss_keyboard();
                                        on_select_tab(tab);
                                    })
                                    .child(
                                        svg(tab.icon()).size(px(13.5)).flex_shrink_0().text_color(
                                            move || {
                                                if selected() {
                                                    theme::foreground()
                                                } else {
                                                    theme::text_muted()
                                                }
                                            },
                                        ),
                                    )
                                    .child(
                                        text(tab.label())
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                if selected() {
                                                    theme::foreground()
                                                } else {
                                                    theme::text_secondary()
                                                }
                                            }),
                                    )
                                    .child(when(gw_dot, move || {
                                        view()
                                            .size(px(5.5))
                                            .rounded_full()
                                            .bg(theme::accent_success)
                                    }))
                                    .child(when(
                                        move || count() > 0,
                                        move || {
                                            view()
                                                .px(px(5.0))
                                                .h(px(16.0))
                                                .rounded_full()
                                                .items_center()
                                                .justify_center()
                                                .bg(move || {
                                                    if selected() {
                                                        theme::fill()
                                                    } else {
                                                        theme::block_inset()
                                                    }
                                                })
                                                .child(
                                                    text(move || count().to_string())
                                                        .text_size(px(10.5))
                                                        .tabular_nums()
                                                        .text_color(move || {
                                                            if selected() {
                                                                theme::foreground()
                                                            } else {
                                                                theme::text_muted()
                                                            }
                                                        }),
                                                )
                                        },
                                    ))
                            }
                        })),
                ),
        )
        // Main scrollable section content
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .flex_col()
                    .px(px(theme::SPACING_MD))
                    .pb_safe_area_plus(px(theme::SPACING_XL))
                    .child(
                        layout::centered_column(layout::WIDE_CONTENT_MAX_WIDTH)
                            .gap(px(12.0))
                            .child(when(move || error.with(Option::is_some), {
                                let on_clear_error = on_clear_error.clone();
                                move || {
                                    status_banner(
                                        move || error.get().unwrap_or_default(),
                                        ManagementTone::Danger,
                                        on_clear_error.clone(),
                                    )
                                }
                            }))
                            .child(when(move || notice.with(Option::is_some), {
                                let on_clear_notice = on_clear_notice.clone();
                                move || {
                                    status_banner(
                                        move || notice.get().unwrap_or_default(),
                                        ManagementTone::Success,
                                        on_clear_notice.clone(),
                                    )
                                }
                            }))
                            .child(dynamic({
                                let host = host.clone();
                                let open_prompt_editor = open_prompt_editor.clone();
                                move || match active_tab.get() {
                                    ManagementTabView::Agents => render_agents_tab(
                                        &host,
                                        search_query,
                                        agent_filter,
                                        active_sheet,
                                    )
                                    .into_element(),
                                    ManagementTabView::Providers => {
                                        render_providers_tab(&host, active_sheet).into_element()
                                    }
                                    ManagementTabView::Mcp => render_mcp_tab(
                                        &host,
                                        search_query,
                                        active_sheet,
                                        confirm_delete_id,
                                    )
                                    .into_element(),
                                    ManagementTabView::Skills => render_skills_tab(
                                        &host,
                                        search_query,
                                        active_sheet,
                                        confirm_delete_id,
                                        skill_content_expanded,
                                    )
                                    .into_element(),
                                    ManagementTabView::Prompts => render_prompts_tab(
                                        &host,
                                        search_query,
                                        open_prompt_editor.clone(),
                                    )
                                    .into_element(),
                                }
                            })),
                    ),
            ),
        )
        // Detail & Editor Bottom Sheets
        .child(detail_sheet(
            host,
            active_sheet,
            confirm_delete_id,
            skill_content_expanded,
            prompt_title,
            prompt_body,
            prompt_enabled,
            prompt_preview_mode,
            item_feedback,
            busy,
        ))
}

/// Borderless tonal card matching desktop `vibex-management-ui`.
fn tonal_card() -> View {
    view()
        .w_full()
        .flex_col()
        .rounded(px(theme::RADIUS_GROUP))
        .bg(theme::block_surface)
        .overflow_hidden()
}

fn card_row_divider() -> View {
    view()
        .h(px(1.0))
        .flex_shrink_0()
        .ml(px(62.0))
        .mr(px(14.0))
        .bg(theme::hairline)
}

fn clear_bg() -> Hsla {
    rgba(0x00000000).into()
}

// ---------------------------------------------------------------------------
// Section 1: Agents (clean list — NO Agent descriptions!)
// ---------------------------------------------------------------------------

fn render_agents_tab(
    host: &ManagementHost,
    search_query: Signal<String>,
    filter_mode: Signal<AgentFilterMode>,
    active_sheet: Signal<ActiveSheet>,
) -> impl IntoElement {
    let items = host.agents.get();
    let is_loading = host.loading.get();
    let busy = host.busy;
    let on_toggle_agent = host.on_toggle_agent.clone();

    if items.is_empty() && is_loading {
        return loading_cards().into_element();
    }

    let update_count = items.iter().filter(|a| a.has_update).count();
    let query = search_query.get().trim().to_ascii_lowercase();
    let mode = filter_mode.get();

    let filtered: Vec<AgentItemView> = items
        .into_iter()
        .filter(|a| {
            let matches_query = query.is_empty()
                || a.label.to_ascii_lowercase().contains(&query)
                || a.id.to_ascii_lowercase().contains(&query);
            if !matches_query {
                return false;
            }
            match mode {
                AgentFilterMode::All => true,
                AgentFilterMode::Enabled => a.added && a.enabled,
                AgentFilterMode::Updates => a.has_update,
            }
        })
        .collect();

    let (enabled_items, other_items): (Vec<_>, Vec<_>) =
        filtered.into_iter().partition(|a| a.added && a.enabled);

    let mut col = view().w_full().flex_col().gap(px(12.0)).child(
        view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(search_pill(
                search_query,
                copy::text("Search Agents", "搜索 Agent", "搜尋 Agent"),
            ))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(filter_chip(
                        copy::text("All", "全部", "全部"),
                        mode == AgentFilterMode::All,
                        move || filter_mode.set(AgentFilterMode::All),
                    ))
                    .child(filter_chip(
                        copy::text("Enabled", "已启用", "已啟用"),
                        mode == AgentFilterMode::Enabled,
                        move || filter_mode.set(AgentFilterMode::Enabled),
                    ))
                    .children((update_count > 0).then(|| {
                        filter_chip_string(
                            copy::fill(
                                "Updates ({n})",
                                "有更新 ({n})",
                                "有更新 ({n})",
                                &[("n", update_count.to_string())],
                            ),
                            mode == AgentFilterMode::Updates,
                            move || filter_mode.set(AgentFilterMode::Updates),
                        )
                    })),
            ),
    );

    if enabled_items.is_empty() && other_items.is_empty() {
        col = col.child(empty_section_card(
            icon!("bot"),
            copy::text("No matching Agents", "没有匹配的 Agent", "沒有符合的 Agent"),
        ));
    } else {
        if !enabled_items.is_empty() {
            col = col
                .child(surface::group_label(copy::text(
                    "Enabled",
                    "已启用",
                    "已啟用",
                )))
                .child(agent_group_card(
                    enabled_items,
                    busy,
                    active_sheet,
                    on_toggle_agent.clone(),
                ));
        }
        if !other_items.is_empty() {
            col = col
                .child(surface::group_label(copy::text(
                    "Available",
                    "其他可用",
                    "其他可用",
                )))
                .child(agent_group_card(
                    other_items,
                    busy,
                    active_sheet,
                    on_toggle_agent,
                ));
        }
    }

    col = col.child(mobile_trim_note(copy::text(
        "Custom CLI commands, terminal OAuth login, and uninstall options are managed on Desktop.",
        "自定义 CLI 命令、终端 OAuth 登录与卸载操作请在桌面端配置中心完成。",
        "自訂 CLI 指令、終端 OAuth 登入與移除操作請在桌面端配置中心完成。",
    )));

    col.into_element()
}

fn agent_group_card(
    items: Vec<AgentItemView>,
    busy: Signal<bool>,
    active_sheet: Signal<ActiveSheet>,
    on_toggle_agent: ToggleAction,
) -> impl IntoElement {
    let mut card = tonal_card();
    for (idx, item) in items.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(card_row_divider());
        }
        let id_for_detail = item.id.clone();
        let id_for_toggle = item.id.clone();
        let next_enabled = !item.enabled;
        let can_quick_toggle = item.added || item.installed;
        let on_toggle = on_toggle_agent.clone();

        // Keep Agent rows strictly scannable: only structured origin/version
        // metadata (never verbose descriptions).
        let mut meta_parts = Vec::new();
        if !item.origin_summary.is_empty() {
            meta_parts.push(item.origin_summary.clone());
        }
        if let Some(ver) = item.installed_version.as_deref()
            && !ver.is_empty()
        {
            meta_parts.push(format!("v{ver}"));
        }
        if item.has_update
            && let Some(avail) = item.available_version.as_deref()
        {
            meta_parts.push(format!("→ v{avail}"));
        }
        let meta_line = meta_parts.join(" · ");

        card = card.child(
            view()
                .w_full()
                .min_h(px(60.0))
                .px(px(14.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    button()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .active(|s| s.opacity(0.7))
                        .on_press(move || {
                            dismiss_keyboard();
                            active_sheet.set(ActiveSheet::Agent(id_for_detail.clone()));
                        })
                        .child(
                            view()
                                .size(px(36.0))
                                .flex_shrink_0()
                                .rounded(px(10.0))
                                .bg(theme::block_inset)
                                .items_center()
                                .justify_center()
                                .child(agent_brand_icon(&item.id, 20.0)),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            text(item.label.clone())
                                                .flex_shrink(1.0)
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        )
                                        .child(status_pill(
                                            item.status_label.clone(),
                                            item.status_tone,
                                        )),
                                )
                                .children((!meta_line.is_empty()).then(|| {
                                    text(meta_line)
                                        .truncate()
                                        .text_size(px(11.5))
                                        .tabular_nums()
                                        .text_color(theme::text_muted)
                                })),
                        ),
                )
                .child(if can_quick_toggle {
                    inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_for_toggle.clone(), next_enabled);
                        },
                    )
                    .into_element()
                } else {
                    surface::chevron().into_element()
                }),
        );
    }
    card
}

// ---------------------------------------------------------------------------
// Section 2: Providers & Model Gateway
// ---------------------------------------------------------------------------

fn render_providers_tab(
    host: &ManagementHost,
    active_sheet: Signal<ActiveSheet>,
) -> impl IntoElement {
    let gw = host.gateway.get();
    let provider_items = host.providers.get();
    let route_items = host.routes.get();
    let is_loading = host.loading.get();
    let busy = host.busy;
    let on_toggle_gateway = host.on_toggle_gateway.clone();

    if provider_items.is_empty() && route_items.is_empty() && !gw.available && is_loading {
        return loading_cards().into_element();
    }

    let mut col = view().w_full().flex_col().gap(px(12.0));

    // 1. Hero Model Gateway Card with 3-column live telemetry
    if gw.available {
        let next_gw_enabled = !gw.enabled;
        let gw_color = gw.status_tone.color();
        let port_line = match gw.port {
            Some(port) if gw.running => format!("127.0.0.1:{port}"),
            _ => copy::text(
                "Local host routing listener",
                "宿主机本地模型网关",
                "主機端本機模型閘道",
            )
            .to_string(),
        };

        let keys_tone = if gw.invalid_keys > 0 {
            ManagementTone::Danger
        } else if gw.cooling_keys > 0 {
            ManagementTone::Warning
        } else {
            ManagementTone::Success
        };

        let mut gw_card = tonal_card()
            .p(px(14.0))
            .gap(px(12.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(tinted_icon_tile(icon!("zap"), gw_color))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(copy::text("Model Gateway", "模型网关", "模型閘道"))
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::foreground),
                                    )
                                    .child(status_pill(gw.status_label.clone(), gw.status_tone)),
                            )
                            .child(
                                text(port_line)
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .tabular_nums()
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(inline_switch(
                        gw.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle_gateway(next_gw_enabled);
                        },
                    )),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(8.0))
                    .child(mini_stat_well(
                        copy::text("Routes", "路由组", "路由組"),
                        gw.route_count.to_string(),
                        ManagementTone::Accent,
                    ))
                    .child(mini_stat_well(
                        copy::text("Models", "模型", "模型"),
                        gw.model_count.to_string(),
                        ManagementTone::Neutral,
                    ))
                    .child(mini_stat_well(
                        copy::text("Ready keys", "就绪密钥", "就緒金鑰"),
                        if gw.cooling_keys > 0 || gw.invalid_keys > 0 {
                            format!(
                                "{}/{}",
                                gw.ready_keys,
                                gw.ready_keys + gw.cooling_keys + gw.invalid_keys
                            )
                        } else {
                            gw.ready_keys.to_string()
                        },
                        keys_tone,
                    )),
            );

        if let Some(note) = gw.notice
            && !note.is_empty()
        {
            gw_card = gw_card.child(
                text(note)
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::accent_yellow),
            );
        }

        col = col.child(gw_card);
    }

    // 2. Model Route Groups
    if !route_items.is_empty() {
        let mut route_card = tonal_card();
        for (idx, route) in route_items.into_iter().enumerate() {
            if idx > 0 {
                route_card = route_card.child(card_row_divider());
            }
            let rid = route.id.clone();
            let member_count = route.members.len();
            let active_members = route.members.iter().filter(|m| m.enabled).count();
            let mut sub_parts = vec![copy::fill(
                "{active}/{total} members",
                "{active}/{total} 成员",
                "{active}/{total} 成員",
                &[
                    ("active", active_members.to_string()),
                    ("total", member_count.to_string()),
                ],
            )];
            if let Some(model_id) = route.agent_model_id.as_deref()
                && !model_id.is_empty()
            {
                sub_parts.push(model_id.to_string());
            }
            route_card = route_card.child(
                button()
                    .w_full()
                    .min_h(px(60.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .active(|s| s.bg(theme::row_pressed_bg()))
                    .on_press(move || active_sheet.set(ActiveSheet::Route(rid.clone())))
                    .child(tinted_icon_tile(icon!("layers"), theme::accent_purple()))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(route.display_name)
                                            .flex_shrink(1.0)
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                    )
                                    .child(status_pill(
                                        route.strategy_label,
                                        ManagementTone::Accent,
                                    )),
                            )
                            .child(
                                text(sub_parts.join(" · "))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(surface::chevron()),
            );
        }
        col = col
            .child(surface::group_label(copy::text(
                "Route Groups",
                "模型路由组",
                "模型路由組",
            )))
            .child(route_card);
    }

    // 3. Shared Model Providers
    col = col.child(surface::group_label(copy::text(
        "Model Providers",
        "模型供应商",
        "模型供應商",
    )));

    if provider_items.is_empty() {
        col = col.child(empty_section_card(
            icon!("server"),
            copy::text(
                "No model providers configured",
                "暂未配置模型供应商",
                "尚未配置模型供應商",
            ),
        ));
    } else {
        let mut prov_card = tonal_card();
        for (idx, item) in provider_items.into_iter().enumerate() {
            if idx > 0 {
                prov_card = prov_card.child(card_row_divider());
            }
            let pid = item.id.clone();
            let mut sub_parts = vec![
                copy::fill(
                    "{n} models",
                    "{n} 模型",
                    "{n} 模型",
                    &[("n", item.model_count.to_string())],
                ),
                copy::fill(
                    "{n} keys",
                    "{n} 密钥",
                    "{n} 金鑰",
                    &[("n", item.credential_count.to_string())],
                ),
            ];
            if let Some(default_model) = item.default_model_id.as_deref()
                && !default_model.is_empty()
            {
                sub_parts.push(default_model.to_string());
            }
            prov_card = prov_card.child(
                button()
                    .w_full()
                    .min_h(px(60.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .active(|s| s.bg(theme::row_pressed_bg()))
                    .on_press(move || active_sheet.set(ActiveSheet::Provider(pid.clone())))
                    .child(
                        view()
                            .size(px(36.0))
                            .flex_shrink_0()
                            .rounded(px(10.0))
                            .bg(theme::block_inset)
                            .items_center()
                            .justify_center()
                            .child(provider_brand_icon(
                                &item.display_name,
                                item.vendor_hint.as_deref(),
                                item.default_model_id.as_deref(),
                                19.0,
                            )),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(item.display_name)
                                            .flex_shrink(1.0)
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                    )
                                    .child(status_pill(item.status_label, item.status_tone)),
                            )
                            .child(
                                text(sub_parts.join(" · "))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(surface::chevron()),
            );
        }
        col = col.child(prov_card);
    }

    col = col.child(mobile_trim_note(copy::text(
        "Creating providers, editing API keys, proxies, and route rules is available on Desktop.",
        "新建供应商、编辑 API 密钥、代理与高级路由规则请在桌面端配置中心操作。",
        "新增供應商、編輯 API 金鑰、代理與進階路由規則請在桌面端配置中心操作。",
    )));

    col.into_element()
}

// ---------------------------------------------------------------------------
// Section 3: MCP Servers
// ---------------------------------------------------------------------------

fn render_mcp_tab(
    host: &ManagementHost,
    search_query: Signal<String>,
    active_sheet: Signal<ActiveSheet>,
    confirm_delete_id: Signal<Option<String>>,
) -> impl IntoElement {
    let items = host.mcp_servers.get();
    let is_loading = host.loading.get();
    let busy = host.busy;
    let on_toggle_mcp = host.on_toggle_mcp.clone();

    if items.is_empty() && is_loading {
        return loading_cards().into_element();
    }

    let query = search_query.get().trim().to_ascii_lowercase();
    let filtered: Vec<McpServerItemView> = items
        .into_iter()
        .filter(|m| {
            query.is_empty()
                || m.display_name.to_ascii_lowercase().contains(&query)
                || m.endpoint_summary.to_ascii_lowercase().contains(&query)
                || m.description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(&query))
        })
        .collect();

    let mut col = view().w_full().flex_col().gap(px(12.0)).child(search_pill(
        search_query,
        copy::text("Search MCP servers", "搜索 MCP 服务", "搜尋 MCP 服務"),
    ));

    if filtered.is_empty() {
        col = col.child(empty_section_card(
            icon!("plug-zap"),
            copy::text("No MCP servers", "暂无 MCP 服务", "暫無 MCP 服務"),
        ));
    } else {
        let mut card = tonal_card();
        for (idx, item) in filtered.into_iter().enumerate() {
            if idx > 0 {
                card = card.child(card_row_divider());
            }
            let id_detail = item.id.clone();
            let id_toggle = item.id.clone();
            let next_enabled = !item.enabled;
            let on_toggle = on_toggle_mcp.clone();

            let mut sub_parts = vec![item.scope_label.clone()];
            if item.enabled_agent_count > 0 {
                sub_parts.push(format!("{} Agent", item.enabled_agent_count));
            }
            if !item.endpoint_summary.is_empty() {
                sub_parts.push(item.endpoint_summary.clone());
            }

            card = card.child(
                view()
                    .w_full()
                    .min_h(px(60.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        button()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .active(|s| s.opacity(0.7))
                            .on_press(move || {
                                dismiss_keyboard();
                                confirm_delete_id.set(None);
                                active_sheet.set(ActiveSheet::Mcp(id_detail.clone()));
                            })
                            .child(resource_icon_tile(
                                item.icon_uri.as_deref(),
                                item.icon_svg.as_deref(),
                                icon!("plug-zap"),
                                theme::accent_blue(),
                            ))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                text(item.display_name)
                                                    .flex_shrink(1.0)
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .text_size(px(theme::font_detail()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(status_pill(
                                                item.transport_label,
                                                ManagementTone::Accent,
                                            )),
                                    )
                                    .child(
                                        text(sub_parts.join(" · "))
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted),
                                    ),
                            ),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            );
        }
        col = col.child(card);
    }

    col = col.child(mobile_trim_note(copy::text(
        "Adding custom MCP servers, editing stdio/HTTP headers, and marketplace installs are available on Desktop.",
        "新增 MCP 服务、编辑环境变量/请求头与市场安装请在桌面端配置中心操作。",
        "新增 MCP 服務、編輯環境變數/請求標頭與市集安裝請在桌面端配置中心操作。",
    )));

    col.into_element()
}

// ---------------------------------------------------------------------------
// Section 4: Skills
// ---------------------------------------------------------------------------

fn render_skills_tab(
    host: &ManagementHost,
    search_query: Signal<String>,
    active_sheet: Signal<ActiveSheet>,
    confirm_delete_id: Signal<Option<String>>,
    skill_content_expanded: Signal<bool>,
) -> impl IntoElement {
    let items = host.skills.get();
    let is_loading = host.loading.get();
    let busy = host.busy;
    let on_toggle_skill = host.on_toggle_skill.clone();

    if items.is_empty() && is_loading {
        return loading_cards().into_element();
    }

    let query = search_query.get().trim().to_ascii_lowercase();
    let filtered: Vec<SkillItemView> = items
        .into_iter()
        .filter(|s| {
            query.is_empty()
                || s.display_name.to_ascii_lowercase().contains(&query)
                || s.description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(&query))
        })
        .collect();

    let mut col = view().w_full().flex_col().gap(px(12.0)).child(search_pill(
        search_query,
        copy::text("Search Skills", "搜索 Skills", "搜尋 Skills"),
    ));

    if filtered.is_empty() {
        col = col.child(empty_section_card(
            icon!("sparkles"),
            copy::text(
                "No Skills installed",
                "暂无已安装的 Skill",
                "暫無已安裝的 Skill",
            ),
        ));
    } else {
        let mut card = tonal_card();
        for (idx, item) in filtered.into_iter().enumerate() {
            if idx > 0 {
                card = card.child(card_row_divider());
            }
            let id_detail = item.id.clone();
            let id_toggle = item.id.clone();
            let next_enabled = !item.enabled;
            let on_toggle = on_toggle_skill.clone();

            let mut sub_parts = Vec::new();
            if item.enabled_agent_count > 0 {
                sub_parts.push(format!("{} Agent", item.enabled_agent_count));
            }
            if let Some(desc) = item.description.as_deref()
                && !desc.trim().is_empty()
            {
                sub_parts.push(desc.trim().to_string());
            }

            card = card.child(
                view()
                    .w_full()
                    .min_h(px(60.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        button()
                            .test_id(&format!("management-skill-row-{}", item.id))
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .active(|s| s.opacity(0.7))
                            .on_press(move || {
                                dismiss_keyboard();
                                confirm_delete_id.set(None);
                                skill_content_expanded.set(false);
                                active_sheet.set(ActiveSheet::Skill(id_detail.clone()));
                            })
                            .child(resource_icon_tile(
                                item.icon_uri.as_deref(),
                                item.icon_svg.as_deref(),
                                icon!("sparkles"),
                                theme::accent_purple(),
                            ))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                text(item.display_name)
                                                    .flex_shrink(1.0)
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .text_size(px(theme::font_detail()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(status_pill(
                                                item.source_label,
                                                ManagementTone::Neutral,
                                            )),
                                    )
                                    .children((!sub_parts.is_empty()).then(|| {
                                        text(sub_parts.join(" · "))
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted)
                                    })),
                            ),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            );
        }
        col = col.child(card);
    }

    col = col.child(mobile_trim_note(copy::text(
        "Creating Skills, local folder imports, and Skill market browsing are available on Desktop.",
        "新建 Skill、导入本地目录与市场安装请在桌面端配置中心操作。",
        "新增 Skill、匯入本機目錄與市集安裝請在桌面端配置中心操作。",
    )));

    col.into_element()
}

// ---------------------------------------------------------------------------
// Section 5: Prompts
// ---------------------------------------------------------------------------

fn render_prompts_tab(
    host: &ManagementHost,
    search_query: Signal<String>,
    open_prompt_editor: OpenPromptEditor,
) -> impl IntoElement {
    let items = host.prompts.get();
    let is_loading = host.loading.get();
    let busy = host.busy;
    let on_toggle_prompt = host.on_toggle_prompt.clone();

    if items.is_empty() && is_loading {
        return loading_cards().into_element();
    }

    let query = search_query.get().trim().to_ascii_lowercase();
    let filtered: Vec<PromptItemView> = items
        .into_iter()
        .filter(|p| {
            query.is_empty()
                || p.display_name.to_ascii_lowercase().contains(&query)
                || p.body.to_ascii_lowercase().contains(&query)
        })
        .collect();

    let open_new = open_prompt_editor.clone();
    let mut col = view().w_full().flex_col().gap(px(12.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(view().flex_1().min_w(px(0.0)).child(search_pill(
                search_query,
                copy::text("Search Prompts", "搜索提示词", "搜尋提示詞"),
            )))
            .child(
                button()
                    .test_id("management-new-prompt-button")
                    .h(px(40.0))
                    .px(px(14.0))
                    .rounded(px(theme::RADIUS_BUTTON))
                    .bg(theme::action_primary)
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .active(|s| s.opacity(0.75))
                    .on_press(move || {
                        dismiss_keyboard();
                        open_new(None);
                    })
                    .child(
                        svg(icon!("plus"))
                            .size(px(15.0))
                            .text_color(theme::action_primary_label),
                    )
                    .child(
                        text(copy::text("New", "新建", "新增"))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::action_primary_label),
                    ),
            ),
    );

    if filtered.is_empty() {
        col = col.child(empty_section_card(
            icon!("file-text"),
            copy::text("No reusable Prompts", "暂无常用提示词", "暫無常用提示詞"),
        ));
    } else {
        let mut card = tonal_card();
        for (idx, item) in filtered.into_iter().enumerate() {
            if idx > 0 {
                card = card.child(card_row_divider());
            }
            let open_edit = open_prompt_editor.clone();
            let item_clone = item.clone();
            let id_toggle = item.id.clone();
            let next_enabled = !item.enabled;
            let on_toggle = on_toggle_prompt.clone();

            card = card.child(
                view()
                    .w_full()
                    .min_h(px(60.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        button()
                            .test_id(&format!("management-prompt-row-{}", item.id))
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .active(|s| s.opacity(0.7))
                            .on_press(move || {
                                dismiss_keyboard();
                                open_edit(Some(&item_clone));
                            })
                            .child(tinted_icon_tile(icon!("file-text"), theme::accent_cyan()))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        text(item.display_name)
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                    )
                                    .child(
                                        text(item.preview)
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted),
                                    ),
                            ),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            );
        }
        col = col.child(card);
    }

    col.into_element()
}

// ---------------------------------------------------------------------------
// Detail & Editor Bottom Sheets
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn detail_sheet(
    host: ManagementHost,
    active_sheet: Signal<ActiveSheet>,
    confirm_delete_id: Signal<Option<String>>,
    skill_content_expanded: Signal<bool>,
    prompt_title: Signal<String>,
    prompt_body: Signal<String>,
    prompt_enabled: Signal<bool>,
    prompt_preview_mode: Signal<bool>,
    item_feedback: Signal<Option<ItemFeedbackView>>,
    busy: Signal<bool>,
) -> impl IntoElement {
    bottom_sheet(
        move || !matches!(active_sheet.get(), ActiveSheet::None),
        move || {
            dismiss_keyboard();
            active_sheet.set(ActiveSheet::None);
            confirm_delete_id.set(None);
            skill_content_expanded.set(false);
        },
        dynamic(move || match active_sheet.get() {
            ActiveSheet::None => view().into_element(),
            ActiveSheet::Agent(id) => {
                render_agent_detail_sheet(&host, &id, active_sheet, busy).into_element()
            }
            ActiveSheet::Provider(id) => {
                render_provider_detail_sheet(&host, &id, active_sheet, item_feedback, busy)
                    .into_element()
            }
            ActiveSheet::Route(id) => {
                render_route_detail_sheet(&host, &id, active_sheet).into_element()
            }
            ActiveSheet::Mcp(id) => render_mcp_detail_sheet(
                &host,
                &id,
                active_sheet,
                confirm_delete_id,
                item_feedback,
                busy,
            )
            .into_element(),
            ActiveSheet::Skill(id) => render_skill_detail_sheet(
                &host,
                &id,
                active_sheet,
                confirm_delete_id,
                skill_content_expanded,
                item_feedback,
                busy,
            )
            .into_element(),
            ActiveSheet::Prompt { id } => render_prompt_editor_sheet(
                &host,
                id,
                active_sheet,
                confirm_delete_id,
                prompt_title,
                prompt_body,
                prompt_enabled,
                prompt_preview_mode,
                busy,
            )
            .into_element(),
        }),
    )
}

fn render_agent_detail_sheet(
    host: &ManagementHost,
    agent_id: &str,
    active_sheet: Signal<ActiveSheet>,
    busy: Signal<bool>,
) -> impl IntoElement {
    let Some(item) = host
        .agents
        .with(|list| list.iter().find(|a| a.id == agent_id).cloned())
    else {
        return view().into_element();
    };

    let on_toggle = host.on_toggle_agent.clone();
    let on_refresh = host.on_refresh_agent.clone();
    let on_check = host.on_check_agent_update.clone();
    let on_install = host.on_install_agent.clone();

    let id_toggle = item.id.clone();
    let id_refresh = item.id.clone();
    let id_check = item.id.clone();
    let id_install = item.id.clone();
    let next_enabled = !item.enabled;

    let mut body = sheet_body()
        // Clean structured metadata card (no description prose)
        .child(
            tonal_card()
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .size(px(40.0))
                                .rounded(px(12.0))
                                .bg(theme::block_inset)
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(agent_brand_icon(&item.id, 22.0)),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(item.label.clone())
                                        .truncate()
                                        .text_size(px(theme::font_body()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .children((!item.origin_summary.is_empty()).then(|| {
                                    text(item.origin_summary.clone())
                                        .truncate()
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted)
                                })),
                        )
                        .child(status_pill(item.status_label.clone(), item.status_tone)),
                )
                .children(item.installed_version.clone().map(|ver| {
                    kv_line(
                        copy::text("Installed version", "已安装版本", "已安裝版本"),
                        format!("v{ver}"),
                    )
                }))
                .children(item.available_version.clone().map(|ver| {
                    kv_line(
                        copy::text("Available version", "可更新版本", "可更新版本"),
                        format!("v{ver}"),
                    )
                }))
                .children(item.last_error.clone().map(|err| {
                    text(err)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::accent_red)
                })),
        )
        // Enable toggle card
        .child(
            tonal_card().child(
                view()
                    .w_full()
                    .min_h(px(54.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(copy::text("Enable Agent", "启用该 Agent", "啟用此 Agent"))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            ),
        );

    let mut actions = view().w_full().flex_row().gap(px(theme::SPACING_SM));
    if item.can_install_managed {
        let install_label = if item.has_update {
            copy::text("Update", "立即更新", "立即更新")
        } else if !item.installed {
            copy::text("Install", "安装", "安裝")
        } else {
            copy::text("Reinstall", "重新安装", "重新安裝")
        };
        actions = actions.child(
            action::solid(install_label, move || on_install(id_install.clone()))
                .disabled(move || busy.get() || item.install_busy)
                .flex_1(),
        );
    }
    if item.managed {
        actions = actions.child(
            action::tonal(
                copy::text("Check update", "检查更新", "檢查更新"),
                move || on_check(id_check.clone()),
            )
            .disabled(move || busy.get())
            .flex_1(),
        );
    }
    actions = actions.child(
        action::tonal(
            copy::text("Refresh", "刷新状态", "重新整理"),
            move || on_refresh(id_refresh.clone()),
        )
        .disabled(move || busy.get())
        .flex_1(),
    );
    body = body.child(actions);

    if !item.models.is_empty() {
        let shown: Vec<String> = item.models.iter().take(12).cloned().collect();
        let extra = item.models.len().saturating_sub(shown.len());
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for m in shown {
            chips = chips.child(muted_tag(m));
        }
        if extra > 0 {
            chips = chips.child(muted_tag(format!("+{extra}")));
        }
        body = body.child(
            tonal_card()
                .p(px(14.0))
                .gap(px(8.0))
                .child(
                    text(copy::text("Known models", "可用模型", "可用模型"))
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted),
                )
                .child(chips),
        );
    }

    view()
        .w_full()
        .flex_col()
        .child(sheet_header(item.label, move || {
            active_sheet.set(ActiveSheet::None);
        }))
        .child(scroll().w_full().max_h(px(520.0)).child(body))
        .into_element()
}

fn render_provider_detail_sheet(
    host: &ManagementHost,
    provider_id: &str,
    active_sheet: Signal<ActiveSheet>,
    item_feedback: Signal<Option<ItemFeedbackView>>,
    busy: Signal<bool>,
) -> impl IntoElement {
    let Some(item) = host
        .providers
        .with(|list| list.iter().find(|p| p.id == provider_id).cloned())
    else {
        return view().into_element();
    };

    let on_toggle = host.on_toggle_provider.clone();
    let on_test = host.on_test_provider.clone();
    let id_toggle = item.id.clone();
    let id_test = item.id.clone();
    let next_enabled = !item.enabled;
    let fb = item_feedback.get().filter(|f| f.item_id == item.id);

    let mut body = sheet_body();

    if let Some(fb) = fb {
        body = body.child(inline_feedback_banner(fb.message, fb.tone));
    }

    body = body
        .child(
            tonal_card().child(
                view()
                    .w_full()
                    .min_h(px(54.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(copy::text("Enable Provider", "启用供应商", "啟用供應商"))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            ),
        )
        .child(
            action::solid(
                copy::text("Test connection", "测试连接", "測試連線"),
                move || on_test(id_test.clone()),
            )
            .disabled(move || busy.get())
            .w_full(),
        );

    if !item.endpoints.is_empty() {
        let mut ep_card = tonal_card().p(px(14.0)).gap(px(6.0)).child(
            text(copy::text("Endpoints", "接口地址", "端點位址"))
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted),
        );
        for ep in item.endpoints {
            ep_card = ep_card.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        text(ep.url)
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::foreground),
                    )
                    .children(ep.protocol.map(|p| {
                        text(p)
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted)
                    })),
            );
        }
        body = body.child(ep_card);
    }

    if !item.credentials.is_empty() {
        let mut cred_card = tonal_card().p(px(14.0)).gap(px(8.0)).child(
            text(copy::text(
                "Credentials (masked)",
                "凭据（已脱敏）",
                "憑證（已遮罩）",
            ))
            .text_size(px(theme::font_hint()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::text_muted),
        );
        for cred in item.credentials {
            cred_card = cred_card.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                text(cred.display_name)
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                            )
                            .children((!cred.masked_hint.is_empty()).then(|| {
                                text(cred.masked_hint)
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::text_muted)
                            })),
                    )
                    .child(status_pill(cred.status_label, cred.status_tone)),
            );
        }
        body = body.child(cred_card);
    }

    if !item.models.is_empty() {
        let shown: Vec<String> = item.models.iter().take(16).cloned().collect();
        let extra = item.models.len().saturating_sub(shown.len());
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for m in shown {
            chips = chips.child(muted_tag(m));
        }
        if extra > 0 {
            chips = chips.child(muted_tag(format!("+{extra}")));
        }
        body = body.child(
            tonal_card()
                .p(px(14.0))
                .gap(px(8.0))
                .child(
                    text(copy::text("Configured models", "已配置模型", "已配置模型"))
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted),
                )
                .child(chips),
        );
    }

    view()
        .w_full()
        .flex_col()
        .child(sheet_header(item.display_name, move || {
            active_sheet.set(ActiveSheet::None);
        }))
        .child(scroll().w_full().max_h(px(540.0)).child(body))
        .into_element()
}

fn render_route_detail_sheet(
    host: &ManagementHost,
    route_id: &str,
    active_sheet: Signal<ActiveSheet>,
) -> impl IntoElement {
    let Some(route) = host
        .routes
        .with(|list| list.iter().find(|r| r.id == route_id).cloned())
    else {
        return view().into_element();
    };

    let mut body = sheet_body().child(
        tonal_card()
            .p(px(14.0))
            .gap(px(6.0))
            .child(kv_line(
                copy::text("Strategy", "调度策略", "排程策略"),
                route.strategy_label,
            ))
            .child(
                text(route.strategy_guidance)
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
            )
            .children(
                route
                    .agent_model_id
                    .map(|id| kv_line(copy::text("Model ID", "对外模型 ID", "對外模型 ID"), id)),
            )
            .children(
                route
                    .description
                    .filter(|desc| !desc.trim().is_empty())
                    .map(|desc| {
                        markdown::static_block(desc, theme::font_caption(), theme::text_secondary)
                    }),
            ),
    );

    if !route.members.is_empty() {
        let mut mem_card = tonal_card().p(px(14.0)).gap(px(10.0)).child(
            text(copy::text("Route members", "路由成员", "路由成員"))
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted),
        );
        for (i, m) in route.members.into_iter().enumerate() {
            mem_card = mem_card.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .bg(theme::block_inset)
                            .items_center()
                            .justify_center()
                            .child(
                                text(format!("{}", i + 1))
                                    .text_size(px(11.0))
                                    .tabular_nums()
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                text(m.model_id)
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(m.provider_name)
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(status_pill(
                        if m.enabled {
                            copy::text("Active", "启用", "啟用").to_string()
                        } else {
                            copy::text("Off", "停用", "停用").to_string()
                        },
                        if m.enabled {
                            ManagementTone::Success
                        } else {
                            ManagementTone::Neutral
                        },
                    )),
            );
        }
        body = body.child(mem_card);
    }

    view()
        .w_full()
        .flex_col()
        .child(sheet_header(route.display_name, move || {
            active_sheet.set(ActiveSheet::None);
        }))
        .child(scroll().w_full().max_h(px(500.0)).child(body))
        .into_element()
}

fn render_mcp_detail_sheet(
    host: &ManagementHost,
    mcp_id: &str,
    active_sheet: Signal<ActiveSheet>,
    confirm_delete_id: Signal<Option<String>>,
    item_feedback: Signal<Option<ItemFeedbackView>>,
    busy: Signal<bool>,
) -> impl IntoElement {
    let Some(item) = host
        .mcp_servers
        .with(|list| list.iter().find(|m| m.id == mcp_id).cloned())
    else {
        return view().into_element();
    };

    let on_toggle = host.on_toggle_mcp.clone();
    let on_toggle_agent = host.on_toggle_mcp_agent.clone();
    let on_validate = host.on_validate_mcp.clone();
    let on_delete = host.on_delete_mcp.clone();

    let id_toggle = item.id.clone();
    let id_validate = item.id.clone();
    let id_delete = item.id.clone();
    let next_enabled = !item.enabled;
    let fb = item_feedback.get().filter(|f| f.item_id == item.id);
    let armed_delete = confirm_delete_id.get().as_deref() == Some(item.id.as_str());

    let mut body = sheet_body();
    if let Some(fb) = fb {
        body = body.child(inline_feedback_banner(fb.message, fb.tone));
    }

    body = body
        .child(
            tonal_card()
                .p(px(14.0))
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(resource_icon_tile(
                            item.icon_uri.as_deref(),
                            item.icon_svg.as_deref(),
                            icon!("plug-zap"),
                            theme::accent_blue(),
                        ))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(item.display_name.clone())
                                        .truncate()
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(format!(
                                        "{} · {}",
                                        item.transport_label, item.scope_label
                                    ))
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::text_muted),
                                ),
                        ),
                )
                .children((!item.endpoint_summary.is_empty()).then(|| {
                    kv_line(
                        copy::text("Endpoint", "地址 / 命令", "端點 / 指令"),
                        item.endpoint_summary.clone(),
                    )
                }))
                .children(
                    item.description
                        .clone()
                        .filter(|desc| !desc.trim().is_empty())
                        .map(|desc| {
                            markdown::static_block(
                                desc,
                                theme::font_caption(),
                                theme::text_secondary,
                            )
                        }),
                ),
        )
        .child(
            tonal_card().child(
                view()
                    .w_full()
                    .min_h(px(54.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(copy::text("Enable MCP", "启用该 MCP", "啟用此 MCP"))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            ),
        );

    if !item.agent_matrix.is_empty() {
        body = body.child(agent_matrix_card(
            &item.id,
            item.agent_matrix,
            busy,
            on_toggle_agent,
        ));
    }

    body = body.child(
        view()
            .w_full()
            .flex_row()
            .gap(px(theme::SPACING_SM))
            .child(
                action::tonal(
                    copy::text("Validate", "验证配置", "驗證設定"),
                    move || on_validate(id_validate.clone()),
                )
                .disabled(move || busy.get())
                .flex_1(),
            )
            .child(
                action::tonal_danger(
                    if armed_delete {
                        copy::text("Confirm delete", "确认删除", "確認刪除")
                    } else {
                        copy::text("Delete", "删除", "刪除")
                    },
                    move || {
                        if armed_delete {
                            confirm_delete_id.set(None);
                            active_sheet.set(ActiveSheet::None);
                            on_delete(id_delete.clone());
                        } else {
                            confirm_delete_id.set(Some(id_delete.clone()));
                        }
                    },
                )
                .disabled(move || busy.get())
                .flex_1(),
            ),
    );

    view()
        .w_full()
        .flex_col()
        .child(sheet_header(item.display_name, move || {
            active_sheet.set(ActiveSheet::None);
            confirm_delete_id.set(None);
        }))
        .child(scroll().w_full().max_h(px(540.0)).child(body))
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_skill_detail_sheet(
    host: &ManagementHost,
    skill_id: &str,
    active_sheet: Signal<ActiveSheet>,
    confirm_delete_id: Signal<Option<String>>,
    skill_content_expanded: Signal<bool>,
    item_feedback: Signal<Option<ItemFeedbackView>>,
    busy: Signal<bool>,
) -> impl IntoElement {
    let Some(item) = host
        .skills
        .with(|list| list.iter().find(|s| s.id == skill_id).cloned())
    else {
        return view().into_element();
    };

    let on_toggle = host.on_toggle_skill.clone();
    let on_toggle_agent = host.on_toggle_skill_agent.clone();
    let on_validate = host.on_validate_skill.clone();
    let on_delete = host.on_delete_skill.clone();

    let id_toggle = item.id.clone();
    let id_validate = item.id.clone();
    let id_delete = item.id.clone();
    let next_enabled = !item.enabled;
    let fb = item_feedback.get().filter(|f| f.item_id == item.id);
    let armed_delete = confirm_delete_id.get().as_deref() == Some(item.id.as_str());

    let mut body = sheet_body();
    if let Some(fb) = fb {
        body = body.child(inline_feedback_banner(fb.message, fb.tone));
    }

    body = body
        .child(
            tonal_card()
                .p(px(14.0))
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(resource_icon_tile(
                            item.icon_uri.as_deref(),
                            item.icon_svg.as_deref(),
                            icon!("sparkles"),
                            theme::accent_purple(),
                        ))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(item.display_name.clone())
                                        .truncate()
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(format!("{} · {}", item.source_label, item.scope_label))
                                        .truncate()
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                ),
                        ),
                )
                .children(
                    item.description
                        .clone()
                        .filter(|desc| !desc.trim().is_empty())
                        .map(|desc| {
                            markdown::static_block(
                                desc,
                                theme::font_caption(),
                                theme::text_secondary,
                            )
                        }),
                ),
        )
        .child(
            tonal_card().child(
                view()
                    .w_full()
                    .min_h(px(54.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(copy::text("Enable Skill", "启用该 Skill", "啟用此 Skill"))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(inline_switch(
                        item.enabled,
                        move || busy.get(),
                        move || {
                            on_toggle(id_toggle.clone(), next_enabled);
                        },
                    )),
            ),
        );

    if !item.agent_matrix.is_empty() {
        body = body.child(agent_matrix_card(
            &item.id,
            item.agent_matrix,
            busy,
            on_toggle_agent,
        ));
    }

    if let Some(preview) = item.content_preview
        && !preview.trim().is_empty()
    {
        let doc = markdown::strip_yaml_frontmatter(&preview).to_owned();
        let excerpt =
            markdown::preview_excerpt(&doc, SKILL_DOC_PREVIEW_LINES, SKILL_DOC_PREVIEW_CHARS);
        let truncated = excerpt.truncated;
        let total_lines = excerpt.total_lines;
        let collapsed_text = excerpt.text;
        let full_text = doc;

        let mut content_card = tonal_card()
            .p(px(14.0))
            .gap(px(8.0))
            .child(
                text(copy::text(
                    "Instructions (SKILL.md)",
                    "技能说明（SKILL.md）",
                    "技能說明（SKILL.md）",
                ))
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted),
            )
            .child(
                view()
                    .test_id("management-skill-content-markdown")
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(theme::RADIUS_BUTTON))
                    .bg(theme::block_inset)
                    .child(markdown::reactive_block(
                        move || {
                            if skill_content_expanded.get() || !truncated {
                                full_text.clone()
                            } else {
                                collapsed_text.clone()
                            }
                        },
                        theme::font_caption(),
                        theme::foreground,
                    )),
            );

        if truncated {
            content_card = content_card.child(
                button()
                    .test_id("management-skill-content-expand")
                    .w_full()
                    .h(px(34.0))
                    .rounded(px(theme::RADIUS_BUTTON))
                    .bg(theme::block_inset)
                    .items_center()
                    .justify_center()
                    .active(|style| style.opacity(0.72))
                    .on_press(move || skill_content_expanded.update(|v| *v = !*v))
                    .child(
                        text(move || {
                            if skill_content_expanded.get() {
                                copy::text("Show less", "收起", "收合").to_owned()
                            } else {
                                copy::fill(
                                    "Show full ({count} lines)",
                                    "展开全部（{count} 行）",
                                    "展開全部（{count} 行）",
                                    &[("count", total_lines.to_string())],
                                )
                            }
                        })
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_secondary),
                    ),
            );
        }

        body = body.child(content_card);
    }

    body = body.child(
        view()
            .w_full()
            .flex_row()
            .gap(px(theme::SPACING_SM))
            .child(
                action::tonal(
                    copy::text("Validate", "验证 Skill", "驗證 Skill"),
                    move || on_validate(id_validate.clone()),
                )
                .disabled(move || busy.get())
                .flex_1(),
            )
            .child(
                action::tonal_danger(
                    if armed_delete {
                        copy::text("Confirm delete", "确认删除", "確認刪除")
                    } else {
                        copy::text("Delete", "删除", "刪除")
                    },
                    move || {
                        if armed_delete {
                            confirm_delete_id.set(None);
                            skill_content_expanded.set(false);
                            active_sheet.set(ActiveSheet::None);
                            on_delete(id_delete.clone());
                        } else {
                            confirm_delete_id.set(Some(id_delete.clone()));
                        }
                    },
                )
                .disabled(move || busy.get())
                .flex_1(),
            ),
    );

    view()
        .w_full()
        .flex_col()
        .child(sheet_header(item.display_name, move || {
            active_sheet.set(ActiveSheet::None);
            confirm_delete_id.set(None);
            skill_content_expanded.set(false);
        }))
        .child(scroll().w_full().max_h(px(540.0)).child(body))
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_prompt_editor_sheet(
    host: &ManagementHost,
    editing_id: Option<String>,
    active_sheet: Signal<ActiveSheet>,
    confirm_delete_id: Signal<Option<String>>,
    prompt_title: Signal<String>,
    prompt_body: Signal<String>,
    prompt_enabled: Signal<bool>,
    prompt_preview_mode: Signal<bool>,
    busy: Signal<bool>,
) -> impl IntoElement {
    let on_save = host.on_save_prompt.clone();
    let on_delete = host.on_delete_prompt.clone();
    let is_edit = editing_id.is_some();
    let title_header = if is_edit {
        copy::text("Edit Prompt", "编辑提示词", "編輯提示詞")
    } else {
        copy::text("New Prompt", "新建提示词", "新增提示詞")
    };
    let armed_delete = editing_id
        .as_deref()
        .is_some_and(|id| confirm_delete_id.get().as_deref() == Some(id));

    let save_id = editing_id.clone();
    let can_save = move || {
        !busy.get()
            && !prompt_title.with(|t| t.trim().is_empty())
            && !prompt_body.with(|b| b.trim().is_empty())
    };

    let mut body = sheet_body()
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(surface::group_label(copy::text("Title", "名称", "名稱")))
                .child(field::text_field_well(
                    prompt_title,
                    copy::text("Prompt title", "提示词名称", "提示詞名稱"),
                )),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(surface::group_label(copy::text(
                            "Content (Markdown)",
                            "内容（Markdown）",
                            "內容（Markdown）",
                        )))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .p(px(2.0))
                                .rounded(px(9.0))
                                .bg(theme::fill)
                                .child(
                                    button()
                                        .test_id("management-prompt-mode-preview")
                                        .h(px(26.0))
                                        .px(px(10.0))
                                        .rounded(px(7.0))
                                        .items_center()
                                        .justify_center()
                                        .bg(move || {
                                            if prompt_preview_mode.get() {
                                                theme::block_surface()
                                            } else {
                                                clear_bg()
                                            }
                                        })
                                        .active(|s| s.opacity(0.75))
                                        .on_press(move || {
                                            dismiss_keyboard();
                                            prompt_preview_mode.set(true);
                                        })
                                        .child(
                                            text(copy::text("Preview", "预览", "預覽"))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || {
                                                    if prompt_preview_mode.get() {
                                                        theme::foreground()
                                                    } else {
                                                        theme::text_muted()
                                                    }
                                                }),
                                        ),
                                )
                                .child(
                                    button()
                                        .test_id("management-prompt-mode-edit")
                                        .h(px(26.0))
                                        .px(px(10.0))
                                        .rounded(px(7.0))
                                        .items_center()
                                        .justify_center()
                                        .bg(move || {
                                            if !prompt_preview_mode.get() {
                                                theme::block_surface()
                                            } else {
                                                clear_bg()
                                            }
                                        })
                                        .active(|s| s.opacity(0.75))
                                        .on_press(move || prompt_preview_mode.set(false))
                                        .child(
                                            text(copy::text("Edit", "编辑", "編輯"))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || {
                                                    if !prompt_preview_mode.get() {
                                                        theme::foreground()
                                                    } else {
                                                        theme::text_muted()
                                                    }
                                                }),
                                        ),
                                ),
                        ),
                )
                .child(dynamic(move || {
                    if prompt_preview_mode.get() {
                        view()
                            .test_id("management-prompt-preview-markdown")
                            .w_full()
                            .min_h(px(136.0))
                            .p(px(theme::SPACING_MD))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .child(when(
                                move || prompt_body.with(|b| b.trim().is_empty()),
                                move || {
                                    text(copy::text(
                                        "Nothing to preview yet.",
                                        "暂无可预览内容。",
                                        "暫無可預覽內容。",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted)
                                },
                            ))
                            .child(when(
                                move || prompt_body.with(|b| !b.trim().is_empty()),
                                move || {
                                    markdown::reactive_block(
                                        move || prompt_body.get(),
                                        theme::font_detail(),
                                        theme::foreground,
                                    )
                                },
                            ))
                            .into_element()
                    } else {
                        input()
                            .test_id("management-prompt-editor-input")
                            .multiline(true)
                            .value(move || prompt_body.get())
                            .on_change(move |value: &str| prompt_body.set(value.to_owned()))
                            .placeholder(copy::text(
                                "Write reusable prompt instructions in Markdown…",
                                "输入常用提示词内容（支持 Markdown）…",
                                "輸入常用提示詞內容（支援 Markdown）…",
                            ))
                            .placeholder_color(theme::muted_foreground)
                            .caret_color(theme::primary)
                            .w_full()
                            .min_h(px(136.0))
                            .max_h(px(220.0))
                            .px(px(theme::SPACING_MD))
                            .py(px(theme::SPACING_SM))
                            .rounded(px(theme::RADIUS_BUTTON))
                            .bg(theme::fill)
                            .text_size(px(theme::font_detail()))
                            .text_color(theme::foreground)
                            .into_element()
                    }
                })),
        )
        .child(
            tonal_card().child(
                view()
                    .w_full()
                    .min_h(px(50.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(copy::text("Enabled", "启用状态", "啟用狀態"))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(inline_switch(
                        prompt_enabled.get(),
                        move || busy.get(),
                        move || prompt_enabled.update(|v| *v = !*v),
                    )),
            ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(
                    action::tonal(copy::text("Copy", "复制", "複製"), move || {
                        let content = prompt_body.get_untracked();
                        if !content.is_empty() {
                            drop(set_clipboard_text(content));
                        }
                    })
                    .flex_1(),
                )
                .child(
                    action::solid(
                        if is_edit {
                            copy::text("Save", "保存", "儲存")
                        } else {
                            copy::text("Create", "创建", "建立")
                        },
                        move || {
                            let title = prompt_title.get_untracked().trim().to_string();
                            let content = prompt_body.get_untracked();
                            let enabled = prompt_enabled.get_untracked();
                            if title.is_empty() || content.trim().is_empty() {
                                return;
                            }
                            dismiss_keyboard();
                            active_sheet.set(ActiveSheet::None);
                            on_save(save_id.clone(), title, content, enabled);
                        },
                    )
                    .disabled(move || !can_save())
                    .flex_1(),
                ),
        );

    if let Some(del_id) = editing_id {
        body = body.child(
            action::tonal_danger(
                if armed_delete {
                    copy::text(
                        "Tap again to delete",
                        "再次点击确认删除",
                        "再次點擊確認刪除",
                    )
                } else {
                    copy::text("Delete Prompt", "删除提示词", "刪除提示詞")
                },
                move || {
                    if armed_delete {
                        confirm_delete_id.set(None);
                        active_sheet.set(ActiveSheet::None);
                        on_delete(del_id.clone());
                    } else {
                        confirm_delete_id.set(Some(del_id.clone()));
                    }
                },
            )
            .disabled(move || busy.get())
            .w_full(),
        );
    }

    view()
        .w_full()
        .flex_col()
        .child(sheet_header(title_header, move || {
            dismiss_keyboard();
            active_sheet.set(ActiveSheet::None);
            confirm_delete_id.set(None);
        }))
        .child(scroll().w_full().max_h(px(560.0)).child(body))
        .into_element()
}

// ---------------------------------------------------------------------------
// Reusable mobile Config Center widgets
// ---------------------------------------------------------------------------

fn tinted_icon_tile(icon: ImageSrc, accent: Hsla) -> View {
    view()
        .size(px(36.0))
        .flex_shrink_0()
        .rounded(px(10.0))
        .bg(theme::tint(accent))
        .items_center()
        .justify_center()
        .child(svg(icon).size(px(17.0)).text_color(accent))
}

fn svg_uses_current_color(markup: &str) -> bool {
    let lower = markup.to_ascii_lowercase();
    lower.contains("currentcolor")
        && !lower.contains("<lineargradient")
        && !lower.contains("<radialgradient")
}

fn resource_icon_tile(
    icon_uri: Option<&str>,
    icon_svg: Option<&str>,
    fallback: ImageSrc,
    accent: Hsla,
) -> View {
    if let Some(svg_markup) = icon_svg.filter(|s| !s.trim().is_empty()) {
        let icon_el: AnyElement = if svg_uses_current_color(svg_markup) {
            svg(ImageSrc::svg_markup(svg_markup))
                .size(px(22.0))
                .text_color(theme::foreground())
                .into_element()
        } else {
            image(ImageSrc::svg_markup(svg_markup))
                .size(px(30.0))
                .rounded(px(7.0))
                .into_element()
        };
        return view()
            .size(px(36.0))
            .flex_shrink_0()
            .rounded(px(10.0))
            .bg(theme::block_inset)
            .overflow_hidden()
            .items_center()
            .justify_center()
            .child(icon_el);
    }
    if let Some(uri) = icon_uri.filter(|s| !s.trim().is_empty()) {
        return view()
            .size(px(36.0))
            .flex_shrink_0()
            .rounded(px(10.0))
            .bg(theme::block_inset)
            .overflow_hidden()
            .items_center()
            .justify_center()
            .child(
                image(ImageSrc::from(uri.to_string()))
                    .size(px(32.0))
                    .rounded(px(8.0))
                    .object_fit(nsh_core::ResizeMode::Contain),
            );
    }
    tinted_icon_tile(fallback, accent)
}

fn mini_stat_well(label: &'static str, value: String, tone: ManagementTone) -> impl IntoElement {
    let val_color = match tone {
        ManagementTone::Neutral => theme::foreground(),
        other => other.color(),
    };
    view()
        .flex_1()
        .min_w(px(0.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(theme::block_inset)
        .flex_col()
        .gap(px(2.0))
        .child(
            text(label)
                .truncate()
                .text_size(px(10.5))
                .text_color(theme::text_muted),
        )
        .child(
            text(value)
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(val_color),
        )
}

fn agent_matrix_card(
    resource_id: &str,
    rows: Vec<AgentMatrixRowView>,
    busy: Signal<bool>,
    on_toggle_agent: MatrixToggleAction,
) -> impl IntoElement {
    let mut card = tonal_card().child(
        view().w_full().px(px(14.0)).pt(px(12.0)).pb(px(6.0)).child(
            text(copy::text(
                "Enabled Agents",
                "按 Agent 启用",
                "依 Agent 啟用",
            ))
            .text_size(px(theme::font_hint()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::text_muted),
        ),
    );
    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(
                view()
                    .h(px(1.0))
                    .ml(px(52.0))
                    .mr(px(14.0))
                    .bg(theme::hairline),
            );
        }
        let res_id = resource_id.to_string();
        let agent_id = row.agent_id.clone();
        let next = !row.enabled;
        let cb = on_toggle_agent.clone();
        card = card.child(
            view()
                .w_full()
                .min_h(px(50.0))
                .px(px(14.0))
                .py(px(8.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .bg(theme::block_inset)
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(agent_brand_icon(&row.agent_id, 16.0)),
                )
                .child(
                    text(row.agent_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .text_color(theme::foreground),
                )
                .child(inline_switch(
                    row.enabled,
                    move || busy.get(),
                    move || {
                        cb(res_id.clone(), agent_id.clone(), next);
                    },
                )),
        );
    }
    card
}

fn inline_switch(
    enabled: bool,
    disabled: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .disabled(disabled)
        .hit_slop(px(6.0))
        .on_press(on_press)
        .w(px(44.0))
        .h(px(26.0))
        .flex_shrink_0()
        .rounded(px(13.0))
        .p(px(2.0))
        .flex_row()
        .items_center()
        .bg(if enabled {
            theme::accent_success()
        } else {
            theme::block_inset()
        })
        .active(|s| s.opacity(0.8))
        .disabled_style(|s| s.opacity(0.45))
        .child(
            view()
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(11.0))
                .bg(if enabled {
                    rgb(0xFFFFFF).into()
                } else {
                    theme::text_muted()
                })
                .ml(px(if enabled { 16.0 } else { 0.0 })),
        )
}

fn search_pill(value: Signal<String>, placeholder: &'static str) -> impl IntoElement {
    surface::field_pill()
        .child(
            svg(icon!("search"))
                .size(px(15.0))
                .flex_shrink_0()
                .text_color(theme::text_muted),
        )
        .child(field::text_field_bare(value, placeholder).flex_1())
        .child(when(
            move || value.with(|v| !v.is_empty()),
            move || {
                button()
                    .size(px(24.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .on_press(move || value.set(String::new()))
                    .child(svg(icon!("x")).size(px(13.0)).text_color(theme::text_muted))
            },
        ))
}

fn filter_chip(
    label: &'static str,
    selected: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    filter_chip_string(label.to_string(), selected, on_press)
}

fn filter_chip_string(
    label: String,
    selected: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .h(px(30.0))
        .px(px(12.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(if selected {
            theme::action_primary()
        } else {
            theme::fill()
        })
        .active(|s| s.opacity(0.75))
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected {
                    theme::action_primary_label()
                } else {
                    theme::text_secondary()
                }),
        )
}

fn status_banner(
    message: impl Fn() -> SharedString + 'static,
    tone: ManagementTone,
    on_dismiss: Action,
) -> impl IntoElement {
    let col = tone.color();
    view()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::tint(col))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(
            text(message)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .text_color(col),
        )
        .child(
            button()
                .size(px(28.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .on_press(move || on_dismiss())
                .child(svg(icon!("x")).size(px(14.0)).text_color(col)),
        )
}

fn inline_feedback_banner(message: String, tone: ManagementTone) -> impl IntoElement {
    let col = tone.color();
    view()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::tint(col))
        .child(
            text(message)
                .text_size(px(theme::font_caption()))
                .text_color(col),
        )
}

fn status_pill(label: String, tone: ManagementTone) -> impl IntoElement {
    let fg = tone.color();
    view()
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(theme::tint(fg))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg),
        )
}

fn muted_tag(label: String) -> impl IntoElement {
    view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .bg(theme::block_inset)
        .child(
            text(label)
                .text_size(px(11.5))
                .text_color(theme::text_secondary),
        )
}

fn kv_line(label: &'static str, value: String) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .text_color(theme::text_muted),
        )
        .child(
            text(value)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .truncate()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        )
}

fn empty_section_card(icon: ImageSrc, label: &'static str) -> impl IntoElement {
    tonal_card()
        .p(px(28.0))
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            view()
                .size(px(46.0))
                .rounded(px(14.0))
                .bg(theme::block_inset)
                .items_center()
                .justify_center()
                .child(svg(icon).size(px(20.0)).text_color(theme::text_muted)),
        )
        .child(
            text(label)
                .text_size(px(theme::font_detail()))
                .text_color(theme::text_muted),
        )
}

fn loading_cards() -> impl IntoElement {
    let mut col = view().w_full().flex_col().gap(px(10.0));
    for _ in 0..4 {
        col = col.child(
            tonal_card()
                .p(px(14.0))
                .gap(px(8.0))
                .child(
                    view()
                        .w(px(140.0))
                        .h(px(14.0))
                        .rounded(px(6.0))
                        .bg(theme::fill),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(12.0))
                        .rounded(px(6.0))
                        .bg(theme::block_inset),
                ),
        );
    }
    col
}

fn mobile_trim_note(note: &'static str) -> impl IntoElement {
    view().w_full().px(px(6.0)).child(
        text(note)
            .text_size(px(11.5))
            .line_height(theme::line_height_for(11.5))
            .text_color(theme::text_muted),
    )
}

fn agent_brand_icon(agent_id: &str, size: f32) -> impl IntoElement {
    let src = vibex_brands::agent_mark(agent_id)
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("bot"));
    svg(src)
        .size(px(size))
        .flex_shrink_0()
        .text_color(theme::foreground)
}

fn provider_brand_icon(
    display_name: &str,
    vendor_hint: Option<&str>,
    default_model_id: Option<&str>,
    size: f32,
) -> impl IntoElement {
    let identity = format!(
        "{} {} {}",
        vendor_hint.unwrap_or_default(),
        display_name,
        default_model_id.unwrap_or_default()
    );
    let src = vibex_brands::agent_mark(&identity)
        .or_else(|| default_model_id.and_then(vibex_brands::model_mark))
        .or_else(|| vibex_brands::model_mark(&identity))
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("server"));
    svg(src)
        .size(px(size))
        .flex_shrink_0()
        .text_color(theme::foreground)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[component]
    fn ManagementMarkdownRoot() -> impl IntoElement {
        let mut long_skill = String::from(
            "---\nname: rust-audit\ndescription: Skill frontmatter\n---\n\n# Audit Checklist\n\n",
        );
        for idx in 1..=16 {
            long_skill.push_str(&format!("- Verify **step {idx}** with `cargo clippy`\n"));
        }
        long_skill.push_str("\nSkill tail sentinel line");

        let host = ManagementHost::empty();
        host.open.set(true);
        host.active_tab.set(ManagementTabView::Skills);
        host.skills.set(vec![SkillItemView {
            id: "skill-audit".to_owned(),
            display_name: "Rust Audit".to_owned(),
            icon_uri: None,
            icon_svg: None,
            source_label: "Local".to_owned(),
            scope_label: "User".to_owned(),
            description: Some("Check **lints** and `clippy`.".to_owned()),
            content_preview: Some(long_skill),
            enabled: true,
            enabled_agent_count: 1,
            agent_matrix: Vec::new(),
        }]);
        host.prompts.set(vec![PromptItemView {
            id: "prompt-review".to_owned(),
            display_name: "Code Review".to_owned(),
            body: "## Review Steps\n\n- Check **safety** and `unwrap()` usage.".to_owned(),
            preview: "Review Steps".to_owned(),
            enabled: true,
            scope_label: "User".to_owned(),
        }]);
        let tab_sig = host.active_tab;
        let host = ManagementHost {
            on_select_tab: Rc::new(move |tab| tab_sig.set(tab)),
            ..host
        };

        view().size_full().child(management_page(host))
    }

    #[test]
    fn skill_detail_and_prompt_sheet_render_markdown_natively() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        let prev = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);

        let mut config = EngineConfig::new(Root::of::<ManagementMarkdownRoot>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1200.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("id:management-page").unwrap();
        app.press("id:management-skill-row-skill-audit").unwrap();
        app.wait_for("id:management-skill-content-markdown")
            .unwrap();
        // Markdown headings, emphasis, and inline code render cleanly without raw delimiters,
        // and YAML frontmatter is stripped when a Markdown body follows.
        app.wait_for("Check lints and clippy.").unwrap();
        app.wait_for("Audit Checklist").unwrap();
        app.wait_for("Verify step 1 with cargo clippy").unwrap();
        assert!(
            !app.screen().matches("Skill frontmatter").unwrap(),
            "leading YAML frontmatter should be stripped before rendering SKILL.md"
        );
        assert!(
            !app.screen().matches("Skill tail sentinel line").unwrap(),
            "long SKILL.md should start collapsed"
        );

        app.press("id:management-skill-content-expand").unwrap();
        app.wait_for("Skill tail sentinel line").unwrap();

        // Switch to Prompts tab and open an existing Prompt: defaults to Markdown Preview
        // with one-tap toggle to Edit mode.
        app.press("role:button[Close]").unwrap();
        app.wait_for_gone(
            "id:management-skill-content-markdown",
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        app.press("id:management-tab-prompts").unwrap();
        app.press("id:management-prompt-row-prompt-review").unwrap();
        app.wait_for("id:management-prompt-preview-markdown")
            .unwrap();
        app.wait_for("Review Steps").unwrap();
        app.wait_for("Check safety and unwrap() usage.").unwrap();

        app.press("id:management-prompt-mode-edit").unwrap();
        app.wait_for("id:management-prompt-editor-input").unwrap();

        copy::set_preference(prev);
    }
}
