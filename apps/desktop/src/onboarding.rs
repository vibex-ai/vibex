//! Full-window first-launch onboarding flow for Vibex Desktop.
//!
//! Renders an architectural split-stage takeover over the workbench window so
//! first-time users configure language, appearance, coding Agents, and an
//! optional starting folder before landing in the workbench. The left pane
//! anchors the preserved step progress bar, focused controls, and footer rail;
//! the right showcase pane pairs each step with a live, theme-aware visual
//! preview (miniature workbench, live palette studio, Agent stack readiness,
//! and launchpad summary) and collapses cleanly on narrow windows.
//!
//! Progression is deliberately non-blocking: every step can advance
//! immediately without completing optional setup, and a quiet top-level Skip
//! control exits straight into the workbench at any point.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Context, Decorations, Entity,
    FocusHandle, Hsla, IntoElement, KeyDownEvent, MouseButton, Render, Role, ScrollHandle,
    SharedString, Task, Window, WindowControlArea, div, linear_color_stop, linear_gradient,
    prelude::*, px, relative,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::NotificationType,
    scroll::ScrollbarAxis,
    switch::Switch,
    tab::{Tab, TabBar},
    tooltip::Tooltip,
    v_flex,
};
use vibex_core::{
    AgentConfigStatus, AgentId, AgentInstallStatus, AgentManagedInstallStatus, AgentRuntimeStatus,
    AgentSnapshotEntry, LocalHistoryImportStatus, LocalHistoryScanResult, LocalHistorySelection,
    USER_VISIBLE_AGENT_IDS, agent_install_url,
};
use vibex_desktop_model::{
    CloseBehavior, DEFAULT_NETWORK_PROXY_BYPASS, LocaleMode, NetworkProxyMode, NetworkProxyUiState,
    ONBOARDING_STEP_COUNT, ThemeMode as ModelThemeMode,
};
use vibex_ui::{GpuiThemeMode, ThemeDefinition, resolve_selection, themes_for};

use crate::app::{
    TITLE_BAR_HEIGHT, VibexWorkbench, WindowControlSide, render_onboarding_window_controls,
    window_control_layout_for_onboarding,
};
use crate::appearance_theme::{self, ThemeModeLabels};
use crate::assets;
use crate::gpui_ext::PinnedScrollbar as _;
use crate::hint_layer::{self, hint_notification};
use crate::locale;
use crate::motion::mix;
use crate::spinner::Spinner;
use crate::theme;

const PRIMARY_FEATURED_AGENT_IDS: &[&str] = &["claude", "codex"];
const ECOSYSTEM_AGENT_IDS: &[&str] = &["claude", "codex", "gemini", "opencode", "qwen"];
const HISTORY_PREVIEW_FOLDER_LIMIT: usize = 3;
const PALETTE_COLLAPSED_ROWS: usize = 2;

pub(crate) const WELCOME_CAROUSEL_INTERVAL: Duration = Duration::from_secs(4);
const WELCOME_SHOWCASE_HEIGHT: f32 = 262.0;
const WELCOME_MARQUEE_SLOT_WIDTH: f32 = 34.0;
const WELCOME_MARQUEE_MAX_FPS: f32 = 30.0;

const SPLIT_STAGE_BREAKPOINT: f32 = 860.0;
const STAGE_SPLIT_MAX_WIDTH: f32 = 960.0;
const STAGE_COMPACT_MAX_WIDTH: f32 = 560.0;
const STAGE_MAX_HEIGHT: f32 = 620.0;
const STAGE_MIN_HEIGHT: f32 = 300.0;
const CLOSE_BEHAVIOR_GRID_BREAKPOINT: f32 = 390.0;
const WELCOME_FEATURE_GRID_BREAKPOINT: f32 = 340.0;

/// Interactive showcase surface displayed on Step 1 (Welcome).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WelcomeShowcaseSurface {
    #[default]
    Desktop,
    Mobile,
    Tui,
}

impl WelcomeShowcaseSurface {
    pub const ALL: [Self; 3] = [Self::Desktop, Self::Mobile, Self::Tui];

    pub const fn next(self) -> Self {
        match self {
            Self::Desktop => Self::Mobile,
            Self::Mobile => Self::Tui,
            Self::Tui => Self::Desktop,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Mobile => "mobile",
            Self::Tui => "tui",
        }
    }

    pub const fn icon_path(self) -> &'static str {
        match self {
            Self::Desktop => "icons/vibex/monitor.svg",
            Self::Mobile => "icons/vibex/smartphone.svg",
            Self::Tui => "icons/vibex/square-terminal.svg",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => locale::text("Desktop", "桌面端", "桌面端"),
            Self::Mobile => locale::text("Mobile", "移动端", "行動端"),
            Self::Tui => locale::text("TUI", "TUI 端", "TUI 端"),
        }
    }

    pub fn headline(self) -> &'static str {
        match self {
            Self::Desktop => locale::text(
                "Native all-in-one workbench",
                "原生全功能工作台",
                "原生全功能工作台",
            ),
            Self::Mobile => locale::text(
                "Stay in control anywhere",
                "随时随地掌控会话",
                "隨時隨地掌控會話",
            ),
            Self::Tui => locale::text(
                "Keyboard-first terminal flow",
                "全键盘终端体验",
                "全鍵盤終端體驗",
            ),
        }
    }

    pub const fn platform_badge(self) -> &'static str {
        match self {
            Self::Desktop => "macOS · Win · Linux",
            Self::Mobile => "iOS · Android",
            Self::Tui => "CLI · SSH",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Desktop => locale::text(
                "GPU-accelerated workspace for multi-agent sessions, inline Git diffs, and built-in terminal.",
                "原生 GPU 加速界面，支持多 Agent 并行协作，一屏集成文件浏览、Git 变更与内置终端。",
                "原生 GPU 加速介面，支援多 Agent 並行協作，一屏整合檔案瀏覽、Git 變更與內建終端機。",
            ),
            Self::Mobile => locale::text(
                "Pair over E2E encryption to follow live turns, approve tool calls, and browse files on the go.",
                "扫码端到端加密直连电脑端，离开工位也能实时跟进对话、审批操作与浏览代码。",
                "掃碼端對端加密直連電腦端，離開工位也能即時跟進對話、核准操作與瀏覽程式碼。",
            ),
            Self::Tui => locale::text(
                "Borderless transcript and instant keyboard shortcuts built for local terminals and SSH sessions.",
                "无边界对话流与全套快捷键导航，轻量瞬时启动，本地终端或 SSH 远程都能顺手操作。",
                "無邊界對話流與全套快捷鍵導覽，輕量瞬時啟動，本機終端機或 SSH 遠端都能順手操作。",
            ),
        }
    }
}

/// Steps in the first-launch onboarding flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum OnboardingStep {
    Welcome = 0,
    Appearance = 1,
    Agents = 2,
    Workspace = 3,
}

impl OnboardingStep {
    pub const ALL: [Self; ONBOARDING_STEP_COUNT as usize] = [
        Self::Welcome,
        Self::Appearance,
        Self::Agents,
        Self::Workspace,
    ];

    pub const fn index(self) -> u8 {
        self as u8
    }

    pub const fn from_index(index: u8) -> Self {
        match index {
            0 => Self::Welcome,
            1 => Self::Appearance,
            2 => Self::Agents,
            _ => Self::Workspace,
        }
    }

    pub const fn previous(self) -> Option<Self> {
        match self {
            Self::Welcome => None,
            Self::Appearance => Some(Self::Welcome),
            Self::Agents => Some(Self::Appearance),
            Self::Workspace => Some(Self::Agents),
        }
    }

    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Welcome => Some(Self::Appearance),
            Self::Appearance => Some(Self::Agents),
            Self::Agents => Some(Self::Workspace),
            Self::Workspace => None,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Welcome => locale::text("Welcome", "欢迎", "歡迎"),
            Self::Appearance => locale::text("Appearance", "外观", "外觀"),
            Self::Agents => locale::text("Agents", "Agents", "Agents"),
            Self::Workspace => locale::text("Workspace", "工作区", "工作區"),
        }
    }
}

/// Follow-up view to open immediately after onboarding finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnboardingPostAction {
    OpenPairing,
    OpenAgentAuth(AgentId),
    OpenBotSpace,
    OpenConfigCenter,
}

/// Background local CLI history scan state for Step 4.
#[derive(Debug, Clone, Default)]
pub enum OnboardingHistoryScanState {
    #[default]
    Idle,
    Scanning,
    Ready(LocalHistoryScanResult),
    Failed(String),
}

/// Readiness bucket rendered for one Agent row on Step 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingAgentStatus {
    Ready,
    Installed,
    Installing,
    Failed,
    Installable,
    ExternalMissing,
}

/// Session-scoped state owned by [`VibexWorkbench`] while onboarding is active.
pub struct OnboardingState {
    pub open: bool,
    pub reentry: bool,
    pub suspended_for_config: bool,
    pub renderer: crate::onboarding_nsh::OnboardingRenderer,
    pub step: OnboardingStep,
    pub nsh_step: crate::onboarding_nsh::OnboardingNshStep,
    pub welcome_showcase_surface: WelcomeShowcaseSurface,
    pub welcome_showcase_hovered: Option<WelcomeShowcaseSurface>,
    pub nsh_welcome_tab: crate::onboarding_nsh::WelcomeShowcaseTab,
    pub nsh_welcome_hovered: Option<crate::onboarding_nsh::WelcomeShowcaseTab>,
    pub nsh_launch_target: crate::onboarding_nsh::OnboardingLaunchTarget,
    pub welcome_carousel_task: Option<Task<()>>,
    pub show_all_agents: bool,
    pub show_all_palettes: bool,
    pub installing_agent_ids: BTreeSet<String>,
    pub agent_install_errors: BTreeMap<String, String>,
    pub refreshing_agents: bool,
    pub selected_workspace_path: Option<String>,
    pub history_scan: OnboardingHistoryScanState,
    pub selected_history_folders: BTreeSet<String>,
    pub open_pairing_after_finish: bool,
    pub focus_handle: FocusHandle,
    pub scroll_handle: ScrollHandle,
    pub history_scan_task: Option<Task<()>>,
    pub agent_install_tasks: BTreeMap<String, Task<()>>,
    pub nsh_host: Option<
        crate::nsh_host::NshSurfaceHost<
            std::sync::Arc<crate::onboarding_nsh::OnboardingNshSnapshot>,
            crate::onboarding_nsh::OnboardingNshCommand,
        >,
    >,
}

impl OnboardingState {
    pub fn new(open: bool, initial_step: u8, focus_handle: FocusHandle) -> Self {
        let step = OnboardingStep::from_index(initial_step);
        Self {
            open,
            reentry: false,
            suspended_for_config: false,
            renderer: crate::onboarding_nsh::OnboardingRenderer::default(),
            step,
            nsh_step: crate::onboarding_nsh::OnboardingNshStep::from_legacy_step(step),
            welcome_showcase_surface: WelcomeShowcaseSurface::Desktop,
            welcome_showcase_hovered: None,
            nsh_welcome_tab: crate::onboarding_nsh::WelcomeShowcaseTab::Workbench,
            nsh_welcome_hovered: None,
            nsh_launch_target: crate::onboarding_nsh::OnboardingLaunchTarget::Workbench,
            welcome_carousel_task: None,
            show_all_agents: false,
            show_all_palettes: false,
            installing_agent_ids: BTreeSet::new(),
            agent_install_errors: BTreeMap::new(),
            refreshing_agents: false,
            selected_workspace_path: None,
            history_scan: OnboardingHistoryScanState::Idle,
            selected_history_folders: BTreeSet::new(),
            open_pairing_after_finish: false,
            focus_handle,
            scroll_handle: ScrollHandle::new(),
            history_scan_task: None,
            agent_install_tasks: BTreeMap::new(),
            nsh_host: None,
        }
    }

    pub fn is_first_run_open(&self) -> bool {
        self.open && !self.reentry
    }

    pub fn stop_nsh_host<T>(&mut self, cx: &Context<T>) {
        if let Some(host) = self.nsh_host.take() {
            host.stop(cx);
        }
    }
}

/// Whether the environment explicitly disables automatic first-launch onboarding
/// (used by automated capture and headless tests).
pub fn onboarding_env_disabled() -> bool {
    std::env::var_os("VIBEX_SKIP_ONBOARDING").is_some()
        || std::env::var_os("VIBEX_FOUNDATION_OPEN_SETTINGS").is_some()
}

/// Returns true when the live runtime already has user data that indicates an
/// existing Vibex installation, so onboarding should auto-skip silently.
pub fn should_auto_skip_onboarding(
    workspace_count: usize,
    session_count: usize,
    remote_runtime_count: usize,
) -> bool {
    workspace_count > 0 || session_count > 0 || remote_runtime_count > 0
}

/// Computes the concise status bucket for an Agent row on Step 3.
pub fn agent_readiness_status(
    agent: &AgentSnapshotEntry,
    installing_locally: bool,
) -> OnboardingAgentStatus {
    if installing_locally
        || matches!(
            agent.managed_install.status,
            AgentManagedInstallStatus::Installing | AgentManagedInstallStatus::Upgrading
        )
    {
        return OnboardingAgentStatus::Installing;
    }
    if agent.installed || agent.install_status == AgentInstallStatus::Installed {
        let ready = agent.runtime_status == AgentRuntimeStatus::Ready
            || (agent.configured && agent.config_status == AgentConfigStatus::Configured);
        return if ready {
            OnboardingAgentStatus::Ready
        } else {
            OnboardingAgentStatus::Installed
        };
    }
    if agent.managed_install.status == AgentManagedInstallStatus::Failed {
        return OnboardingAgentStatus::Failed;
    }
    if agent.managed_install.managed {
        return OnboardingAgentStatus::Installable;
    }
    OnboardingAgentStatus::ExternalMissing
}

/// Splits available Agents into a compact primary list (featured built-in
/// Agents plus any already installed/configured Agents) and an expandable
/// secondary list of additional catalog Agents.
pub fn partition_onboarding_agents(
    agents: &[AgentSnapshotEntry],
) -> (Vec<&AgentSnapshotEntry>, Vec<&AgentSnapshotEntry>) {
    let mut primary = Vec::new();
    let mut secondary = Vec::new();

    for featured_id in PRIMARY_FEATURED_AGENT_IDS {
        if let Some(agent) = agents
            .iter()
            .find(|agent| agent.id.as_str().eq_ignore_ascii_case(featured_id))
        {
            primary.push(agent);
        }
    }

    for agent in agents {
        if primary
            .iter()
            .any(|existing| existing.id.as_str() == agent.id.as_str())
        {
            continue;
        }
        let installed_or_configured = agent.installed
            || agent.install_status == AgentInstallStatus::Installed
            || agent.configured;
        if installed_or_configured {
            primary.push(agent);
        } else {
            secondary.push(agent);
        }
    }

    // If the catalog didn't contain either featured Agent or any installed
    // Agents yet, surface the first few entries so the list is never blank.
    if primary.is_empty() && !secondary.is_empty() {
        let split_at = secondary.len().min(3);
        primary.extend(secondary.drain(..split_at));
    }

    (primary, secondary)
}

/// Collects all importable (`New`) local history selections belonging to the
/// folders the user checked in Step 4.
pub fn selected_history_import_items(
    scan: &LocalHistoryScanResult,
    selected_folders: &BTreeSet<String>,
) -> Vec<LocalHistorySelection> {
    let mut selections = Vec::new();
    for folder in &scan.folders {
        if !selected_folders.contains(&folder.workspace_root) {
            continue;
        }
        for session in &folder.sessions {
            if session.status == LocalHistoryImportStatus::New {
                selections.push(session.summary.key.clone().into());
            }
        }
    }
    selections
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct WizardLayoutMetrics {
    outer_pad_x: f32,
    outer_pad_y: f32,
    stage_width: f32,
    stage_height: f32,
    show_showcase: bool,
    showcase_width: f32,
    pane_pad_x: f32,
    content_width: f32,
}

impl WizardLayoutMetrics {
    fn for_viewport(viewport_width: f32, viewport_height: f32) -> Self {
        let show_showcase = viewport_width >= SPLIT_STAGE_BREAKPOINT;
        let outer_pad_x = if viewport_width < 600.0 {
            16.0
        } else if show_showcase {
            32.0
        } else {
            24.0
        };
        let outer_pad_y = if viewport_height < 680.0 { 14.0 } else { 28.0 };

        let max_width = if show_showcase {
            STAGE_SPLIT_MAX_WIDTH
        } else {
            STAGE_COMPACT_MAX_WIDTH
        };
        let stage_width = (viewport_width - outer_pad_x * 2.0).clamp(260.0, max_width);
        let available_height =
            (viewport_height - TITLE_BAR_HEIGHT - outer_pad_y * 2.0).max(STAGE_MIN_HEIGHT);
        let stage_height = available_height.min(STAGE_MAX_HEIGHT);

        let showcase_width = if show_showcase {
            (stage_width * 0.42).clamp(328.0, 396.0)
        } else {
            0.0
        };
        let pane_pad_x = if viewport_width < 520.0 { 20.0 } else { 32.0 };
        let left_pane_width = stage_width - showcase_width;
        let content_width = (left_pane_width - pane_pad_x * 2.0).max(220.0);

        Self {
            outer_pad_x,
            outer_pad_y,
            stage_width,
            stage_height,
            show_showcase,
            showcase_width,
            pane_pad_x,
            content_width,
        }
    }
}

/// Renders the full-window onboarding takeover covering the desktop workbench.
pub(crate) fn render_onboarding_overlay(
    workbench: &VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let page_plate = theme::page_plate(is_dark);
    let mat_surface = mix(
        page_plate,
        theme::module_surface(is_dark),
        if is_dark { 0.45 } else { 0.65 },
    );
    let primary_wash = cx
        .theme()
        .primary
        .opacity(if is_dark { 0.08 } else { 0.05 });
    let clear = cx.theme().primary.opacity(0.0);

    let viewport = window.viewport_size();
    let metrics =
        WizardLayoutMetrics::for_viewport(f32::from(viewport.width), f32::from(viewport.height));
    let step = workbench.onboarding.step;
    let reentry = workbench.onboarding.reentry;
    let focus_handle = workbench.onboarding.focus_handle.clone();

    let chrome = render_window_chrome_strip(window, cx);
    let wizard = render_wizard_stage(workbench, step, reentry, metrics, cx);

    v_flex()
        .id("vibex-onboarding-overlay")
        .key_context("VibexOnboarding")
        .track_focus(&focus_handle)
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if window.has_active_dialog(cx) {
                return;
            }
            if event.keystroke.key == "escape" && this.onboarding.reentry {
                this.dismiss_onboarding(window, cx);
            }
        }))
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .bg(mat_surface)
        .text_color(cx.theme().foreground)
        .child(
            // Subtle atmospheric gradient wash across the upper backdrop.
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(relative(0.48))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(primary_wash, 0.0),
                    linear_color_stop(clear, 1.0),
                )),
        )
        .child(chrome)
        .child(wizard)
        .into_any_element()
}

pub(crate) fn render_window_chrome_strip(window: &Window, cx: &App) -> AnyElement {
    render_cover_window_chrome_strip("onboarding-title-bar", "onboarding-drag-region", window, cx)
}

/// Renders a minimal full-width window drag strip with platform-appropriate
/// caption buttons for opaque full-screen covers (such as startup loading and
/// onboarding) where the main workbench title bar is not mounted.
pub(crate) fn render_cover_window_chrome_strip(
    bar_id: &'static str,
    drag_id: &'static str,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let window_controls = window_control_layout_for_onboarding(window);
    let is_linux = cfg!(target_os = "linux");
    let is_client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });
    let is_maximized = window.is_maximized();
    let wide_controls = !window.is_fullscreen();

    h_flex()
        .id(bar_id)
        .relative()
        .w_full()
        .h(px(TITLE_BAR_HEIGHT))
        .flex_none()
        .items_center()
        .when(!window_controls.left.is_empty(), |this| {
            this.child(render_onboarding_window_controls(
                WindowControlSide::Left,
                &window_controls.left,
                wide_controls,
                is_maximized,
                cx,
            ))
        })
        .child(
            h_flex()
                .id(drag_id)
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .when(cfg!(target_os = "macos"), |this| this.pl(px(80.0)))
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    if event.click_count >= 2 {
                        window.zoom_window();
                    }
                })
                .when(is_linux && is_client_decorated, |this| {
                    this.on_mouse_down(MouseButton::Right, |event, window, _| {
                        window.show_window_menu(event.position);
                    })
                }),
        )
        .when(!window_controls.right.is_empty(), |this| {
            this.child(render_onboarding_window_controls(
                WindowControlSide::Right,
                &window_controls.right,
                wide_controls,
                is_maximized,
                cx,
            ))
        })
        .into_any_element()
}

fn render_wizard_stage(
    workbench: &VibexWorkbench,
    step: OnboardingStep,
    reentry: bool,
    metrics: WizardLayoutMetrics,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let page_plate = theme::page_plate(is_dark);
    let module_surface = theme::module_surface(is_dark);
    let stage_border = cx.theme().border.opacity(if is_dark { 0.52 } else { 0.78 });
    let divider_border = cx.theme().border.opacity(if is_dark { 0.36 } else { 0.56 });
    let footer_bg = mix(
        page_plate,
        module_surface,
        if is_dark { 0.28 } else { 0.42 },
    );

    let head = render_wizard_header(step, cx);
    let body = match step {
        OnboardingStep::Welcome => {
            render_welcome_step(metrics.show_showcase, metrics.content_width, cx)
        }
        OnboardingStep::Appearance => render_appearance_step(workbench, metrics.content_width, cx),
        OnboardingStep::Agents => render_agents_step(workbench, cx),
        OnboardingStep::Workspace => render_workspace_step(workbench, metrics.show_showcase, cx),
    };
    let foot = render_wizard_footer(workbench, step, reentry, cx);
    let scroll_handle = workbench.onboarding.scroll_handle.clone();

    let showcase = metrics
        .show_showcase
        .then(|| render_showcase_pane(workbench, step, metrics.showcase_width, cx));

    v_flex()
        .id("onboarding-wizard-shell")
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .justify_center()
        .px(px(metrics.outer_pad_x))
        .py(px(metrics.outer_pad_y))
        .child(
            h_flex()
                .id("onboarding-wizard-stage")
                .w(px(metrics.stage_width))
                .max_w_full()
                .h(px(metrics.stage_height))
                .max_h_full()
                .rounded(px(18.0))
                .bg(page_plate)
                .border_1()
                .border_color(stage_border)
                .shadow_lg()
                .overflow_hidden()
                .child(
                    // Left interactive column: preserved step bar + scrollable body + footer rail.
                    v_flex()
                        .id("onboarding-interactive-pane")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            div()
                                .w_full()
                                .flex_none()
                                .px(px(metrics.pane_pad_x))
                                .pt(px(22.0))
                                .pb(px(12.0))
                                .child(head),
                        )
                        .child(
                            div()
                                .id("onboarding-content-scroll")
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .track_scroll(&scroll_handle)
                                .overflow_y_scroll()
                                .pinned_scrollbar(&scroll_handle, ScrollbarAxis::Vertical)
                                .child(
                                    v_flex()
                                        .id("onboarding-step-column")
                                        .w_full()
                                        .min_h_full()
                                        .justify_center()
                                        .px(px(metrics.pane_pad_x))
                                        .py(px(10.0))
                                        .child(body),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex_none()
                                .px(px(metrics.pane_pad_x))
                                .py(px(16.0))
                                .bg(footer_bg)
                                .border_t_1()
                                .border_color(divider_border)
                                .child(foot),
                        ),
                )
                .when_some(showcase, |this, pane| this.child(pane)),
        )
        .into_any_element()
}

/// Preserved top step progress bar + quiet top-right dismiss action.
fn render_wizard_header(step: OnboardingStep, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let skip_label = locale::text("Skip", "跳过", "略過");

    h_flex()
        .w_full()
        .min_h(px(26.0))
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .children(OnboardingStep::ALL.into_iter().map(|candidate| {
                    let active = candidate == step;
                    let completed = candidate < step;
                    let bar_color = if active {
                        cx.theme().primary
                    } else if completed {
                        cx.theme().foreground.opacity(0.32)
                    } else {
                        cx.theme().border
                    };
                    let tooltip_label = SharedString::from(candidate.short_label());

                    div()
                        .id(SharedString::from(format!(
                            "onboarding-step-bar-{}",
                            candidate.index()
                        )))
                        .py(px(6.0))
                        .tooltip(move |window, cx| {
                            Tooltip::new(tooltip_label.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_onboarding_step(candidate, cx);
                        }))
                        .child(
                            div()
                                .h(px(4.0))
                                .w(px(if active { 28.0 } else { 16.0 }))
                                .rounded_full()
                                .bg(bar_color),
                        )
                        .into_any_element()
                }))
                .child(
                    div()
                        .pl(px(6.0))
                        .text_size(px(11.5))
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{} / {}", step.index() + 1, ONBOARDING_STEP_COUNT)),
                ),
        )
        .child(
            Button::new("onboarding-skip-top")
                .xsmall()
                .ghost()
                .label(skip_label)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dismiss_onboarding(window, cx);
                })),
        )
        .into_any_element()
}

fn primary_forward_button(id: &'static str, label: &'static str, cx: &App) -> Button {
    Button::new(id).primary().child(
        h_flex()
            .items_center()
            .gap(px(6.0))
            .text_color(cx.theme().primary_foreground)
            .child(div().text_size(px(13.0)).font_medium().child(label))
            .child(
                Icon::new(IconName::ArrowRight)
                    .size(px(13.5))
                    .text_color(cx.theme().primary_foreground),
            ),
    )
}

fn render_wizard_footer(
    workbench: &VibexWorkbench,
    step: OnboardingStep,
    reentry: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    if step == OnboardingStep::Welcome {
        return h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(render_language_dropdown(workbench, cx))
            .child(
                primary_forward_button(
                    "onboarding-welcome-start",
                    locale::text("Get started", "开始设置", "開始設定"),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_onboarding_step(OnboardingStep::Appearance, cx);
                })),
            )
            .into_any_element();
    }

    let prev = step.previous();
    let next = step.next();
    let finish_label = if reentry {
        locale::text("Done", "完成", "完成")
    } else {
        locale::text("Start using Vibex", "开始使用 Vibex", "開始使用 Vibex")
    };

    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(div().when_some(prev, |this, prev_step| {
            this.child(
                Button::new("onboarding-prev-step")
                    .small()
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .label(locale::text("Back", "上一步", "上一步"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_onboarding_step(prev_step, cx);
                    })),
            )
        }))
        .child(match next {
            Some(next_step) => primary_forward_button(
                "onboarding-next-step",
                locale::text("Continue", "继续", "繼續"),
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_onboarding_step(next_step, cx);
            }))
            .into_any_element(),
            None => primary_forward_button("onboarding-finish", finish_label, cx)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.complete_onboarding_with_action(None, window, cx);
                }))
                .into_any_element(),
        })
        .into_any_element()
}

fn render_language_dropdown(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let strings = locale::strings(locale::current_locale());
    let active_locale = workbench.ui_state().appearance.locale;
    let entity = cx.weak_entity();
    let options: [(LocaleMode, &'static str); 11] = [
        (LocaleMode::System, strings.system_default),
        (LocaleMode::En, strings.english),
        (LocaleMode::ZhCn, strings.simplified_chinese),
        (LocaleMode::ZhTw, strings.traditional_chinese),
        (LocaleMode::Ja, strings.japanese),
        (LocaleMode::Ko, strings.korean),
        (LocaleMode::De, strings.german),
        (LocaleMode::Fr, strings.french),
        (LocaleMode::Es, strings.spanish),
        (LocaleMode::PtBr, strings.brazilian_portuguese),
        (LocaleMode::Ru, strings.russian),
    ];
    let current_label = options
        .iter()
        .find_map(|(mode, label)| (*mode == active_locale).then_some(*label))
        .unwrap_or(strings.system_default);

    Button::new("onboarding-language-dropdown")
        .small()
        .outline()
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(13.0))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .max_w(px(136.0))
                        .truncate()
                        .text_size(px(12.5))
                        .child(current_label),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(12.0))
                        .text_color(cx.theme().muted_foreground),
                ),
        )
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
            menu = menu.min_w(px(196.0));
            for (mode, label) in options {
                let entity = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(mode == active_locale)
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.onboarding_set_locale(mode, window, cx);
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn render_step_heading(
    eyebrow: &'static str,
    title: &'static str,
    lead: &'static str,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_semibold()
                .text_color(cx.theme().primary)
                .child(eyebrow),
        )
        .child(
            div()
                .text_size(px(24.0))
                .line_height(px(30.0))
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(
            div()
                .w_full()
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(cx.theme().muted_foreground)
                .child(lead),
        )
        .into_any_element()
}

// ============================================================================
// Step 1: Welcome
// ============================================================================

fn render_welcome_wordmark(cx: &App) -> AnyElement {
    // Same geometric lockup as `startup_loading_wordmark` on the new-session
    // screen (`42px` type with `46x45` mark offset `mt=2, top=-6`), scaled to
    // sit cleanly above the onboarding headline.
    let scale = 30.0_f32 / 42.0_f32;
    let color = cx.theme().foreground;
    h_flex()
        .items_center()
        .gap(px(1.0 * scale))
        .text_size(px(30.0))
        .font_semibold()
        .text_color(color)
        .child(
            Icon::default()
                .path("icons/vibex/vibex-mark.svg")
                .w(px(46.0 * scale))
                .h(px(45.0 * scale))
                .mt(px(2.0 * scale))
                .relative()
                .top(px(-6.0 * scale))
                .text_color(color),
        )
        .child(div().flex_none().child("ibex"))
        .into_any_element()
}

fn render_welcome_step(show_showcase: bool, content_width: f32, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let page_plate = theme::page_plate(is_dark);
    let module_bg = theme::module_surface(is_dark);
    let tile_bg = theme::module_tile_surface(is_dark);
    let tile_border = cx.theme().border.opacity(if is_dark { 0.45 } else { 0.65 });

    enum WelcomeFeatureIcon {
        Path(&'static str),
        Named(IconName),
    }

    let features: [(WelcomeFeatureIcon, &str); 6] = [
        (
            WelcomeFeatureIcon::Path("icons/vibex/sparkles.svg"),
            locale::text(
                "Multi-Agent Collaboration",
                "多 Agent 协同",
                "多 Agent 協同",
            ),
        ),
        (
            WelcomeFeatureIcon::Named(IconName::Bot),
            locale::text("Build a Bot Team", "组建 Bot 团队", "組建 Bot 團隊"),
        ),
        (
            WelcomeFeatureIcon::Path("icons/vibex/file-terminal.svg"),
            locale::text(
                "Files / Diff / Terminal",
                "文件/变更/终端",
                "檔案/變更/終端機",
            ),
        ),
        (
            WelcomeFeatureIcon::Path("icons/vibex/smartphone.svg"),
            locale::text(
                "Seamless Mobile Pairing",
                "移动端无缝配对",
                "行動端無縫配對",
            ),
        ),
        (
            WelcomeFeatureIcon::Path("icons/vibex/git-branch.svg"),
            locale::text(
                "Parallel Worktree Workspaces",
                "并行 Worktree 工作区",
                "並行 Worktree 工作區",
            ),
        ),
        (
            WelcomeFeatureIcon::Path("icons/vibex/directions.svg"),
            locale::text(
                "Shared Providers & Local Gateway",
                "共享供应商与本地网关",
                "共用供應商與本機閘道",
            ),
        ),
    ];

    let columns: usize = if content_width >= WELCOME_FEATURE_GRID_BREAKPOINT {
        2
    } else {
        1
    };

    let mut feature_rows: Vec<AnyElement> = Vec::new();
    for chunk in features.chunks(columns) {
        let mut row = h_flex().w_full().items_stretch().gap(px(7.0));
        for (icon, title) in chunk {
            let feature_icon = match icon {
                WelcomeFeatureIcon::Path(path) => Icon::default().path(*path),
                WelcomeFeatureIcon::Named(name) => Icon::new(name.clone()),
            };
            row = row.child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(38.0))
                    .items_center()
                    .gap(px(9.0))
                    .px(px(10.0))
                    .py(px(7.5))
                    .rounded(px(10.0))
                    .bg(module_bg)
                    .child(
                        div()
                            .size(px(24.0))
                            .rounded(px(6.5))
                            .flex_none()
                            .bg(tile_bg)
                            .border_1()
                            .border_color(tile_border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(feature_icon.size(px(13.0)).text_color(cx.theme().primary)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(*title),
                    ),
            );
        }
        for _ in chunk.len()..columns {
            row = row.child(div().flex_1().min_w_0());
        }
        feature_rows.push(row.into_any_element());
    }

    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(render_welcome_wordmark(cx))
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(24.0))
                                .line_height(px(30.0))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "Welcome to Vibex",
                                    "欢迎使用 Vibex",
                                    "歡迎使用 Vibex",
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(13.0))
                                .line_height(px(19.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "A native coding workbench designed for multi-agent workflows across desktop and mobile.",
                                    "专为桌面与移动端多 Agent 协作打造的原生 AI 编程工作台。",
                                    "專為桌面與行動端多 Agent 協作打造的原生 AI 程式工作台。",
                                )),
                        ),
                ),
        )
        .child(v_flex().w_full().gap(px(7.0)).children(feature_rows))
        .when(!show_showcase, |this| {
            this.child(
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "16+ Agents Supported",
                                "16+ Agent 支持",
                                "16+ Agent 支援",
                            )),
                    )
                    .child(render_agent_icon_marquee(page_plate, true, cx)),
            )
        })
        .into_any_element()
}

// ============================================================================
// Step 2: Appearance & Window
// ============================================================================

fn render_appearance_step(
    workbench: &VibexWorkbench,
    content_width: f32,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let strings = locale::strings(locale::current_locale());
    let appearance = &workbench.ui_state().appearance;
    let is_dark = cx.theme().is_dark();
    let close_behavior = workbench.ui_state().desktop_behavior.close_behavior;
    let picker_width = content_width.max(240.0);
    let side_by_side_close = content_width >= CLOSE_BEHAVIOR_GRID_BREAKPOINT;
    let entity = cx.weak_entity();

    let mode_picker = appearance_theme::theme_mode_picker(
        &appearance.theme_selection,
        appearance.theme,
        ThemeModeLabels {
            system: strings.system,
            light: strings.light,
            dark: strings.dark,
        },
        is_dark,
        picker_width,
        move |mode: ModelThemeMode, window, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.onboarding_set_theme(mode, window, cx);
            });
        },
    );

    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let opposite_mode = if is_dark {
        GpuiThemeMode::Light
    } else {
        GpuiThemeMode::Dark
    };
    let active_palette = resolve_selection(&appearance.theme_selection, active_mode);
    let opposite_palette = resolve_selection(&appearance.theme_selection, opposite_mode);

    let background_card = render_close_behavior_card(
        "onboarding-close-background",
        "icons/vibex/monitor.svg",
        CloseBehavior::RunInBackground,
        close_behavior == CloseBehavior::RunInBackground,
        locale::text("Run in background", "后台运行", "背景執行"),
        locale::text(
            "Keep Agents & mobile pairing live in tray",
            "托盘常驻，保持 Agent 与移动端在线",
            "常駐系統匣，保持 Agent 與行動端在線",
        ),
        side_by_side_close,
        cx,
    );
    let quit_card = render_close_behavior_card(
        "onboarding-close-quit",
        "icons/vibex/circle-slash.svg",
        CloseBehavior::Quit,
        close_behavior == CloseBehavior::Quit,
        locale::text("Quit completely", "直接退出", "直接結束"),
        locale::text(
            "Exit Vibex when closing the window",
            "关闭主窗口时完全退出应用",
            "關閉主視窗時完全結束應用程式",
        ),
        side_by_side_close,
        cx,
    );

    let close_options: AnyElement = if side_by_side_close {
        h_flex()
            .w_full()
            .items_stretch()
            .gap(px(8.0))
            .child(background_card)
            .child(quit_card)
            .into_any_element()
    } else {
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(background_card)
            .child(quit_card)
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap(px(18.0))
        .child(render_step_heading(
            locale::text("APPEARANCE", "外观与窗口", "外觀與視窗"),
            locale::text(
                "Make Vibex yours",
                "定制你的工作台外观",
                "自訂你的工作台外觀",
            ),
            locale::text(
                "Pick a color mode and palette. Every change applies across the window live.",
                "选择明暗模式与配色方案，整个窗口会实时呈现切换效果。",
                "選擇明暗模式與配色方案，整個視窗會即時呈現切換效果。",
            ),
            cx,
        ))
        .child(mode_picker)
        .child(
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(if is_dark {
                                    locale::text("Dark palette", "深色配色", "深色配色")
                                } else {
                                    locale::text("Light palette", "浅色配色", "淺色配色")
                                }),
                        )
                        .child(render_opposite_palette_dropdown(
                            opposite_mode,
                            &opposite_palette,
                            cx,
                        )),
                )
                .child(render_palette_grid(
                    active_mode,
                    &active_palette.id,
                    content_width,
                    workbench.onboarding.show_all_palettes,
                    cx,
                )),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(strings.close_behavior),
                )
                .child(close_options),
        )
        .into_any_element()
}

fn render_opposite_palette_dropdown(
    mode: GpuiThemeMode,
    selected: &ThemeDefinition,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let entity = cx.weak_entity();
    let selected_id = selected.id.to_string();
    let label_prefix = match mode {
        GpuiThemeMode::Light => locale::text("Light", "浅色", "淺色"),
        GpuiThemeMode::Dark => locale::text("Dark", "深色", "深色"),
    };
    let accent = theme::semantic_color_for(selected, "sidebar-primary");
    let bg = theme::semantic_color_for(selected, "background");

    Button::new("onboarding-opposite-palette-menu")
        .xsmall()
        .ghost()
        .child(
            h_flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .w(px(14.0))
                        .h(px(10.0))
                        .rounded(px(3.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(cx.theme().border)
                        .flex()
                        .flex_row()
                        .bg(bg)
                        .child(div().flex_1().h_full().bg(bg))
                        .child(div().w(px(4.0)).h_full().bg(accent)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{label_prefix}: {}", selected.name)),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(11.0))
                        .text_color(cx.theme().muted_foreground),
                ),
        )
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.min_w(px(180.0));
            for def in themes_for(mode) {
                let entity = entity.clone();
                let theme_id = def.id.to_string();
                let checked = def.id.as_ref() == selected_id.as_str();
                menu = menu.item(
                    PopupMenuItem::new(def.name.clone())
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.onboarding_set_theme_variant(mode, &theme_id, window, cx);
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn visible_onboarding_palettes(
    all_themes: &[std::sync::Arc<ThemeDefinition>],
    selected_id: &str,
    collapsed_limit: usize,
    expanded: bool,
) -> Vec<std::sync::Arc<ThemeDefinition>> {
    if expanded || all_themes.len() <= collapsed_limit {
        return all_themes.to_vec();
    }
    if collapsed_limit == 0 {
        return Vec::new();
    }
    match all_themes.iter().position(|def| def.id == selected_id) {
        Some(pos) if pos >= collapsed_limit => {
            let mut visible = all_themes[..collapsed_limit - 1].to_vec();
            visible.push(all_themes[pos].clone());
            visible
        }
        _ => all_themes[..collapsed_limit].to_vec(),
    }
}

fn render_palette_grid(
    mode: GpuiThemeMode,
    selected_id: &str,
    content_width: f32,
    expanded: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let surface = theme::module_surface(is_dark);
    let hover_surface = surface.blend(theme::hover_wash(is_dark));
    let primary = cx.theme().primary;
    let ring = cx.theme().ring;

    let all_themes: Vec<std::sync::Arc<ThemeDefinition>> = themes_for(mode).collect();
    let columns: usize = if content_width >= 390.0 { 3 } else { 2 };
    let collapsed_limit = columns * PALETTE_COLLAPSED_ROWS;
    let visible_themes =
        visible_onboarding_palettes(&all_themes, selected_id, collapsed_limit, expanded);
    let has_more = all_themes.len() > collapsed_limit;
    let hidden_count = all_themes.len().saturating_sub(collapsed_limit);

    let mut rows: Vec<AnyElement> = Vec::new();
    for chunk in visible_themes.chunks(columns) {
        let mut row = h_flex().w_full().items_stretch().gap(px(7.0));
        for def in chunk {
            let selected = def.id == selected_id;
            let theme_id = def.id.to_string();
            let bg = theme::semantic_color_for(def, "background");
            let card = theme::semantic_color_for(def, "card");
            let accent = theme::semantic_color_for(def, "sidebar-primary");
            let swatch_border = theme::semantic_color_for(def, "border");
            let tile_bg = if selected {
                primary.opacity(if is_dark { 0.14 } else { 0.08 })
            } else {
                surface
            };

            row = row.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "onboarding-palette-{mode:?}-{}",
                        def.id
                    )))
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.0))
                    .px(px(9.0))
                    .py(px(7.5))
                    .rounded(px(9.0))
                    .bg(tile_bg)
                    .border_1()
                    .border_color(if selected {
                        primary
                    } else {
                        gpui::transparent_black()
                    })
                    .when(!selected, |this| {
                        this.hover(move |style| style.bg(hover_surface))
                    })
                    .focusable()
                    .tab_stop(true)
                    .role(Role::RadioButton)
                    .aria_label(def.name.clone())
                    .aria_selected(selected)
                    .focus_visible(move |style| style.border_color(ring))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.onboarding_set_theme_variant(mode, &theme_id, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(20.0))
                            .h(px(13.0))
                            .flex_none()
                            .rounded(px(3.5))
                            .overflow_hidden()
                            .border_1()
                            .border_color(swatch_border)
                            .flex()
                            .flex_row()
                            .bg(bg)
                            .child(div().w(px(6.0)).h_full().bg(bg))
                            .child(div().flex_1().h_full().bg(card))
                            .child(div().w(px(4.5)).h_full().bg(accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .when(selected, |this| {
                                this.font_semibold().text_color(cx.theme().foreground)
                            })
                            .when(!selected, |this| {
                                this.font_medium().text_color(cx.theme().muted_foreground)
                            })
                            .child(def.name.clone()),
                    )
                    .when(selected, |this| {
                        this.child(
                            Icon::new(IconName::Check)
                                .size(px(11.0))
                                .flex_none()
                                .text_color(primary),
                        )
                    }),
            );
        }
        // Keep trailing rows aligned to the exact same column grid.
        for _ in chunk.len()..columns {
            row = row.child(div().flex_1().min_w_0());
        }
        rows.push(row.into_any_element());
    }

    v_flex()
        .w_full()
        .gap(px(7.0))
        .children(rows)
        .when(has_more, |this| {
            let toggle_label = if expanded {
                locale::text("Show fewer palettes", "收起更多配色", "收起更多配色").to_string()
            } else {
                match locale::current_locale() {
                    locale::ResolvedLocale::ZhCn => format!("展开其余 {hidden_count} 套配色"),
                    locale::ResolvedLocale::ZhTw => format!("展開其餘 {hidden_count} 套配色"),
                    locale::ResolvedLocale::En => format!("Show {hidden_count} more palettes"),
                    other => vibex_ui::locale_copy::fill(
                        other.shared(),
                        "Show {count} more palettes",
                        &[("count", hidden_count.to_string())],
                    ),
                }
            };
            this.child(
                Button::new("onboarding-toggle-more-palettes")
                    .xsmall()
                    .ghost()
                    .w_full()
                    .icon(if expanded {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .label(toggle_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.onboarding.show_all_palettes = !this.onboarding.show_all_palettes;
                        cx.notify();
                    })),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_close_behavior_card(
    id: &'static str,
    icon_path: &'static str,
    behavior: CloseBehavior,
    selected: bool,
    title: &'static str,
    description: &'static str,
    flex_fill: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let surface = theme::module_surface(is_dark);
    let tile_bg = theme::module_tile_surface(is_dark);
    let hover_surface = surface.blend(theme::hover_wash(is_dark));
    let primary = cx.theme().primary;
    let ring = cx.theme().ring;

    let bg = if selected {
        primary.opacity(if is_dark { 0.13 } else { 0.08 })
    } else {
        surface
    };

    v_flex()
        .id(id)
        .when(flex_fill, |this| this.flex_1().min_w_0())
        .when(!flex_fill, |this| this.w_full())
        .gap(px(6.0))
        .p(px(12.0))
        .rounded(px(11.0))
        .bg(bg)
        .border_1()
        .border_color(if selected {
            primary
        } else {
            gpui::transparent_black()
        })
        .when(!selected, |this| {
            this.hover(move |style| style.bg(hover_surface))
        })
        .focusable()
        .tab_stop(true)
        .role(Role::RadioButton)
        .aria_label(title)
        .aria_selected(selected)
        .focus_visible(move |style| style.border_color(ring))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.onboarding_set_close_behavior(behavior, cx);
        }))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_w_0()
                        .child(
                            div()
                                .size(px(24.0))
                                .rounded(px(6.5))
                                .flex_none()
                                .bg(if selected {
                                    primary.opacity(if is_dark { 0.22 } else { 0.14 })
                                } else {
                                    tile_bg
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::default().path(icon_path).size(px(13.0)).text_color(
                                    if selected {
                                        primary
                                    } else {
                                        cx.theme().muted_foreground
                                    },
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(title),
                        ),
                )
                .when(selected, |this| {
                    this.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(primary),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(16.0))
                .text_color(cx.theme().muted_foreground)
                .child(description),
        )
        .into_any_element()
}

// ============================================================================
// Step 3: Coding Agents
// ============================================================================

fn render_agents_step(workbench: &VibexWorkbench, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let module_bg = theme::module_surface(is_dark);
    let agents = workbench.onboarding_agent_snapshots();
    let (primary, secondary) = partition_onboarding_agents(agents);
    let show_all = workbench.onboarding.show_all_agents;
    let refreshing = workbench.onboarding.refreshing_agents;
    let proxy_mode = workbench.ui_state().network_proxy.mode;
    let ready_count = count_ready_onboarding_agents(workbench, agents);

    let status_pill = if ready_count > 0 {
        h_flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(4.0))
            .rounded_full()
            .bg(cx.theme().success.opacity(0.14))
            .text_size(px(11.5))
            .font_medium()
            .text_color(cx.theme().success)
            .child(div().size(px(6.0)).rounded_full().bg(cx.theme().success))
            .child(format_ready_agents_count(ready_count))
    } else {
        h_flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(4.0))
            .rounded_full()
            .bg(module_bg)
            .text_size(px(11.5))
            .font_medium()
            .text_color(cx.theme().muted_foreground)
            .child(locale::text("Optional setup", "可稍后配置", "可稍後設定"))
    };

    let visible_agents: Vec<&AgentSnapshotEntry> = if show_all {
        primary.iter().chain(secondary.iter()).copied().collect()
    } else {
        primary
    };

    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(render_step_heading(
            locale::text("CODING AGENTS", "编程 AGENT", "程式 AGENT"),
            locale::text("Connect your Agents", "连接编程 Agent", "連線程式 Agent"),
            locale::text(
                "Vibex detects local CLIs automatically. Install or sign in now, or continue without setting up an Agent.",
                "Vibex 会自动检测本机已安装的 CLI。现在一键安装或配置，也可以直接进入工作台后再说。",
                "Vibex 會自動偵測本機已安裝的 CLI。現在一鍵安裝或設定，也可以直接進入工作台後再說。",
            ),
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(status_pill)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new("onboarding-proxy-button")
                                .xsmall()
                                .ghost()
                                .icon(Icon::default().path("icons/vibex/plug-zap.svg"))
                                .label(if proxy_mode == NetworkProxyMode::Custom {
                                    locale::text("Proxy (Custom)", "代理（自定义）", "代理（自訂）")
                                } else {
                                    locale::text("Proxy", "代理", "代理")
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    open_onboarding_proxy_dialog(this, window, cx);
                                })),
                        )
                        .child(
                            Button::new("onboarding-refresh-agents")
                                .xsmall()
                                .ghost()
                                .disabled(refreshing)
                                .icon(crate::theme::refresh_icon())
                                .label(if refreshing {
                                    locale::text("Checking", "检测中", "偵測中")
                                } else {
                                    locale::text("Refresh", "刷新", "重新整理")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding_refresh_agents(cx);
                                })),
                        ),
                ),
        )
        .child(if visible_agents.is_empty() {
            h_flex()
                .w_full()
                .py(px(26.0))
                .px(px(16.0))
                .rounded(px(12.0))
                .bg(module_bg)
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(Spinner::new().small().color(cx.theme().primary))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Detecting installed Agents",
                            "正在检测本机已安装的 Agent",
                            "正在偵測本機已安裝的 Agent",
                        )),
                )
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap(px(8.0))
                .children(
                    visible_agents
                        .into_iter()
                        .map(|agent| render_agent_card(workbench, agent, cx)),
                )
                .when(!secondary.is_empty(), |this| {
                    let count = secondary.len();
                    this.child(
                        Button::new("onboarding-toggle-more-agents")
                            .xsmall()
                            .ghost()
                            .w_full()
                            .icon(if show_all {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .label(if show_all {
                                locale::text("Show fewer", "收起更多", "收起更多").to_string()
                            } else {
                                match locale::current_locale() {
                                    locale::ResolvedLocale::ZhCn => {
                                        format!("展开更多 Agent（{count}）")
                                    }
                                    locale::ResolvedLocale::ZhTw => {
                                        format!("展開更多 Agent（{count}）")
                                    }
                                    locale::ResolvedLocale::En => {
                                        format!("Show {count} more Agents")
                                    }
                                    other => vibex_ui::locale_copy::fill(
                                        other.shared(),
                                        "Show {count} more Agents",
                                        &[("count", count.to_string())],
                                    ),
                                }
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding.show_all_agents = !this.onboarding.show_all_agents;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element()
        })
        .into_any_element()
}

fn count_ready_onboarding_agents(
    workbench: &VibexWorkbench,
    agents: &[AgentSnapshotEntry],
) -> usize {
    agents
        .iter()
        .filter(|agent| {
            let installing = workbench
                .onboarding
                .installing_agent_ids
                .contains(agent.id.as_str());
            matches!(
                agent_readiness_status(agent, installing),
                OnboardingAgentStatus::Ready | OnboardingAgentStatus::Installed
            )
        })
        .count()
}

fn render_agent_card(
    workbench: &VibexWorkbench,
    agent: &AgentSnapshotEntry,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let agent_id_str = agent.id.as_str().to_string();
    let installing_locally = workbench
        .onboarding
        .installing_agent_ids
        .contains(&agent_id_str);
    let local_error = workbench
        .onboarding
        .agent_install_errors
        .get(&agent_id_str)
        .cloned();
    let status = agent_readiness_status(agent, installing_locally);
    let can_local_install = workbench.onboarding_is_local_authority();
    let is_dark = cx.theme().is_dark();
    let surface = theme::module_surface(is_dark);
    let hover_surface = surface.blend(theme::hover_wash(is_dark));
    let tile_bg = theme::module_tile_surface(is_dark);
    let tile_border = cx.theme().border.opacity(if is_dark { 0.48 } else { 0.68 });

    let installed_version = agent
        .managed_install
        .installed_version
        .as_deref()
        .filter(|v| !v.trim().is_empty());

    let subtitle = if let Some(err) = local_error.as_deref() {
        err.to_string()
    } else if matches!(status, OnboardingAgentStatus::Installing) {
        locale::text(
            "Installing managed runtime",
            "正在安装托管运行时",
            "正在安裝託管執行環境",
        )
        .to_string()
    } else if let Some(version) = installed_version {
        if matches!(status, OnboardingAgentStatus::Ready) {
            format!("v{}", version.trim_start_matches('v'))
        } else {
            format!(
                "v{} · {}",
                version.trim_start_matches('v'),
                locale::text("Sign in to use", "需登录或配置", "需登入或設定")
            )
        }
    } else {
        match status {
            OnboardingAgentStatus::Ready => {
                locale::text("Ready to use", "已就绪", "已就緒").to_string()
            }
            OnboardingAgentStatus::Installed => locale::text(
                "Installed · Needs sign-in",
                "已安装 · 待配置",
                "已安裝 · 待設定",
            )
            .to_string(),
            OnboardingAgentStatus::Installable => {
                locale::text("One-click managed install", "支持一键安装", "支援一鍵安裝")
                    .to_string()
            }
            OnboardingAgentStatus::Failed => agent
                .managed_install
                .last_error_message
                .clone()
                .unwrap_or_else(|| {
                    locale::text(
                        "Install failed · Retry",
                        "安装失败 · 可重试",
                        "安裝失敗 · 可重試",
                    )
                    .to_string()
                }),
            OnboardingAgentStatus::ExternalMissing => {
                locale::text("Not installed locally", "尚未安装", "尚未安裝").to_string()
            }
            OnboardingAgentStatus::Installing => {
                locale::text("Installing", "正在安装", "正在安裝").to_string()
            }
        }
    };

    let trailing: AnyElement = match status {
        OnboardingAgentStatus::Ready => h_flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .px(px(9.0))
            .py(px(3.5))
            .rounded_full()
            .bg(cx.theme().success.opacity(0.14))
            .text_size(px(11.5))
            .font_medium()
            .text_color(cx.theme().success)
            .child(div().size(px(5.5)).rounded_full().bg(cx.theme().success))
            .child(locale::text("Ready", "就绪", "就緒"))
            .into_any_element(),
        OnboardingAgentStatus::Installed => {
            let agent_id_for_auth = agent.id.clone();
            Button::new(SharedString::from(format!(
                "onboarding-agent-config-{agent_id_str}"
            )))
            .xsmall()
            .outline()
            .label(locale::text("Configure", "去配置", "去設定"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.suspend_onboarding_for_agent_config(agent_id_for_auth.clone(), window, cx);
            }))
            .into_any_element()
        }
        OnboardingAgentStatus::Installing => h_flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .px(px(9.0))
            .py(px(3.5))
            .rounded_full()
            .bg(cx.theme().primary.opacity(0.12))
            .text_size(px(11.5))
            .font_medium()
            .text_color(cx.theme().primary)
            .child(Spinner::new().small().color(cx.theme().primary))
            .child(locale::text("Installing", "安装中", "安裝中"))
            .into_any_element(),
        OnboardingAgentStatus::Installable | OnboardingAgentStatus::Failed => {
            if can_local_install {
                let agent_id_for_install = agent.id.clone();
                let label = if status == OnboardingAgentStatus::Failed {
                    locale::text("Retry", "重试", "重試")
                } else {
                    locale::text("Install", "安装", "安裝")
                };
                Button::new(SharedString::from(format!(
                    "onboarding-agent-install-{agent_id_str}"
                )))
                .xsmall()
                .outline()
                .icon(Icon::default().path("icons/vibex/download.svg"))
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding_install_managed_agent(
                        agent_id_for_install.as_str().to_string(),
                        cx,
                    );
                }))
                .into_any_element()
            } else {
                render_agent_external_guide_button(agent, cx)
            }
        }
        OnboardingAgentStatus::ExternalMissing => render_agent_external_guide_button(agent, cx),
    };

    let card_border = match status {
        OnboardingAgentStatus::Ready => {
            cx.theme()
                .success
                .opacity(if is_dark { 0.34 } else { 0.42 })
        }
        OnboardingAgentStatus::Failed => cx.theme().danger.opacity(0.45),
        _ => gpui::transparent_black(),
    };

    h_flex()
        .id(SharedString::from(format!(
            "onboarding-agent-row-{agent_id_str}"
        )))
        .w_full()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(10.5))
        .rounded(px(12.0))
        .bg(surface)
        .border_1()
        .border_color(card_border)
        .hover(move |style| style.bg(hover_surface))
        .child(
            div()
                .size(px(34.0))
                .rounded(px(9.0))
                .flex_none()
                .bg(tile_bg)
                .border_1()
                .border_color(tile_border)
                .flex()
                .items_center()
                .justify_center()
                .child(assets::agent_brand_icon(
                    &agent_id_str,
                    px(17.5),
                    Some(cx.theme().foreground),
                )),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(agent.label.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(
                            if local_error.is_some() || status == OnboardingAgentStatus::Failed {
                                cx.theme().danger
                            } else {
                                cx.theme().muted_foreground
                            },
                        )
                        .truncate()
                        .child(subtitle),
                ),
        )
        .child(trailing)
        .into_any_element()
}

fn render_agent_external_guide_button(
    agent: &AgentSnapshotEntry,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let agent_id_str = agent.id.as_str();
    match agent_install_url(agent) {
        Some(install_url) => {
            let install_url = install_url.to_string();
            Button::new(SharedString::from(format!(
                "onboarding-agent-guide-{agent_id_str}"
            )))
            .xsmall()
            .ghost()
            .icon(IconName::ExternalLink)
            .label(locale::text("Guide", "指南", "指南"))
            .on_click(cx.listener(move |_this, _, window, cx| {
                match vibex_desktop_runtime::validate_external_open_url(&install_url) {
                    Ok(valid) => cx.open_url(&valid.url),
                    Err(_) => {
                        hint_layer::push(
                            window,
                            hint_notification(
                                NotificationType::Warning,
                                locale::text(
                                    "Install link could not be opened safely.",
                                    "无法安全打开该安装链接。",
                                    "無法安全開啟該安裝連結。",
                                ),
                            ),
                            cx,
                        );
                    }
                }
            }))
            .into_any_element()
        }
        None => div()
            .text_size(px(11.5))
            .text_color(cx.theme().muted_foreground)
            .child(locale::text("Not found", "未检测到", "未偵測到"))
            .into_any_element(),
    }
}

// ============================================================================
// Step 4: Workspace & Launch
// ============================================================================

fn render_workspace_step(
    workbench: &VibexWorkbench,
    show_showcase: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let selected_path = workbench.onboarding.selected_workspace_path.as_deref();
    let open_pairing = workbench.onboarding.open_pairing_after_finish;
    let is_local = workbench.onboarding_is_local_authority();

    let history_section = is_local
        .then(|| render_compact_history_card(workbench, cx))
        .flatten();

    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(render_step_heading(
            locale::text("WORKSPACE", "工作区", "工作區"),
            locale::text("Ready to launch", "准备就绪，开始使用", "準備就緒，開始使用"),
            locale::text(
                "Pick a project folder to open right away, or jump straight into a blank workbench.",
                "可选一个项目目录立即打开，也可以留空直接进入空白工作台。",
                "可選一個專案目錄立即開啟，也可以留空直接進入空白工作台。",
            ),
            cx,
        ))
        .child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(render_workspace_folder_card(selected_path, cx))
                .when_some(history_section, |this, section| this.child(section))
                .child(render_mobile_pairing_card(open_pairing, cx)),
        )
        .when(!show_showcase, |this| {
            this.child(render_compact_setup_summary(workbench, cx))
        })
        .into_any_element()
}

fn render_workspace_folder_card(
    selected_path: Option<&str>,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let has_path = selected_path.is_some();
    let surface = theme::module_surface(is_dark);
    let tile_bg = theme::module_tile_surface(is_dark);
    let tile_border = cx.theme().border.opacity(if is_dark { 0.45 } else { 0.68 });
    let primary = cx.theme().primary;

    h_flex()
        .w_full()
        .items_center()
        .gap(px(12.0))
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(if has_path {
            primary.opacity(if is_dark { 0.12 } else { 0.07 })
        } else {
            surface
        })
        .border_1()
        .border_color(if has_path {
            primary.opacity(0.65)
        } else {
            gpui::transparent_black()
        })
        .child(
            div()
                .size(px(36.0))
                .rounded(px(9.0))
                .flex_none()
                .bg(if has_path {
                    primary.opacity(if is_dark { 0.22 } else { 0.14 })
                } else {
                    tile_bg
                })
                .border_1()
                .border_color(if has_path {
                    primary.opacity(0.35)
                } else {
                    tile_border
                })
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(17.0))
                        .text_color(if has_path {
                            primary
                        } else {
                            cx.theme().foreground.opacity(0.84)
                        }),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(match selected_path {
                            Some(path) => folder_display_name(path),
                            None => locale::text(
                                "Project folder (optional)",
                                "项目目录（可选）",
                                "專案目錄（可選）",
                            )
                            .to_string(),
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(match selected_path {
                            Some(path) => path.to_string(),
                            None => locale::text(
                                "Skip to start directly with an empty workbench",
                                "留空将直接进入空白工作台",
                                "留空將直接進入空白工作台",
                            )
                            .to_string(),
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .when(has_path, |this| {
                    this.child(
                        Button::new("onboarding-clear-folder")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip(locale::text("Clear folder", "清除目录", "清除目錄"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding.selected_workspace_path = None;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    Button::new("onboarding-choose-folder")
                        .xsmall()
                        .outline()
                        .label(if has_path {
                            locale::text("Change", "更换", "更換")
                        } else {
                            locale::text("Choose", "选择", "選擇")
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.onboarding_open_directory_picker(window, cx);
                        })),
                ),
        )
        .into_any_element()
}

fn render_compact_history_card(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    let is_dark = cx.theme().is_dark();
    let surface = theme::module_surface(is_dark);
    let tile_bg = theme::module_tile_surface(is_dark);
    let primary = cx.theme().primary;

    match &workbench.onboarding.history_scan {
        OnboardingHistoryScanState::Idle | OnboardingHistoryScanState::Failed(_) => None,
        OnboardingHistoryScanState::Scanning => Some(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(surface)
                .child(Spinner::new().small().color(primary))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Scanning local CLI history",
                            "正在扫描本机 CLI 历史会话",
                            "正在掃描本機 CLI 歷史會話",
                        )),
                )
                .into_any_element(),
        ),
        OnboardingHistoryScanState::Ready(scan) => {
            let importable_folders: Vec<(&str, usize)> = scan
                .folders
                .iter()
                .filter_map(|folder| {
                    let count = folder
                        .sessions
                        .iter()
                        .filter(|session| session.status == LocalHistoryImportStatus::New)
                        .count();
                    (count > 0).then_some((folder.workspace_root.as_str(), count))
                })
                .collect();
            if importable_folders.is_empty() {
                return None;
            }
            let total_new: usize = importable_folders.iter().map(|(_, count)| *count).sum();
            let preview_folders: Vec<(String, usize)> = importable_folders
                .into_iter()
                .take(HISTORY_PREVIEW_FOLDER_LIMIT)
                .map(|(root, count)| (root.to_string(), count))
                .collect();

            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(surface)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(9.0))
                                    .child(
                                        Icon::default()
                                            .path("icons/vibex/import.svg")
                                            .size(px(15.0))
                                            .text_color(primary),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(match locale::current_locale() {
                                                locale::ResolvedLocale::ZhCn => {
                                                    format!("导入本机历史（发现 {total_new} 条）")
                                                }
                                                locale::ResolvedLocale::ZhTw => {
                                                    format!("匯入本機歷史（發現 {total_new} 筆）")
                                                }
                                                locale::ResolvedLocale::En => format!(
                                                    "Import local history ({total_new} found)"
                                                ),
                                                other => vibex_ui::locale_copy::fill(
                                                    other.shared(),
                                                    "Import local history ({count} found)",
                                                    &[("count", total_new.to_string())],
                                                ),
                                            }),
                                    ),
                            )
                            .child(
                                Button::new("onboarding-history-review-all")
                                    .xsmall()
                                    .ghost()
                                    .label(locale::text("Review all", "查看全部", "檢視全部"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.onboarding_open_history_import_dialog(window, cx);
                                    })),
                            ),
                    )
                    .child(v_flex().w_full().gap(px(6.0)).children(
                        preview_folders.into_iter().map(|(root, count)| {
                            let checked = workbench
                                .onboarding
                                .selected_history_folders
                                .contains(&root);
                            let root_for_toggle = root.clone();
                            let label = folder_display_name(&root);

                            h_flex()
                                .id(SharedString::from(format!(
                                    "onboarding-history-folder-{root}"
                                )))
                                .w_full()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(8.0))
                                .bg(if checked {
                                    primary.opacity(if is_dark { 0.14 } else { 0.08 })
                                } else {
                                    tile_bg
                                })
                                .border_1()
                                .border_color(if checked {
                                    primary.opacity(0.45)
                                } else {
                                    gpui::transparent_black()
                                })
                                .child(
                                    Checkbox::new(SharedString::from(format!(
                                        "onboarding-history-check-{root}"
                                    )))
                                    .small()
                                    .checked(checked)
                                    .on_click(cx.listener(move |this, is_checked, _, cx| {
                                        if *is_checked {
                                            this.onboarding
                                                .selected_history_folders
                                                .insert(root_for_toggle.clone());
                                        } else {
                                            this.onboarding
                                                .selected_history_folders
                                                .remove(&root_for_toggle);
                                        }
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.0))
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .truncate()
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(match locale::current_locale() {
                                            locale::ResolvedLocale::ZhCn => format!("{count} 条"),
                                            locale::ResolvedLocale::ZhTw => format!("{count} 筆"),
                                            locale::ResolvedLocale::Ja => format!("{count} 件"),
                                            locale::ResolvedLocale::Ko => format!("{count}개"),
                                            _ => format!("{count}"),
                                        }),
                                )
                                .into_any_element()
                        }),
                    ))
                    .into_any_element(),
            )
        }
    }
}

fn render_mobile_pairing_card(open_pairing: bool, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let surface = theme::module_surface(is_dark);
    let tile_bg = theme::module_tile_surface(is_dark);
    let tile_border = cx.theme().border.opacity(if is_dark { 0.45 } else { 0.68 });
    let primary = cx.theme().primary;

    h_flex()
        .w_full()
        .items_center()
        .gap(px(12.0))
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(if open_pairing {
            primary.opacity(if is_dark { 0.12 } else { 0.07 })
        } else {
            surface
        })
        .border_1()
        .border_color(if open_pairing {
            primary.opacity(0.65)
        } else {
            gpui::transparent_black()
        })
        .child(
            div()
                .size(px(36.0))
                .rounded(px(9.0))
                .flex_none()
                .bg(if open_pairing {
                    primary.opacity(if is_dark { 0.22 } else { 0.14 })
                } else {
                    tile_bg
                })
                .border_1()
                .border_color(if open_pairing {
                    primary.opacity(0.35)
                } else {
                    tile_border
                })
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::default()
                        .path("icons/vibex/smartphone.svg")
                        .size(px(17.0))
                        .text_color(if open_pairing {
                            primary
                        } else {
                            cx.theme().foreground.opacity(0.84)
                        }),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "Pair Vibex Mobile after setup",
                            "完成后配对 Vibex 移动端",
                            "完成後配對 Vibex 行動端",
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Open QR pairing once you enter the workbench",
                            "进入工作台后自动打开二维码配对",
                            "進入工作台後自動開啟 QR 配對",
                        )),
                ),
        )
        .child(
            Switch::new("onboarding-pair-mobile-switch")
                .checked(open_pairing)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.onboarding.open_pairing_after_finish = *checked;
                    cx.notify();
                })),
        )
        .into_any_element()
}

/// Compact summary fallback shown inside Step 4 only when the viewport is too
/// narrow for the right-hand Launchpad showcase pane.
fn render_compact_setup_summary(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let surface = theme::module_surface(is_dark);
    let hover_bg = surface.blend(theme::hover_wash(is_dark));
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = resolve_selection(
        &workbench.ui_state().appearance.theme_selection,
        active_mode,
    );
    let swatch_bg = theme::semantic_color_for(&palette, "background");
    let swatch_accent = theme::semantic_color_for(&palette, "sidebar-primary");
    let agents = workbench.onboarding_agent_snapshots();
    let ready_count = count_ready_onboarding_agents(workbench, agents);

    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            h_flex()
                .id("onboarding-summary-appearance")
                .items_center()
                .gap(px(6.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(surface)
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_onboarding_step(OnboardingStep::Appearance, cx);
                }))
                .child(
                    div()
                        .w(px(14.0))
                        .h(px(10.0))
                        .rounded(px(3.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(cx.theme().border)
                        .flex()
                        .flex_row()
                        .bg(swatch_bg)
                        .child(div().flex_1().h_full().bg(swatch_bg))
                        .child(div().w(px(4.0)).h_full().bg(swatch_accent)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(palette.name.clone()),
                ),
        )
        .child(
            h_flex()
                .id("onboarding-summary-agents")
                .items_center()
                .gap(px(6.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(surface)
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_onboarding_step(OnboardingStep::Agents, cx);
                }))
                .child(div().size(px(6.0)).rounded_full().bg(if ready_count > 0 {
                    cx.theme().success
                } else {
                    cx.theme().muted_foreground.opacity(0.45)
                }))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(format_ready_agents_label(ready_count)),
                ),
        )
        .into_any_element()
}

// ============================================================================
// Right Visual Showcase Pane (Step-Specific Live Previews)
// ============================================================================

fn render_showcase_pane(
    workbench: &VibexWorkbench,
    step: OnboardingStep,
    width: f32,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let page_plate = theme::page_plate(is_dark);
    let module_surface = theme::module_surface(is_dark);
    let pane_bg = mix(
        page_plate,
        module_surface,
        if is_dark { 0.80 } else { 0.90 },
    );
    let divider_color = cx.theme().border.opacity(if is_dark { 0.44 } else { 0.68 });
    let glow_top = cx
        .theme()
        .primary
        .opacity(if is_dark { 0.13 } else { 0.08 });
    let glow_clear = cx.theme().primary.opacity(0.0);

    let content = match step {
        OnboardingStep::Welcome => render_welcome_showcase(workbench, pane_bg, cx),
        OnboardingStep::Appearance => render_appearance_showcase(workbench, cx),
        OnboardingStep::Agents => render_agents_showcase(workbench, cx),
        OnboardingStep::Workspace => render_workspace_showcase(workbench, cx),
    };

    v_flex()
        .id("onboarding-showcase-pane")
        .relative()
        .w(px(width))
        .flex_none()
        .h_full()
        .bg(pane_bg)
        .border_l_1()
        .border_color(divider_color)
        .overflow_hidden()
        .child(
            // Soft diagonal accent illumination across the showcase canvas.
            div().absolute().inset_0().bg(linear_gradient(
                145.0,
                linear_color_stop(glow_top, 0.0),
                linear_color_stop(glow_clear, 0.62),
            )),
        )
        .child(
            v_flex()
                .relative()
                .size_full()
                .justify_center()
                .p(px(24.0))
                .child(content),
        )
        .into_any_element()
}

/// Step 1 showcase: rotating Desktop / Mobile / TUI surface preview +
/// segmented switcher + borderless synced caption + scrolling marquee of
/// all 16 Agents.
fn render_welcome_showcase(
    workbench: &VibexWorkbench,
    pane_bg: Hsla,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let active_surface = workbench.onboarding.welcome_showcase_surface;
    let is_dark = cx.theme().is_dark();
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = theme::active_theme(active_mode);
    let border = theme::semantic_color_for(&palette, "border");
    let muted_fg = cx.theme().muted_foreground;

    let preview = match active_surface {
        WelcomeShowcaseSurface::Desktop => render_welcome_desktop_preview(cx),
        WelcomeShowcaseSurface::Mobile => render_welcome_mobile_preview(cx),
        WelcomeShowcaseSurface::Tui => render_welcome_tui_preview(cx),
    };

    let surface_switcher = render_welcome_surface_switcher(active_surface, cx);
    let surface_caption = render_welcome_surface_caption(active_surface, cx);

    let ecosystem_strip = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_medium()
                .text_color(muted_fg)
                .child(locale::text(
                    "16+ Agents Supported",
                    "16+ Agent 支持",
                    "16+ Agent 支援",
                )),
        )
        .child(render_agent_icon_marquee(pane_bg, false, cx));

    v_flex()
        .size_full()
        .gap(px(12.0))
        .child(
            v_flex()
                .w_full()
                .flex_1()
                .justify_center()
                .gap(px(12.0))
                .child(
                    div()
                        .w_full()
                        .h(px(WELCOME_SHOWCASE_HEIGHT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(preview),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(surface_switcher)
                        .child(surface_caption),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(1.0))
                .bg(border.opacity(if is_dark { 0.34 } else { 0.50 })),
        )
        .child(ecosystem_strip)
        .into_any_element()
}

fn render_welcome_surface_switcher(
    active_surface: WelcomeShowcaseSurface,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let selected_index = WelcomeShowcaseSurface::ALL
        .iter()
        .position(|surface| *surface == active_surface)
        .unwrap_or(0);

    TabBar::new("onboarding-welcome-surface-switcher")
        .w_full()
        .segmented()
        .selected_index(selected_index)
        .on_click(cx.listener(|this, index: &usize, _, cx| {
            if let Some(&surface) = WelcomeShowcaseSurface::ALL.get(*index) {
                this.onboarding_select_welcome_surface(surface, cx);
            }
        }))
        .children(WelcomeShowcaseSurface::ALL.into_iter().map(|surface| {
            let active = surface == active_surface;
            let label = SharedString::from(surface.label());
            let debug_id = format!("onboarding-welcome-surface-{}", surface.id());

            Tab::new()
                .flex_1()
                .aria_label(label.clone())
                .debug_selector(move || debug_id.clone())
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.onboarding_hover_welcome_surface(surface, *hovered, cx);
                }))
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .child(
                            Icon::default()
                                .path(surface.icon_path())
                                .size(px(13.5))
                                .flex_none(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .when(active, |this| this.font_medium())
                                .child(label),
                        ),
                )
        }))
        .into_any_element()
}

fn render_welcome_surface_caption(active_surface: WelcomeShowcaseSurface, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let fg = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;

    v_flex()
        .id("onboarding-welcome-surface-caption")
        .w_full()
        .min_h(px(58.0))
        .px(px(4.0))
        .pt(px(1.0))
        .justify_start()
        .gap(px(4.5))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(fg)
                        .child(active_surface.headline()),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(fg.opacity(if is_dark { 0.08 } else { 0.055 }))
                        .text_size(px(10.0))
                        .font_medium()
                        .text_color(muted_fg)
                        .child(active_surface.platform_badge()),
                ),
        )
        .child(
            div()
                .w_full()
                .text_size(px(11.5))
                .line_height(px(17.5))
                .text_color(muted_fg)
                .child(active_surface.summary()),
        )
        .into_any_element()
}

fn render_welcome_desktop_preview(cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = theme::active_theme(active_mode);
    let bg = theme::semantic_color_for(&palette, "background");
    let sidebar = theme::semantic_color_for(&palette, "sidebar");
    let sidebar_accent = theme::semantic_color_for(&palette, "sidebar-accent");
    let card = theme::semantic_color_for(&palette, "card");
    let border = theme::semantic_color_for(&palette, "border");
    let primary = cx.theme().primary;
    let primary_fg = cx.theme().primary_foreground;
    let fg = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let success = cx.theme().success;
    let danger = cx.theme().danger;

    let skeleton_bar = |width_ratio: f32, height: f32, color: Hsla| {
        div()
            .w(relative(width_ratio))
            .h(px(height))
            .rounded_full()
            .bg(color)
    };

    let worked_label = format!("{} 12s", locale::text("Worked for", "工作了", "工作了"));

    // Mirrors real Vibex Desktop: full-height left sidebar reaching the top
    // chrome with no horizontal seam, workbench title bar with search/pair/
    // settings actions, unboxed timeline with "Worked for" process fold +
    // activity rail, composer + footer caption, and right Files/Git/Terminal
    // code workbench panel.
    h_flex()
        .w_full()
        .h_full()
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(border.opacity(if is_dark { 0.72 } else { 0.90 }))
        .shadow_md()
        .overflow_hidden()
        .child(
            // Left full-height sidebar (seamless under window chrome).
            v_flex()
                .w(px(86.0))
                .h_full()
                .flex_none()
                .bg(sidebar)
                .border_r_1()
                .border_color(border.opacity(0.65))
                .child(
                    // Sidebar window chrome: traffic dots + sidebar toggle + nav arrows.
                    h_flex()
                        .w_full()
                        .h(px(24.0))
                        .flex_none()
                        .px(px(7.0))
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(3.5))
                                .child(
                                    div()
                                        .size(px(5.5))
                                        .rounded_full()
                                        .bg(muted_fg.opacity(0.36)),
                                )
                                .child(
                                    div()
                                        .size(px(5.5))
                                        .rounded_full()
                                        .bg(muted_fg.opacity(0.26)),
                                )
                                .child(
                                    div()
                                        .size(px(5.5))
                                        .rounded_full()
                                        .bg(muted_fg.opacity(0.20)),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/sidebar-left.svg")
                                        .size(px(8.5))
                                        .text_color(muted_fg.opacity(0.8)),
                                )
                                .child(
                                    Icon::new(IconName::ArrowLeft)
                                        .size(px(7.5))
                                        .text_color(muted_fg.opacity(0.45)),
                                )
                                .child(
                                    Icon::new(IconName::ArrowRight)
                                        .size(px(7.5))
                                        .text_color(muted_fg.opacity(0.35)),
                                ),
                        ),
                )
                .child(
                    // Top sidebar navigation actions (New session, Providers, Usage).
                    v_flex()
                        .w_full()
                        .px(px(6.0))
                        .pt(px(2.0))
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(4.5))
                                .px(px(4.0))
                                .py(px(2.5))
                                .child(
                                    Icon::new(IconName::Plus)
                                        .size(px(8.0))
                                        .flex_none()
                                        .text_color(muted_fg),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(7.5))
                                        .text_color(fg.opacity(0.85))
                                        .child(locale::text(
                                            "New session",
                                            "新建会话",
                                            "新增工作階段",
                                        )),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(4.5))
                                .px(px(4.0))
                                .py(px(2.5))
                                .child(
                                    Icon::new(IconName::Settings)
                                        .size(px(8.0))
                                        .flex_none()
                                        .text_color(muted_fg),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(7.5))
                                        .text_color(muted_fg)
                                        .child(locale::text("Providers", "供应商", "供應商")),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(4.5))
                                .px(px(4.0))
                                .py(px(2.5))
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/activity.svg")
                                        .size(px(8.0))
                                        .flex_none()
                                        .text_color(muted_fg),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(7.5))
                                        .text_color(muted_fg)
                                        .child(locale::text(
                                            "Usage Statistics",
                                            "用量统计",
                                            "用量統計",
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .mx(px(7.0))
                        .my(px(4.5))
                        .h(px(1.0))
                        .flex_none()
                        .bg(border.opacity(0.55)),
                )
                .child(
                    // Projects section header + tree.
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .px(px(6.0))
                        .gap(px(3.0))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .px(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(7.0))
                                        .font_medium()
                                        .text_color(muted_fg.opacity(0.70))
                                        .child(locale::text("Projects", "项目", "專案")),
                                )
                                .child(
                                    Icon::new(IconName::Plus)
                                        .size(px(7.5))
                                        .text_color(muted_fg.opacity(0.65)),
                                ),
                        )
                        .child(
                            // Project folder row.
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .px(px(3.0))
                                .py(px(2.0))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/folder.svg")
                                                .size(px(8.5))
                                                .text_color(muted_fg),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(8.0))
                                                .font_medium()
                                                .text_color(fg.opacity(0.88))
                                                .child("vibex"),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(7.0))
                                        .text_color(muted_fg.opacity(0.65))
                                        .child("main"),
                                ),
                        )
                        .child(
                            // Nested session rows under the project.
                            v_flex()
                                .w_full()
                                .pl(px(4.0))
                                .gap(px(2.5))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(px(4.5))
                                        .px(px(4.5))
                                        .py(px(4.0))
                                        .rounded(px(5.0))
                                        .bg(sidebar_accent)
                                        .child(assets::agent_brand_icon(
                                            "claude",
                                            px(8.5),
                                            Some(fg),
                                        ))
                                        .child(div().flex_1().child(skeleton_bar(
                                            0.84,
                                            2.8,
                                            fg.opacity(0.68),
                                        )))
                                        .child(
                                            div()
                                                .size(px(4.0))
                                                .flex_none()
                                                .rounded_full()
                                                .bg(primary),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(px(4.5))
                                        .px(px(4.5))
                                        .py(px(3.5))
                                        .child(assets::agent_brand_icon(
                                            "codex",
                                            px(8.5),
                                            Some(muted_fg),
                                        ))
                                        .child(div().flex_1().child(skeleton_bar(
                                            0.72,
                                            2.5,
                                            muted_fg.opacity(0.40),
                                        ))),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(px(4.5))
                                        .px(px(4.5))
                                        .py(px(3.5))
                                        .child(assets::agent_brand_icon(
                                            "gemini",
                                            px(8.5),
                                            Some(muted_fg),
                                        ))
                                        .child(div().flex_1().child(skeleton_bar(
                                            0.56,
                                            2.5,
                                            muted_fg.opacity(0.30),
                                        ))),
                                ),
                        ),
                ),
        )
        .child(
            // Workbench main column: title bar + (timeline | right code panel).
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    // Workbench title bar (hairline starts past the sidebar).
                    h_flex()
                        .w_full()
                        .h(px(24.0))
                        .flex_none()
                        .px(px(8.0))
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .bg(bg)
                        .border_b_1()
                        .border_color(border.opacity(0.65))
                        .child(
                            h_flex()
                                .min_w_0()
                                .items_center()
                                .gap(px(3.5))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(8.5))
                                        .font_medium()
                                        .text_color(fg)
                                        .child("Fix auth guard"),
                                )
                                .child(
                                    Icon::new(IconName::Ellipsis)
                                        .size(px(8.0))
                                        .flex_none()
                                        .text_color(muted_fg.opacity(0.75)),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    Icon::new(IconName::Search)
                                        .size(px(8.5))
                                        .text_color(muted_fg),
                                )
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/smartphone.svg")
                                        .size(px(8.5))
                                        .text_color(muted_fg),
                                )
                                .child(
                                    Icon::new(IconName::Settings)
                                        .size(px(8.5))
                                        .text_color(muted_fg),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .child(
                            // Center conversation timeline + composer.
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .justify_between()
                                .px(px(8.0))
                                .py(px(7.0))
                                .gap(px(5.0))
                                .child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(6.0))
                                        .child(
                                            // Right-aligned user message bubble.
                                            h_flex().w_full().justify_end().child(
                                                v_flex()
                                                    .w(relative(0.78))
                                                    .gap(px(3.0))
                                                    .px(px(6.5))
                                                    .py(px(4.5))
                                                    .rounded(px(7.0))
                                                    .rounded_br(px(2.5))
                                                    .bg(sidebar_accent)
                                                    .child(skeleton_bar(
                                                        0.88,
                                                        2.8,
                                                        fg.opacity(0.58),
                                                    ))
                                                    .child(skeleton_bar(
                                                        0.52,
                                                        2.5,
                                                        muted_fg.opacity(0.45),
                                                    )),
                                            ),
                                        )
                                        .child(
                                            // Real Vibex turn working fold + activity rail + unboxed prose.
                                            v_flex()
                                                .w_full()
                                                .gap(px(4.0))
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .child(assets::agent_brand_icon(
                                                            "claude",
                                                            px(9.0),
                                                            Some(muted_fg),
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(px(8.0))
                                                                .font_medium()
                                                                .text_color(muted_fg)
                                                                .child(worked_label),
                                                        )
                                                        .child(
                                                            Icon::new(IconName::ChevronDown)
                                                                .size(px(8.0))
                                                                .text_color(muted_fg.opacity(0.7)),
                                                        ),
                                                )
                                                .child(
                                                    v_flex()
                                                        .w_full()
                                                        .ml(px(4.0))
                                                        .pl(px(5.5))
                                                        .border_l_1()
                                                        .border_color(border.opacity(0.75))
                                                        .gap(px(2.5))
                                                        .font_family(assets::BUNDLED_CODE_FAMILY)
                                                        .child(
                                                            div()
                                                                .text_size(px(7.5))
                                                                .text_color(muted_fg)
                                                                .truncate()
                                                                .child("read src/auth.rs"),
                                                        )
                                                        .child(
                                                            h_flex()
                                                                .items_center()
                                                                .gap(px(3.5))
                                                                .child(
                                                                    div()
                                                                        .text_size(px(7.5))
                                                                        .text_color(muted_fg)
                                                                        .child("edit auth.rs"),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(7.5))
                                                                        .font_semibold()
                                                                        .text_color(success)
                                                                        .child("+48"),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(7.5))
                                                                        .font_semibold()
                                                                        .text_color(danger)
                                                                        .child("-12"),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    // Unboxed assistant prose directly on background.
                                                    v_flex()
                                                        .w_full()
                                                        .pt(px(2.0))
                                                        .gap(px(3.5))
                                                        .child(skeleton_bar(
                                                            0.94,
                                                            2.8,
                                                            fg.opacity(0.42),
                                                        ))
                                                        .child(skeleton_bar(
                                                            0.70,
                                                            2.8,
                                                            muted_fg.opacity(0.38),
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    // Real Desktop composer card + footer caption.
                                    v_flex()
                                        .w_full()
                                        .gap(px(3.5))
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .gap(px(4.5))
                                                .px(px(6.5))
                                                .py(px(5.0))
                                                .rounded(px(8.0))
                                                .bg(card)
                                                .border_1()
                                                .border_color(border.opacity(0.8))
                                                .child(skeleton_bar(
                                                    0.60,
                                                    2.5,
                                                    muted_fg.opacity(0.30),
                                                ))
                                                .child(
                                                    h_flex()
                                                        .w_full()
                                                        .items_center()
                                                        .justify_between()
                                                        .child(
                                                            h_flex()
                                                                .items_center()
                                                                .gap(px(3.5))
                                                                .child(assets::agent_brand_icon(
                                                                    "claude",
                                                                    px(8.0),
                                                                    Some(fg.opacity(0.85)),
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .text_size(px(7.5))
                                                                        .text_color(muted_fg)
                                                                        .child("Sonnet"),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .size(px(14.0))
                                                                .rounded(px(4.5))
                                                                .bg(primary)
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(
                                                                    Icon::default()
                                                                        .path("icons/vibex/send.svg")
                                                                        .size(px(7.5))
                                                                        .text_color(primary_fg),
                                                                ),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            // Composer footer: agent + project left, terminal + usage ring right.
                                            h_flex()
                                                .w_full()
                                                .items_center()
                                                .justify_between()
                                                .px(px(2.0))
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(3.5))
                                                        .child(assets::agent_brand_icon(
                                                            "claude",
                                                            px(7.5),
                                                            Some(muted_fg.opacity(0.8)),
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(px(7.0))
                                                                .text_color(muted_fg.opacity(0.8))
                                                                .child("vibex"),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(4.5))
                                                        .child(
                                                            Icon::default()
                                                                .path(
                                                                    "icons/vibex/square-terminal.svg",
                                                                )
                                                                .size(px(8.0))
                                                                .text_color(muted_fg.opacity(0.75)),
                                                        )
                                                        .child(
                                                            div()
                                                                .size(px(8.0))
                                                                .rounded_full()
                                                                .border_1()
                                                                .border_color(primary.opacity(0.75)),
                                                        ),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            // Right Code Workbench panel (Files / Changes / Terminal).
                            v_flex()
                                .w(px(74.0))
                                .h_full()
                                .flex_none()
                                .border_l_1()
                                .border_color(border.opacity(0.60))
                                .bg(sidebar.opacity(0.45))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .h(px(20.0))
                                        .flex_none()
                                        .px(px(5.0))
                                        .items_center()
                                        .gap(px(5.0))
                                        .border_b_1()
                                        .border_color(border.opacity(0.55))
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/files.svg")
                                                .size(px(8.0))
                                                .text_color(muted_fg.opacity(0.7)),
                                        )
                                        .child(
                                            div()
                                                .px(px(3.5))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(primary.opacity(if is_dark {
                                                    0.18
                                                } else {
                                                    0.12
                                                }))
                                                .child(
                                                    Icon::default()
                                                        .path("icons/vibex/git-branch.svg")
                                                        .size(px(8.0))
                                                        .text_color(primary),
                                                ),
                                        )
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/square-terminal.svg")
                                                .size(px(8.0))
                                                .text_color(muted_fg.opacity(0.7)),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .flex_1()
                                        .min_h_0()
                                        .p(px(5.5))
                                        .gap(px(4.0))
                                        .font_family(assets::BUNDLED_CODE_FAMILY)
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(7.0))
                                                        .font_medium()
                                                        .text_color(fg)
                                                        .truncate()
                                                        .child("auth.rs"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(6.5))
                                                        .font_semibold()
                                                        .text_color(success)
                                                        .child("+48"),
                                                ),
                                        )
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .p(px(4.0))
                                                .rounded(px(4.5))
                                                .bg(bg.opacity(0.85))
                                                .border_1()
                                                .border_color(border.opacity(0.45))
                                                .gap(px(2.5))
                                                .child(skeleton_bar(0.76, 2.0, muted_fg.opacity(0.3)))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .px(px(2.5))
                                                        .py(px(1.5))
                                                        .rounded(px(2.0))
                                                        .bg(success.opacity(0.18))
                                                        .child(skeleton_bar(
                                                            0.85,
                                                            2.0,
                                                            success.opacity(0.75),
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .px(px(2.5))
                                                        .py(px(1.5))
                                                        .rounded(px(2.0))
                                                        .bg(success.opacity(0.18))
                                                        .child(skeleton_bar(
                                                            0.64,
                                                            2.0,
                                                            success.opacity(0.75),
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .px(px(2.5))
                                                        .py(px(1.5))
                                                        .rounded(px(2.0))
                                                        .bg(danger.opacity(0.16))
                                                        .child(skeleton_bar(
                                                            0.70,
                                                            2.0,
                                                            danger.opacity(0.75),
                                                        )),
                                                )
                                                .child(skeleton_bar(0.55, 2.0, muted_fg.opacity(0.28))),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(7.0))
                                                .text_color(muted_fg)
                                                .truncate()
                                                .child("mod.rs"),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .flex_none()
                                        .px(px(5.5))
                                        .py(px(4.0))
                                        .border_t_1()
                                        .border_color(border.opacity(0.55))
                                        .bg(bg.opacity(0.72))
                                        .items_center()
                                        .gap(px(3.0))
                                        .font_family(assets::BUNDLED_CODE_FAMILY)
                                        .child(
                                            div()
                                                .text_size(px(7.0))
                                                .text_color(muted_fg)
                                                .child("$"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(7.0))
                                                .text_color(success)
                                                .truncate()
                                                .child("test ✓"),
                                        ),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn render_welcome_mobile_preview(cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = theme::active_theme(active_mode);
    let bg = theme::semantic_color_for(&palette, "background");
    let sidebar_accent = theme::semantic_color_for(&palette, "sidebar-accent");
    let card = theme::semantic_color_for(&palette, "card");
    let muted = theme::semantic_color_for(&palette, "muted");
    let border = theme::semantic_color_for(&palette, "border");
    let primary = cx.theme().primary;
    let primary_fg = cx.theme().primary_foreground;
    let fg = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let success = cx.theme().success;
    let danger = cx.theme().danger;

    let bar = |width_ratio: f32, height: f32, color: Hsla| {
        div()
            .w(relative(width_ratio))
            .h(px(height))
            .rounded_full()
            .bg(color)
    };

    let worked_label = format!("{} 12s", locale::text("Worked for", "工作了", "工作了"));

    // Mirrors real Vibex Mobile (`crates/vibex-mobile-ui`):
    // floating 3-control header (round sessions button + floating title pill +
    // round workbench button with green terminal dot), unboxed timeline with
    // "Worked for" process rail, approval card, and 2-row prompt card.
    v_flex()
        .w(px(168.0))
        .h_full()
        .rounded(px(24.0))
        .bg(bg)
        .border_2()
        .border_color(border.opacity(if is_dark { 0.85 } else { 0.95 }))
        .shadow_md()
        .overflow_hidden()
        .child(
            // Status bar + Dynamic Island pill.
            h_flex()
                .w_full()
                .flex_none()
                .px(px(12.0))
                .pt(px(6.0))
                .pb(px(3.0))
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(8.0))
                        .font_semibold()
                        .text_color(fg.opacity(0.8))
                        .child("9:41"),
                )
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(9.0))
                        .rounded_full()
                        .bg(fg.opacity(if is_dark { 0.16 } else { 0.18 })),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(1.5))
                        .child(
                            div()
                                .w(px(2.0))
                                .h(px(3.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.65)),
                        )
                        .child(
                            div()
                                .w(px(2.0))
                                .h(px(5.0))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.75)),
                        )
                        .child(
                            div()
                                .w(px(2.0))
                                .h(px(6.5))
                                .rounded_full()
                                .bg(fg.opacity(0.75)),
                        ),
                ),
        )
        .child(
            // Floating 3-control mobile header.
            h_flex()
                .w_full()
                .flex_none()
                .px(px(8.0))
                .py(px(3.5))
                .items_center()
                .gap(px(5.0))
                .child(
                    // Left floating round sessions drawer button (hamburger glyph).
                    v_flex()
                        .size(px(20.0))
                        .flex_none()
                        .rounded_full()
                        .bg(card)
                        .border_1()
                        .border_color(border.opacity(0.75))
                        .shadow_xs()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .w(px(8.0))
                                .h(px(1.2))
                                .rounded_full()
                                .bg(fg.opacity(0.8)),
                        )
                        .child(
                            div()
                                .w(px(8.0))
                                .h(px(1.2))
                                .rounded_full()
                                .bg(fg.opacity(0.8)),
                        )
                        .child(
                            div()
                                .w(px(8.0))
                                .h(px(1.2))
                                .rounded_full()
                                .bg(fg.opacity(0.8)),
                        ),
                )
                .child(
                    // Center floating session title capsule pill.
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(20.0))
                        .px(px(7.0))
                        .rounded_full()
                        .bg(card)
                        .border_1()
                        .border_color(border.opacity(0.75))
                        .shadow_xs()
                        .items_center()
                        .justify_center()
                        .gap(px(3.5))
                        .child(div().size(px(4.5)).flex_none().rounded_full().bg(primary))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(8.5))
                                .font_semibold()
                                .text_color(fg)
                                .child("Fix auth"),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(8.0))
                                .flex_none()
                                .text_color(muted_fg),
                        ),
                )
                .child(
                    // Right floating round workbench button with active terminal dot.
                    div()
                        .relative()
                        .size(px(20.0))
                        .flex_none()
                        .rounded_full()
                        .bg(card)
                        .border_1()
                        .border_color(border.opacity(0.75))
                        .shadow_xs()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::default()
                                .path("icons/vibex/sidebar-right.svg")
                                .size(px(9.5))
                                .text_color(fg.opacity(0.85)),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(1.5))
                                .right(px(1.5))
                                .size(px(4.5))
                                .rounded_full()
                                .bg(success),
                        ),
                ),
        )
        .child(
            // Conversation transcript + 2-row prompt card.
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .justify_between()
                .px(px(8.5))
                .pt(px(5.0))
                .pb(px(5.0))
                .gap(px(5.0))
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(5.5))
                        .child(
                            // User message bubble with lower-right corner tail.
                            h_flex().w_full().justify_end().child(
                                v_flex()
                                    .w(relative(0.76))
                                    .gap(px(3.0))
                                    .px(px(7.0))
                                    .py(px(4.5))
                                    .rounded(px(9.5))
                                    .rounded_br(px(3.0))
                                    .bg(sidebar_accent)
                                    .child(bar(0.88, 2.8, fg.opacity(0.58)))
                                    .child(bar(0.56, 2.4, muted_fg.opacity(0.45))),
                            ),
                        )
                        .child(
                            // Process fold + vertical step rail + unboxed prose.
                            v_flex()
                                .w_full()
                                .gap(px(3.5))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(3.5))
                                        .child(assets::agent_brand_icon(
                                            "claude",
                                            px(9.0),
                                            Some(muted_fg),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(8.0))
                                                .font_medium()
                                                .text_color(muted_fg)
                                                .child(worked_label),
                                        )
                                        .child(
                                            Icon::new(IconName::ChevronDown)
                                                .size(px(7.5))
                                                .text_color(muted_fg.opacity(0.7)),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .ml(px(4.0))
                                        .pl(px(5.5))
                                        .border_l_1()
                                        .border_color(border.opacity(0.7))
                                        .items_center()
                                        .gap(px(3.5))
                                        .font_family(assets::BUNDLED_CODE_FAMILY)
                                        .child(
                                            div()
                                                .text_size(px(7.5))
                                                .text_color(muted_fg)
                                                .child("edit auth.rs"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(7.5))
                                                .font_semibold()
                                                .text_color(success)
                                                .child("+48"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(7.5))
                                                .font_semibold()
                                                .text_color(danger)
                                                .child("-12"),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .pt(px(1.5))
                                        .gap(px(3.0))
                                        .child(bar(0.92, 2.6, fg.opacity(0.42)))
                                        .child(bar(0.66, 2.4, muted_fg.opacity(0.38))),
                                ),
                        )
                        .child(
                            // Mobile permission approval card.
                            v_flex()
                                .w_full()
                                .gap(px(4.5))
                                .p(px(6.5))
                                .rounded(px(9.0))
                                .bg(card)
                                .border_1()
                                .border_color(primary.opacity(if is_dark { 0.42 } else { 0.34 }))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/square-terminal.svg")
                                                .size(px(8.5))
                                                .text_color(primary),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(8.0))
                                                .font_medium()
                                                .font_family(assets::BUNDLED_CODE_FAMILY)
                                                .text_color(fg)
                                                .truncate()
                                                .child("cargo test"),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .py(px(2.5))
                                                .rounded(px(5.0))
                                                .bg(primary)
                                                .text_center()
                                                .text_size(px(8.0))
                                                .font_semibold()
                                                .text_color(primary_fg)
                                                .child(locale::text("Allow", "允许", "允許")),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .py(px(2.5))
                                                .rounded(px(5.0))
                                                .bg(muted)
                                                .text_center()
                                                .text_size(px(8.0))
                                                .font_medium()
                                                .text_color(muted_fg)
                                                .child(locale::text("Deny", "拒绝", "拒絕")),
                                        ),
                                ),
                        ),
                )
                .child(
                    // Two-row mobile prompt card + home indicator.
                    v_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.5))
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(4.5))
                                .px(px(7.0))
                                .py(px(5.0))
                                .rounded(px(12.0))
                                .bg(card)
                                .border_1()
                                .border_color(border.opacity(0.8))
                                .child(bar(0.62, 2.5, muted_fg.opacity(0.32)))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .size(px(14.0))
                                                        .rounded_full()
                                                        .bg(muted)
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            Icon::new(IconName::Plus)
                                                                .size(px(8.0))
                                                                .text_color(muted_fg),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(3.0))
                                                        .child(assets::agent_brand_icon(
                                                            "claude",
                                                            px(8.0),
                                                            Some(fg.opacity(0.85)),
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(px(7.5))
                                                                .text_color(muted_fg)
                                                                .child("Sonnet"),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(3.5))
                                                .child(
                                                    Icon::default()
                                                        .path("icons/vibex/audio-lines.svg")
                                                        .size(px(8.5))
                                                        .text_color(muted_fg),
                                                )
                                                .child(
                                                    div()
                                                        .size(px(15.0))
                                                        .rounded_full()
                                                        .bg(primary)
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            Icon::default()
                                                                .path("icons/vibex/send.svg")
                                                                .size(px(7.5))
                                                                .text_color(primary_fg),
                                                        ),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .w(px(44.0))
                                .h(px(2.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.32)),
                        ),
                ),
        )
        .into_any_element()
}

fn render_welcome_tui_preview(cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = theme::active_theme(active_mode);
    let bg = theme::semantic_color_for(&palette, "background");
    let sidebar = theme::semantic_color_for(&palette, "sidebar");
    let card = theme::semantic_color_for(&palette, "card");
    let border = theme::semantic_color_for(&palette, "border");
    let primary = cx.theme().primary;
    let fg = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let success = cx.theme().success;
    let danger = cx.theme().danger;

    let worked_label = format!("{} 12s", locale::text("Worked for", "工作了", "工作了"));

    let key_hint = |chord: &'static str, label: &'static str| {
        h_flex()
            .items_center()
            .gap(px(3.0))
            .child(
                div()
                    .text_size(px(7.5))
                    .font_semibold()
                    .text_color(fg.opacity(0.86))
                    .child(chord),
            )
            .child(div().text_size(px(7.5)).text_color(muted_fg).child(label))
    };

    // Mirrors real Vibex TUI (`crates/vibex-tui`):
    // full-width vertical stack of borderless bands (no permanent sidebar),
    // top path + seat/Sessions status band, left-edge user prompt & composer
    // surfaces (`┃ ❯`), turn fold divider, right turn gutter, runtime context
    // line, and live bottom keybinding bar.
    v_flex()
        .w_full()
        .h_full()
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(border.opacity(if is_dark { 0.72 } else { 0.90 }))
        .shadow_md()
        .overflow_hidden()
        .font_family(assets::BUNDLED_CODE_FAMILY)
        .child(
            // Minimal terminal window chrome.
            h_flex()
                .w_full()
                .h(px(20.0))
                .flex_none()
                .px(px(9.0))
                .items_center()
                .justify_between()
                .bg(sidebar)
                .border_b_1()
                .border_color(border.opacity(0.55))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.34)),
                        )
                        .child(
                            div()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.24)),
                        )
                        .child(
                            div()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.18)),
                        ),
                )
                .child(
                    div()
                        .text_size(px(8.5))
                        .font_medium()
                        .text_color(muted_fg)
                        .child("vibex"),
                )
                .child(div().w(px(24.0))),
        )
        .child(
            // Single-column stack of full-width TUI bands with outer padding.
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .justify_between()
                .px(px(11.0))
                .py(px(8.0))
                .gap(px(6.0))
                .child(
                    // Band 1: Status band (<cwd> left, <seat> │ Sessions ^S right).
                    h_flex()
                        .w_full()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(8.5))
                                .text_color(primary.opacity(0.9))
                                .child("~/code/vibex"),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(8.0))
                                        .text_color(muted_fg.opacity(0.75))
                                        .child(locale::text("Local mode", "本地模式", "本機模式")),
                                )
                                .child(
                                    div()
                                        .text_size(px(8.0))
                                        .text_color(muted_fg.opacity(0.4))
                                        .child("│"),
                                )
                                .child(
                                    div()
                                        .text_size(px(8.0))
                                        .font_semibold()
                                        .text_color(success)
                                        .child(locale::text("Sessions", "会话", "工作階段")),
                                )
                                .child(
                                    div()
                                        .text_size(px(7.5))
                                        .text_color(muted_fg.opacity(0.55))
                                        .child("^S"),
                                ),
                        ),
                )
                .child(
                    // Band 2: Full-width borderless transcript + right turn gutter.
                    h_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .gap(px(6.0))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(5.5))
                                .child(
                                    // User prompt block with signature left edge (`┃`).
                                    div()
                                        .w_full()
                                        .px(px(7.0))
                                        .py(px(4.5))
                                        .bg(card)
                                        .border_l_2()
                                        .border_color(success)
                                        .text_size(px(8.5))
                                        .text_color(fg)
                                        .truncate()
                                        .child("> fix auth middleware"),
                                )
                                .child(
                                    // Folded/expanded turn divider (`▾ <mark> Worked for 12s ───`).
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(px(4.5))
                                        .child(
                                            div()
                                                .text_size(px(8.5))
                                                .text_color(muted_fg)
                                                .child("▾"),
                                        )
                                        .child(assets::agent_brand_icon(
                                            "claude",
                                            px(9.0),
                                            Some(fg.opacity(0.85)),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(8.0))
                                                .text_color(muted_fg)
                                                .child(worked_label),
                                        )
                                        .child(div().flex_1().h(px(1.0)).bg(border.opacity(0.55))),
                                )
                                .child(
                                    // Borderless tool work rows.
                                    v_flex()
                                        .w_full()
                                        .pl(px(6.0))
                                        .gap(px(2.5))
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .text_color(success)
                                                        .child("✓"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .text_color(muted_fg)
                                                        .truncate()
                                                        .child("read src/auth.rs"),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .text_color(success)
                                                        .child("✓"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .text_color(muted_fg)
                                                        .child("edit src/auth.rs"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .font_semibold()
                                                        .text_color(success)
                                                        .child("+48"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .font_semibold()
                                                        .text_color(danger)
                                                        .child("-12"),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .text_color(success)
                                                        .child("✓"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(8.0))
                                                        .text_color(fg.opacity(0.85))
                                                        .truncate()
                                                        .child("cargo test · 14 passed"),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            // Right transcript turn-rail gutter.
                            v_flex()
                                .w(px(3.0))
                                .h_full()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(10.0))
                                        .rounded_full()
                                        .bg(muted_fg.opacity(0.24)),
                                )
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(16.0))
                                        .rounded_full()
                                        .bg(primary.opacity(0.68)),
                                )
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(8.0))
                                        .rounded_full()
                                        .bg(muted_fg.opacity(0.20)),
                                ),
                        ),
                )
                .child(
                    // Band 3 & 4: Composer writing surface (`┃ ❯`) + context row + key bar.
                    v_flex()
                        .w_full()
                        .flex_none()
                        .gap(px(3.5))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(4.5))
                                .px(px(7.0))
                                .py(px(5.0))
                                .bg(card)
                                .border_l_2()
                                .border_color(success)
                                .child(
                                    div()
                                        .text_size(px(9.0))
                                        .font_semibold()
                                        .text_color(success)
                                        .child("❯"),
                                )
                                .child(div().w(px(4.5)).h(px(9.5)).bg(fg.opacity(0.75)))
                                .child(
                                    div()
                                        .text_size(px(8.0))
                                        .text_color(muted_fg.opacity(0.55))
                                        .truncate()
                                        .child("@file  /cmd  $skill"),
                                ),
                        )
                        .child(
                            // Runtime context row beneath composer.
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(4.0))
                                .pl(px(2.0))
                                .child(assets::agent_brand_icon("claude", px(8.5), Some(muted_fg)))
                                .child(
                                    div()
                                        .text_size(px(7.5))
                                        .text_color(muted_fg)
                                        .truncate()
                                        .child("· claude-sonnet-4 · Code"),
                                ),
                        )
                        .child(
                            // Borderless keybinding bar matching real TUI chords.
                            h_flex()
                                .w_full()
                                .pt(px(2.0))
                                .items_center()
                                .gap(px(8.0))
                                .overflow_hidden()
                                .child(key_hint("Enter", locale::text("Send", "发送", "傳送")))
                                .child(key_hint(
                                    "^G",
                                    locale::text("Runtime", "运行时", "執行環境"),
                                ))
                                .child(key_hint("Tab", locale::text("Browse", "浏览", "瀏覽")))
                                .child(key_hint("^K", locale::text("Palette", "命令", "命令"))),
                        ),
                ),
        )
        .into_any_element()
}

/// Deterministic ordering of all 16 user-visible built-in Agents for one
/// marquee row, matching `vibex-site`'s staggered multi-row showcase.
fn marquee_agent_row_order(
    offset: usize,
    stride: usize,
    reversed_order: bool,
) -> Vec<&'static str> {
    let count = USER_VISIBLE_AGENT_IDS.len();
    if count == 0 {
        return Vec::new();
    }
    let mut step = stride.max(1);
    while {
        let (mut a, mut b) = (step, count);
        while b != 0 {
            let r = a % b;
            a = b;
            b = r;
        }
        a != 1
    } {
        step += 1;
    }
    let mut ordered: Vec<&'static str> = (0..count)
        .map(|index| USER_VISIBLE_AGENT_IDS[(offset + index * step) % count])
        .collect();
    if reversed_order {
        ordered.reverse();
    }
    ordered
}

fn render_agent_icon_marquee(fade_bg: Hsla, compact: bool, cx: &App) -> AnyElement {
    let fg = cx.theme().foreground;
    let set_width = (USER_VISIBLE_AGENT_IDS.len() as f32) * WELCOME_MARQUEE_SLOT_WIDTH;

    struct RowSpec {
        id: &'static str,
        offset: usize,
        stride: usize,
        reversed_order: bool,
        reverse_motion: bool,
        duration_secs: u64,
        opacity: f32,
    }

    const SHOWCASE_ROWS: &[RowSpec] = &[
        RowSpec {
            id: "onboarding-agent-marquee-row-0",
            offset: 0,
            stride: 1,
            reversed_order: false,
            reverse_motion: false,
            duration_secs: 28,
            opacity: 0.56,
        },
        RowSpec {
            id: "onboarding-agent-marquee-row-1",
            offset: 6,
            stride: 1,
            reversed_order: true,
            reverse_motion: true,
            duration_secs: 36,
            opacity: 0.94,
        },
        RowSpec {
            id: "onboarding-agent-marquee-row-2",
            offset: 11,
            stride: 5,
            reversed_order: true,
            reverse_motion: false,
            duration_secs: 32,
            opacity: 0.56,
        },
    ];
    const COMPACT_ROWS: &[RowSpec] = &[RowSpec {
        id: "onboarding-agent-marquee-compact",
        offset: 0,
        stride: 1,
        reversed_order: false,
        reverse_motion: false,
        duration_secs: 30,
        opacity: 0.88,
    }];

    let rows = if compact { COMPACT_ROWS } else { SHOWCASE_ROWS };
    let icon_size = if compact { px(16.0) } else { px(18.0) };
    let row_height = if compact { px(24.0) } else { px(26.0) };

    let marquee_rows = v_flex()
        .w_full()
        .gap(px(8.0))
        .children(rows.iter().map(|spec| {
            let ordered = marquee_agent_row_order(spec.offset, spec.stride, spec.reversed_order);
            let tiles = ordered
                .iter()
                .chain(ordered.iter())
                .map(|agent_id| {
                    div()
                        .w(px(WELCOME_MARQUEE_SLOT_WIDTH))
                        .h(row_height)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(assets::agent_brand_icon(agent_id, icon_size, Some(fg)))
                        .into_any_element()
                })
                .collect::<Vec<AnyElement>>();

            let reverse = spec.reverse_motion;
            div()
                .w_full()
                .h(row_height)
                .overflow_hidden()
                .child(
                    h_flex()
                        .relative()
                        .flex_none()
                        .w(px(set_width * 2.0))
                        .h(row_height)
                        .items_center()
                        .opacity(spec.opacity)
                        .children(tiles)
                        .with_animation(
                            spec.id,
                            Animation::new(Duration::from_secs(spec.duration_secs))
                                .repeat()
                                .with_max_fps(WELCOME_MARQUEE_MAX_FPS),
                            move |el, delta| {
                                let offset = if reverse {
                                    -(1.0 - delta) * set_width
                                } else {
                                    -delta * set_width
                                };
                                el.left(px(offset))
                            },
                        ),
                )
                .into_any_element()
        }));

    let fade_clear = fade_bg.opacity(0.0);
    div()
        .relative()
        .w_full()
        .overflow_hidden()
        .py(px(2.0))
        .child(marquee_rows)
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(px(28.0))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(fade_bg, 0.0),
                    linear_color_stop(fade_clear, 1.0),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(28.0))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(fade_clear, 0.0),
                    linear_color_stop(fade_bg, 1.0),
                )),
        )
        .into_any_element()
}

/// Step 2 showcase: real-time live workbench preview in the currently selected
/// palette + palette token specimen card.
fn render_appearance_showcase(workbench: &VibexWorkbench, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let appearance = &workbench.ui_state().appearance;
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = resolve_selection(&appearance.theme_selection, active_mode);
    let token = |name: &str| theme::semantic_color_for(&palette, name);

    let bg = token("background");
    let sidebar = token("sidebar");
    let sidebar_accent = token("sidebar-accent");
    let sidebar_primary = token("sidebar-primary");
    let card = token("card");
    let muted = token("muted");
    let border = token("border");
    let primary = token("primary");
    let primary_fg = token("primary-foreground");
    let fg = token("foreground");
    let muted_fg = token("muted-foreground");

    let mode_badge = match appearance.theme {
        ModelThemeMode::System => locale::text("System", "跟随系统", "跟隨系統"),
        ModelThemeMode::Light => locale::text("Light", "浅色", "淺色"),
        ModelThemeMode::Dark => locale::text("Dark", "深色", "深色"),
    };
    let close_badge = match workbench.ui_state().desktop_behavior.close_behavior {
        CloseBehavior::RunInBackground => locale::text("Tray background", "后台常驻", "背景常駐"),
        CloseBehavior::Quit => locale::text("Quit on close", "关闭退出", "關閉結束"),
    };

    let bar = |width_ratio: f32, height: f32, color: Hsla| {
        div()
            .w(relative(width_ratio))
            .h(px(height))
            .rounded_full()
            .bg(color)
    };

    let studio_window = v_flex()
        .w_full()
        .rounded(px(14.0))
        .bg(bg)
        .border_1()
        .border_color(border.opacity(if is_dark { 0.75 } else { 0.92 }))
        .shadow_md()
        .overflow_hidden()
        .child(
            h_flex()
                .w_full()
                .h(px(28.0))
                .px(px(10.0))
                .items_center()
                .justify_between()
                .bg(sidebar)
                .border_b_1()
                .border_color(border.opacity(0.65))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.5))
                        .child(
                            div()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.32)),
                        )
                        .child(
                            div()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.24)),
                        )
                        .child(
                            div()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(muted_fg.opacity(0.18)),
                        ),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(bg)
                        .border_1()
                        .border_color(border.opacity(0.55))
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(fg.opacity(0.85))
                        .child(palette.name.clone()),
                )
                .child(div().w(px(24.0))),
        )
        .child(
            h_flex()
                .w_full()
                .h(px(262.0))
                .child(
                    // Miniature themed sidebar.
                    v_flex()
                        .w(px(88.0))
                        .h_full()
                        .flex_none()
                        .p(px(9.0))
                        .gap(px(7.0))
                        .bg(sidebar)
                        .border_r_1()
                        .border_color(border.opacity(0.7))
                        .child(
                            div()
                                .w_full()
                                .h(px(18.0))
                                .px(px(6.0))
                                .rounded(px(5.5))
                                .bg(sidebar_accent)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(div().size(px(6.0)).rounded_full().bg(sidebar_primary))
                                .child(div().flex_1().child(bar(0.80, 3.0, fg.opacity(0.65)))),
                        )
                        .child(bar(0.78, 3.0, muted_fg.opacity(0.36)))
                        .child(bar(0.62, 3.0, muted_fg.opacity(0.32)))
                        .child(bar(0.84, 3.0, muted_fg.opacity(0.28)))
                        .child(div().flex_1())
                        .child(
                            div()
                                .w_full()
                                .h(px(16.0))
                                .rounded(px(5.0))
                                .bg(muted.opacity(0.7))
                                .px(px(6.0))
                                .flex()
                                .items_center()
                                .child(bar(0.65, 3.0, muted_fg.opacity(0.42))),
                        ),
                )
                .child(
                    // Miniature themed conversation & code editor preview.
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .justify_between()
                        .p(px(11.0))
                        .gap(px(8.0))
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(8.0))
                                .child(
                                    h_flex().w_full().justify_end().child(
                                        div()
                                            .w(relative(0.62))
                                            .p(px(7.0))
                                            .rounded(px(8.0))
                                            .bg(sidebar_accent)
                                            .child(bar(0.82, 3.5, fg.opacity(0.60))),
                                    ),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(7.0))
                                        .p(px(10.0))
                                        .rounded(px(10.0))
                                        .bg(card)
                                        .border_1()
                                        .border_color(border.opacity(0.75))
                                        .child(bar(0.74, 3.5, fg.opacity(0.62)))
                                        .child(bar(0.92, 3.0, muted_fg.opacity(0.45)))
                                        .child(
                                            // Simulated code snippet surface inside the card.
                                            v_flex()
                                                .w_full()
                                                .gap(px(4.5))
                                                .p(px(8.0))
                                                .rounded(px(7.0))
                                                .bg(muted)
                                                .border_1()
                                                .border_color(border.opacity(0.55))
                                                .child(
                                                    h_flex()
                                                        .w_full()
                                                        .gap(px(5.0))
                                                        .child(bar(0.22, 3.0, primary))
                                                        .child(bar(0.45, 3.0, fg.opacity(0.55))),
                                                )
                                                .child(
                                                    h_flex()
                                                        .w_full()
                                                        .pl(px(10.0))
                                                        .gap(px(5.0))
                                                        .child(bar(0.32, 3.0, sidebar_primary))
                                                        .child(bar(
                                                            0.38,
                                                            3.0,
                                                            muted_fg.opacity(0.52),
                                                        )),
                                                )
                                                .child(
                                                    h_flex()
                                                        .w_full()
                                                        .pl(px(10.0))
                                                        .gap(px(5.0))
                                                        .child(bar(0.52, 3.0, fg.opacity(0.42))),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .px(px(9.0))
                                .py(px(7.0))
                                .rounded(px(9.0))
                                .bg(card)
                                .border_1()
                                .border_color(border.opacity(0.85))
                                .child(bar(0.50, 3.5, muted_fg.opacity(0.38)))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.5))
                                        .rounded_full()
                                        .bg(primary)
                                        .text_size(px(9.0))
                                        .font_semibold()
                                        .text_color(primary_fg)
                                        .child(locale::text("Run", "发送", "傳送")),
                                ),
                        ),
                ),
        );

    let swatch_tokens = [bg, sidebar, card, muted, primary];
    let specimen_card = v_flex()
        .w_full()
        .gap(px(10.0))
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(theme::module_tile_surface(is_dark))
        .border_1()
        .border_color(cx.theme().border.opacity(if is_dark { 0.55 } else { 0.78 }))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(palette.name.clone()),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(8.0))
                        .py(px(2.5))
                        .rounded_full()
                        .bg(cx
                            .theme()
                            .primary
                            .opacity(if is_dark { 0.16 } else { 0.10 }))
                        .child(
                            Icon::new(if is_dark {
                                IconName::Moon
                            } else {
                                IconName::Sun
                            })
                            .size(px(10.5))
                            .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(cx.theme().primary)
                                .child(mode_badge),
                        ),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(h_flex().items_center().gap(px(6.0)).children(
                    swatch_tokens.into_iter().map(|swatch_color| {
                        div()
                            .size(px(15.0))
                            .rounded_full()
                            .bg(swatch_color)
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.85))
                            .into_any_element()
                    }),
                ))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(close_badge),
                ),
        );

    v_flex()
        .w_full()
        .gap(px(14.0))
        .child(studio_window)
        .child(specimen_card)
        .into_any_element()
}

/// Step 3 showcase: live Agent constellation & local runtime / proxy summary.
fn render_agents_showcase(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::module_tile_surface(is_dark);
    let surface_bg = theme::module_surface(is_dark);
    let border = cx.theme().border.opacity(if is_dark { 0.55 } else { 0.78 });
    let primary = cx.theme().primary;
    let success = cx.theme().success;

    let agents = workbench.onboarding_agent_snapshots();
    let ready_count = count_ready_onboarding_agents(workbench, agents);
    let total_count = agents.len().max(ECOSYSTEM_AGENT_IDS.len());
    let is_local = workbench.onboarding_is_local_authority();
    let proxy_mode = workbench.ui_state().network_proxy.mode;
    let proxy_label = match proxy_mode {
        NetworkProxyMode::System => locale::text("System", "跟随系统", "跟隨系統"),
        NetworkProxyMode::Direct => locale::text("Direct", "直连", "直連"),
        NetworkProxyMode::Custom => locale::text("Custom", "自定义", "自訂"),
    };

    let mut tile_iter = if agents.is_empty() {
        ECOSYSTEM_AGENT_IDS
            .iter()
            .map(|id| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.0))
                    .py(px(10.0))
                    .px(px(6.0))
                    .rounded(px(10.0))
                    .bg(surface_bg)
                    .child(assets::agent_brand_icon(
                        id,
                        px(18.0),
                        Some(cx.theme().foreground.opacity(0.6)),
                    ))
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_size(px(10.5))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(*id),
                    )
                    .into_any_element()
            })
            .collect::<Vec<AnyElement>>()
    } else {
        agents
            .iter()
            .take(6)
            .map(|agent| {
                let id_str = agent.id.as_str();
                let installing = workbench.onboarding.installing_agent_ids.contains(id_str);
                let status = agent_readiness_status(agent, installing);
                let is_ready = matches!(
                    status,
                    OnboardingAgentStatus::Ready | OnboardingAgentStatus::Installed
                );
                let is_installing = status == OnboardingAgentStatus::Installing;

                v_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.0))
                    .py(px(10.0))
                    .px(px(6.0))
                    .rounded(px(10.0))
                    .bg(if is_ready {
                        theme::page_plate(is_dark)
                    } else if is_installing {
                        primary.opacity(if is_dark { 0.14 } else { 0.08 })
                    } else {
                        surface_bg
                    })
                    .border_1()
                    .border_color(if is_ready {
                        success.opacity(0.45)
                    } else if is_installing {
                        primary.opacity(0.45)
                    } else {
                        gpui::transparent_black()
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(assets::agent_brand_icon(
                                id_str,
                                px(17.0),
                                Some(if is_ready || is_installing {
                                    cx.theme().foreground
                                } else {
                                    cx.theme().foreground.opacity(0.50)
                                }),
                            ))
                            .when(is_ready, |this| {
                                this.child(div().size(px(5.5)).rounded_full().bg(success))
                            })
                            .when(is_installing, |this| {
                                this.child(Spinner::new().small().color(primary))
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(if is_ready || is_installing {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .truncate()
                            .child(agent.label.clone()),
                    )
                    .into_any_element()
            })
            .collect::<Vec<AnyElement>>()
    }
    .into_iter();

    let mut constellation_grid = v_flex().w_full().gap(px(8.0));
    loop {
        let mut row_items: Vec<AnyElement> = Vec::with_capacity(3);
        for _ in 0..3 {
            if let Some(tile) = tile_iter.next() {
                row_items.push(tile);
            }
        }
        if row_items.is_empty() {
            break;
        }
        let missing = 3 - row_items.len();
        let mut row = h_flex().w_full().items_stretch().gap(px(8.0));
        for tile in row_items {
            row = row.child(tile);
        }
        for _ in 0..missing {
            row = row.child(div().flex_1().min_w_0());
        }
        constellation_grid = constellation_grid.child(row);
    }

    v_flex()
        .w_full()
        .gap(px(14.0))
        .child(
            v_flex()
                .w_full()
                .gap(px(14.0))
                .p(px(18.0))
                .rounded(px(14.0))
                .bg(card_bg)
                .border_1()
                .border_color(border)
                .shadow_sm()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            v_flex()
                                .gap(px(2.0))
                                .child(
                                    h_flex()
                                        .items_baseline()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(px(28.0))
                                                .line_height(px(32.0))
                                                .font_semibold()
                                                .text_color(if ready_count > 0 {
                                                    cx.theme().foreground
                                                } else {
                                                    cx.theme().muted_foreground
                                                })
                                                .child(format!("{ready_count}")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_medium()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format!("/ {total_count}")),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text(
                                            "Agents detected & ready",
                                            "本机已就绪的编程 Agent",
                                            "本機已就緒的程式 Agent",
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .size(px(38.0))
                                .rounded(px(10.0))
                                .bg(primary.opacity(if is_dark { 0.16 } else { 0.10 }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/cpu.svg")
                                        .size(px(18.0))
                                        .text_color(primary),
                                ),
                        ),
                )
                .child(constellation_grid),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .p(px(16.0))
                .rounded(px(14.0))
                .bg(card_bg)
                .border_1()
                .border_color(border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/layers.svg")
                                        .size(px(14.0))
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text("Runtime", "运行环境", "執行環境")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(if is_local {
                                    locale::text(
                                        "Local CLI & ACP",
                                        "本地 CLI / ACP",
                                        "本機 CLI / ACP",
                                    )
                                } else {
                                    locale::text("Remote runtime", "远程主机", "遠端主機")
                                }),
                        ),
                )
                .child(div().w_full().h(px(1.0)).bg(border.opacity(0.6)))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/plug-zap.svg")
                                        .size(px(14.0))
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text(
                                            "Network proxy",
                                            "网络代理",
                                            "網路代理",
                                        )),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(proxy_label),
                                )
                                .child(
                                    Button::new("onboarding-showcase-proxy-edit")
                                        .xsmall()
                                        .ghost()
                                        .label(locale::text("Edit", "修改", "修改"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            open_onboarding_proxy_dialog(this, window, cx);
                                        })),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "You can install, switch, or add custom Agents anytime in Config Center.",
                    "之后可随时在配置中心安装、切换或添加自定义 Agent。",
                    "之後可隨時在設定中心安裝、切換或新增自訂 Agent。",
                )),
        )
        .into_any_element()
}

/// Step 4 showcase: interactive Launchpad Configuration Summary where every
/// row jumps back to its configuring step.
fn render_workspace_showcase(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::module_tile_surface(is_dark);
    let surface_bg = theme::module_surface(is_dark);
    let hover_bg = surface_bg.blend(theme::hover_wash(is_dark));
    let border = cx.theme().border.opacity(if is_dark { 0.55 } else { 0.78 });
    let primary = cx.theme().primary;
    let ring = cx.theme().ring;

    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let palette = resolve_selection(
        &workbench.ui_state().appearance.theme_selection,
        active_mode,
    );
    let swatch_bg = theme::semantic_color_for(&palette, "background");
    let swatch_accent = theme::semantic_color_for(&palette, "sidebar-primary");

    let agents = workbench.onboarding_agent_snapshots();
    let ready_count = count_ready_onboarding_agents(workbench, agents);
    let close_value = match workbench.ui_state().desktop_behavior.close_behavior {
        CloseBehavior::RunInBackground => locale::text("Background", "后台运行", "背景執行"),
        CloseBehavior::Quit => locale::text("Quit", "直接退出", "直接結束"),
    };
    let workspace_value = match workbench.onboarding.selected_workspace_path.as_deref() {
        Some(path) => folder_display_name(path),
        None => locale::text("Blank workbench", "空白工作台", "空白工作台").to_string(),
    };
    let import_count = match &workbench.onboarding.history_scan {
        OnboardingHistoryScanState::Ready(scan) => {
            selected_history_import_items(scan, &workbench.onboarding.selected_history_folders)
                .len()
        }
        _ => 0,
    };
    let open_pairing = workbench.onboarding.open_pairing_after_finish;

    let mut summary_rows = v_flex().w_full().gap(px(7.0));

    // Row 1: Theme & palette
    summary_rows = summary_rows.child(
        h_flex()
            .id("onboarding-summary-appearance")
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(surface_bg)
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(move |style| style.bg(hover_bg))
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .focus_visible(move |style| style.border_color(ring))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_onboarding_step(OnboardingStep::Appearance, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(11.0))
                            .rounded(px(3.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(cx.theme().border)
                            .flex()
                            .flex_row()
                            .bg(swatch_bg)
                            .child(div().flex_1().h_full().bg(swatch_bg))
                            .child(div().w(px(5.0)).h_full().bg(swatch_accent)),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text("Theme", "外观主题", "外觀主題")),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(palette.name.clone()),
            ),
    );

    // Row 2: Window close behavior
    summary_rows = summary_rows.child(
        h_flex()
            .id("onboarding-summary-close-behavior")
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(surface_bg)
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(move |style| style.bg(hover_bg))
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .focus_visible(move |style| style.border_color(ring))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_onboarding_step(OnboardingStep::Appearance, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(
                        Icon::default()
                            .path("icons/vibex/monitor.svg")
                            .size(px(14.0))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text("On close", "关闭窗口", "關閉視窗")),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(close_value),
            ),
    );

    // Row 3: Coding Agents
    summary_rows = summary_rows.child(
        h_flex()
            .id("onboarding-summary-agents")
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(surface_bg)
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(move |style| style.bg(hover_bg))
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .focus_visible(move |style| style.border_color(ring))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_onboarding_step(OnboardingStep::Agents, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(div().size(px(7.0)).rounded_full().bg(if ready_count > 0 {
                        cx.theme().success
                    } else {
                        cx.theme().muted_foreground.opacity(0.45)
                    }))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text("Agents", "Agents", "Agents")),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(format_ready_agents_label(ready_count)),
            ),
    );

    // Row 4: Starting workspace
    summary_rows = summary_rows.child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(surface_bg)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(14.0))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text("Workspace", "初始目录", "初始目錄")),
                    ),
            )
            .child(
                div()
                    .max_w(px(155.0))
                    .truncate()
                    .text_size(px(12.0))
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(workspace_value),
            ),
    );

    let has_post_actions = import_count > 0 || open_pairing;

    v_flex()
        .w_full()
        .gap(px(14.0))
        .child(
            v_flex()
                .w_full()
                .gap(px(16.0))
                .p(px(20.0))
                .rounded(px(16.0))
                .bg(card_bg)
                .border_1()
                .border_color(border)
                .shadow_sm()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .size(px(42.0))
                                .rounded(px(12.0))
                                .flex_none()
                                .bg(primary.opacity(if is_dark { 0.16 } else { 0.10 }))
                                .border_1()
                                .border_color(primary.opacity(0.28))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/vibex-mark.svg")
                                        .w(px(20.0))
                                        .h(px(19.0))
                                        .text_color(primary),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(14.5))
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(locale::text(
                                            "Your Vibex setup",
                                            "你的 Vibex 配置",
                                            "你的 Vibex 設定",
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text(
                                            "Click any row to adjust before launching",
                                            "点击任意项可返回调整",
                                            "點擊任意項可返回調整",
                                        )),
                                ),
                        ),
                )
                .child(summary_rows)
                .when(has_post_actions, |this| {
                    this.child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .pt(px(2.0))
                            .when(import_count > 0, |row| {
                                row.child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .px(px(8.5))
                                        .py(px(3.5))
                                        .rounded_full()
                                        .bg(primary.opacity(if is_dark { 0.16 } else { 0.10 }))
                                        .text_size(px(11.0))
                                        .font_medium()
                                        .text_color(primary)
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/import.svg")
                                                .size(px(11.0))
                                                .text_color(primary),
                                        )
                                        .child(match locale::current_locale() {
                                            locale::ResolvedLocale::ZhCn => {
                                                format!("导入 {import_count} 条历史")
                                            }
                                            locale::ResolvedLocale::ZhTw => {
                                                format!("匯入 {import_count} 筆歷史")
                                            }
                                            locale::ResolvedLocale::En => {
                                                format!("Import {import_count}")
                                            }
                                            other => vibex_ui::locale_copy::fill(
                                                other.shared(),
                                                "Import {count}",
                                                &[("count", import_count.to_string())],
                                            ),
                                        }),
                                )
                            })
                            .when(open_pairing, |row| {
                                row.child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .px(px(8.5))
                                        .py(px(3.5))
                                        .rounded_full()
                                        .bg(primary.opacity(if is_dark { 0.16 } else { 0.10 }))
                                        .text_size(px(11.0))
                                        .font_medium()
                                        .text_color(primary)
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/smartphone.svg")
                                                .size(px(11.0))
                                                .text_color(primary),
                                        )
                                        .child(locale::text(
                                            "Open QR pairing",
                                            "打开扫码配对",
                                            "開啟掃碼配對",
                                        )),
                                )
                            }),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Everything stays editable anytime in Settings or Config Center.",
                    "所有偏好之后都可以随时在设置与配置中心中修改。",
                    "所有偏好之後都可以隨時於設定與設定中心中修改。",
                )),
        )
        .into_any_element()
}

fn format_ready_agents_count(ready_count: usize) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("{ready_count} 个已就绪"),
        locale::ResolvedLocale::ZhTw => format!("{ready_count} 個已就緒"),
        locale::ResolvedLocale::En => format!("{ready_count} ready"),
        other => vibex_ui::locale_copy::fill(
            other.shared(),
            "{count} ready",
            &[("count", ready_count.to_string())],
        ),
    }
}

fn format_ready_agents_label(ready_count: usize) -> String {
    if ready_count > 0 {
        format_ready_agents_count(ready_count)
    } else {
        locale::text("Configure later", "稍后配置", "稍後設定").to_string()
    }
}

fn folder_display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string())
}

// ============================================================================
// Network Proxy Modal (Step 3)
// ============================================================================

type ProxyApplyHandler = std::rc::Rc<dyn Fn(NetworkProxyUiState, &mut App) -> bool + 'static>;

/// Compact modal dialog for configuring network proxy settings from Step 3
/// without leaving onboarding.
struct OnboardingProxyDialog {
    on_apply: ProxyApplyHandler,
    mode: NetworkProxyMode,
    url_input: Entity<InputState>,
    bypass_input: Entity<InputState>,
}

impl OnboardingProxyDialog {
    fn new(
        on_apply: ProxyApplyHandler,
        initial: &NetworkProxyUiState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_url = initial.proxy_url.clone().unwrap_or_default();
        let initial_bypass = if initial.bypass.trim().is_empty() {
            DEFAULT_NETWORK_PROXY_BYPASS.to_string()
        } else {
            initial.bypass.clone()
        };
        let url_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("http://127.0.0.1:7890");
            input.set_value(initial_url, window, cx);
            input
        });
        let bypass_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(DEFAULT_NETWORK_PROXY_BYPASS);
            input.set_value(initial_bypass, window, cx);
            input
        });
        Self {
            on_apply,
            mode: initial.mode,
            url_input,
            bypass_input,
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) -> bool {
        let mode = self.mode;
        let url = self.url_input.read(cx).value().to_string();
        let bypass = self.bypass_input.read(cx).value().to_string();
        (self.on_apply)(
            NetworkProxyUiState {
                mode,
                proxy_url: (!url.trim().is_empty()).then_some(url.trim().to_string()),
                bypass,
            },
            cx,
        )
    }

    fn apply_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apply(cx) {
            window.close_dialog(cx);
        }
    }

    fn render_footer(&self, cx: &Context<Self>) -> AnyElement {
        let dialog = cx.weak_entity();
        h_flex()
            .w_full()
            .justify_end()
            .gap(px(8.0))
            .child(
                Button::new("onboarding-proxy-cancel")
                    .small()
                    .ghost()
                    .label(locale::text("Cancel", "取消", "取消"))
                    .on_click(|_, window, cx| {
                        window.close_dialog(cx);
                    }),
            )
            .child(
                Button::new("onboarding-proxy-save")
                    .small()
                    .primary()
                    .label(locale::text("Save", "保存", "儲存"))
                    .on_click(move |_, window, cx| {
                        let _ = dialog.update(cx, |this, cx| {
                            this.apply_and_close(window, cx);
                        });
                    }),
            )
            .into_any_element()
    }
}

impl Render for OnboardingProxyDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_dark = cx.theme().is_dark();
        let modes = [
            (
                NetworkProxyMode::System,
                locale::text("System", "跟随系统", "跟隨系統"),
            ),
            (
                NetworkProxyMode::Direct,
                locale::text("Direct", "直连", "直連"),
            ),
            (
                NetworkProxyMode::Custom,
                locale::text("Custom", "自定义", "自訂"),
            ),
        ];

        v_flex()
            .w_full()
            .gap(px(14.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(18.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Applies to managed Agent installations and outbound requests from Vibex.",
                        "将应用于托管 Agent 安装以及 Vibex 的出站网络请求。",
                        "將套用於託管 Agent 安裝以及 Vibex 的出站網路請求。",
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .p(px(4.0))
                    .gap(px(4.0))
                    .rounded(px(10.0))
                    .bg(theme::module_surface(is_dark))
                    .children(modes.into_iter().map(|(mode, label)| {
                        let active = self.mode == mode;
                        Button::new(SharedString::from(format!(
                            "onboarding-proxy-mode-{mode:?}"
                        )))
                        .flex_1()
                        .small()
                        .when(active, |btn| btn.primary())
                        .when(!active, |btn| btn.ghost())
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mode = mode;
                            cx.notify();
                        }))
                        .into_any_element()
                    })),
            )
            .when(self.mode == NetworkProxyMode::Custom, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text("Proxy URL", "代理地址", "代理網址")),
                        )
                        .child(Input::new(&self.url_input).small()),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "Bypass list (NO_PROXY)",
                                    "绕过列表（NO_PROXY）",
                                    "略過清單（NO_PROXY）",
                                )),
                        )
                        .child(Input::new(&self.bypass_input).small()),
                )
            })
    }
}

fn open_onboarding_proxy_dialog_with_handler(
    initial: &NetworkProxyUiState,
    on_apply: ProxyApplyHandler,
    window: &mut Window,
    cx: &mut App,
) -> Entity<OnboardingProxyDialog> {
    let dialog_view = cx.new(|cx| OnboardingProxyDialog::new(on_apply, initial, window, cx));
    let dialog_entity = dialog_view.downgrade();
    let title = locale::text("Network proxy", "网络代理", "網路代理");
    let viewport = window.viewport_size();
    let dialog_width = (f32::from(viewport.width) - 48.0).clamp(320.0, 480.0);

    let dialog_for_open = dialog_view.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let is_dark = cx.theme().is_dark();
        let popover = theme::semantic_color("popover", is_dark);
        let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
        let footer = dialog_entity
            .update(cx, |view, cx| view.render_footer(cx))
            .unwrap_or_else(|_| div().into_any_element());
        let dialog_for_ok = dialog_entity.clone();
        let content_view = dialog_for_open.clone();

        dialog
            .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
            .title(title)
            .w(px(dialog_width))
            .max_w(px(dialog_width))
            .rounded(px(14.0))
            .bg(popover)
            .text_color(popover_foreground)
            .border_color(popover_foreground.opacity(0.10))
            .overlay(true)
            .overlay_closable(true)
            .content(move |content, _, _| content.pt(px(4.0)).child(content_view.clone()))
            .footer(footer)
            .on_ok(move |_, _, cx| {
                dialog_for_ok
                    .update(cx, |view, cx| view.apply(cx))
                    .unwrap_or(false)
            })
    });
    dialog_view
}

pub(crate) fn open_onboarding_proxy_dialog(
    workbench: &mut VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let current = workbench.ui_state().network_proxy.clone();
    let weak_wb = cx.weak_entity();
    let on_apply: ProxyApplyHandler = std::rc::Rc::new(move |next, cx| {
        weak_wb
            .update(cx, |workbench, cx| {
                workbench.onboarding_apply_network_proxy(next, cx)
            })
            .unwrap_or(false)
    });
    open_onboarding_proxy_dialog_with_handler(&current, on_apply, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vibex_core::{
        AgentManagedInstallState, AgentRuntimeKind, AgentSourceKind, LocalHistoryKey,
        LocalHistoryScanFolder, LocalHistoryScanSession, LocalHistorySessionSummary,
        LocalHistorySource,
    };

    fn sample_agent(
        id: &str,
        installed: bool,
        configured: bool,
        managed: bool,
        managed_status: AgentManagedInstallStatus,
    ) -> AgentSnapshotEntry {
        AgentSnapshotEntry {
            id: AgentId::parse(id).expect("valid agent id"),
            label: id.to_uppercase(),
            description: Some(format!("{id} description")),
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Builtin,
            added: installed,
            enabled: installed,
            order_index: 0,
            installed,
            configured,
            install_status: if installed {
                AgentInstallStatus::Installed
            } else {
                AgentInstallStatus::Missing
            },
            managed_install: AgentManagedInstallState {
                managed,
                status: managed_status,
                distribution_kind: None,
                installed_version: None,
                available_version: None,
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: None,
                progress: None,
            },
            config_status: if configured {
                AgentConfigStatus::Configured
            } else {
                AgentConfigStatus::NeedsConfiguration
            },
            runtime_status: if installed && configured {
                AgentRuntimeStatus::Ready
            } else {
                AgentRuntimeStatus::Unavailable
            },
            command: None,
            env: BTreeMap::new(),
            params: serde_json::Value::Null,
            program_preference: vibex_core::AgentProgramPreference::PreferUser,
            resolved_origin: None,
            models: Vec::new(),
            modes: Vec::new(),
            capability_hints: Vec::new(),
            native_config_paths: Vec::new(),
            diagnostics: Vec::new(),
            discovered_at_ms: None,
            updated_at_ms: None,
            deleted_at_ms: None,
        }
    }

    #[test]
    fn onboarding_steps_navigate_bidirectionally_and_clamp_out_of_range() {
        assert_eq!(OnboardingStep::from_index(0), OnboardingStep::Welcome);
        assert_eq!(OnboardingStep::from_index(1), OnboardingStep::Appearance);
        assert_eq!(OnboardingStep::from_index(2), OnboardingStep::Agents);
        assert_eq!(OnboardingStep::from_index(3), OnboardingStep::Workspace);
        assert_eq!(OnboardingStep::from_index(99), OnboardingStep::Workspace);

        assert_eq!(OnboardingStep::Welcome.previous(), None);
        assert_eq!(
            OnboardingStep::Welcome.next(),
            Some(OnboardingStep::Appearance)
        );
        assert_eq!(
            OnboardingStep::Workspace.previous(),
            Some(OnboardingStep::Agents)
        );
        assert_eq!(OnboardingStep::Workspace.next(), None);
    }

    #[test]
    fn auto_skip_triggers_whenever_existing_user_data_is_present() {
        assert!(!should_auto_skip_onboarding(0, 0, 0));
        assert!(should_auto_skip_onboarding(1, 0, 0));
        assert!(should_auto_skip_onboarding(0, 1, 0));
        assert!(should_auto_skip_onboarding(0, 0, 1));
    }

    #[test]
    fn agent_partitioning_prioritizes_featured_and_installed_agents() {
        let agents = vec![
            sample_agent(
                "gemini",
                false,
                false,
                true,
                AgentManagedInstallStatus::NotInstalled,
            ),
            sample_agent(
                "codex",
                false,
                false,
                true,
                AgentManagedInstallStatus::NotInstalled,
            ),
            sample_agent(
                "opencode",
                true,
                true,
                false,
                AgentManagedInstallStatus::External,
            ),
            sample_agent(
                "claude",
                true,
                false,
                true,
                AgentManagedInstallStatus::Installed,
            ),
        ];

        let (primary, secondary) = partition_onboarding_agents(&agents);
        let primary_ids: Vec<&str> = primary.iter().map(|a| a.id.as_str()).collect();
        let secondary_ids: Vec<&str> = secondary.iter().map(|a| a.id.as_str()).collect();

        assert_eq!(primary_ids, vec!["claude", "codex", "opencode"]);
        assert_eq!(secondary_ids, vec!["gemini"]);
    }

    #[test]
    fn agent_readiness_status_distinguishes_ready_installed_installing_failed_and_missing() {
        let ready = sample_agent(
            "claude",
            true,
            true,
            true,
            AgentManagedInstallStatus::Installed,
        );
        assert_eq!(
            agent_readiness_status(&ready, false),
            OnboardingAgentStatus::Ready
        );

        let installed_only = sample_agent(
            "claude",
            true,
            false,
            true,
            AgentManagedInstallStatus::Installed,
        );
        assert_eq!(
            agent_readiness_status(&installed_only, false),
            OnboardingAgentStatus::Installed
        );
        assert_eq!(
            agent_readiness_status(&installed_only, true),
            OnboardingAgentStatus::Installing
        );

        let failed = sample_agent(
            "codex",
            false,
            false,
            true,
            AgentManagedInstallStatus::Failed,
        );
        assert_eq!(
            agent_readiness_status(&failed, false),
            OnboardingAgentStatus::Failed
        );

        let external = sample_agent(
            "cursor",
            false,
            false,
            false,
            AgentManagedInstallStatus::External,
        );
        assert_eq!(
            agent_readiness_status(&external, false),
            OnboardingAgentStatus::ExternalMissing
        );
    }

    #[test]
    fn selected_history_import_items_collects_only_new_sessions_in_checked_folders() {
        let scan = LocalHistoryScanResult {
            folders: vec![
                LocalHistoryScanFolder {
                    workspace_root: "/repo/a".into(),
                    sources: vec![LocalHistorySource::Claude],
                    sessions: vec![
                        LocalHistoryScanSession {
                            summary: LocalHistorySessionSummary {
                                key: LocalHistoryKey {
                                    source: LocalHistorySource::Claude,
                                    external_id: "s1".into(),
                                },
                                agent_id: AgentId::parse("claude").unwrap(),
                                title: "One".into(),
                                workspace_root: Some("/repo/a".into()),
                                source_path: "/repo/a/.sessions/s1.jsonl".into(),
                                started_at_ms: None,
                                updated_at_ms: None,
                                message_count: 2,
                                model: None,
                            },
                            status: LocalHistoryImportStatus::New,
                        },
                        LocalHistoryScanSession {
                            summary: LocalHistorySessionSummary {
                                key: LocalHistoryKey {
                                    source: LocalHistorySource::Claude,
                                    external_id: "s2".into(),
                                },
                                agent_id: AgentId::parse("claude").unwrap(),
                                title: "Two".into(),
                                workspace_root: Some("/repo/a".into()),
                                source_path: "/repo/a/.sessions/s2.jsonl".into(),
                                started_at_ms: None,
                                updated_at_ms: None,
                                message_count: 4,
                                model: None,
                            },
                            status: LocalHistoryImportStatus::Imported,
                        },
                    ],
                },
                LocalHistoryScanFolder {
                    workspace_root: "/repo/b".into(),
                    sources: vec![LocalHistorySource::Codex],
                    sessions: vec![LocalHistoryScanSession {
                        summary: LocalHistorySessionSummary {
                            key: LocalHistoryKey {
                                source: LocalHistorySource::Codex,
                                external_id: "s3".into(),
                            },
                            agent_id: AgentId::parse("codex").unwrap(),
                            title: "Three".into(),
                            workspace_root: Some("/repo/b".into()),
                            source_path: "/repo/b/.sessions/s3.jsonl".into(),
                            started_at_ms: None,
                            updated_at_ms: None,
                            message_count: 1,
                            model: None,
                        },
                        status: LocalHistoryImportStatus::New,
                    }],
                },
            ],
            total_sessions: 3,
            importable_count: 2,
            unassigned_count: 0,
            diagnostics: Vec::new(),
        };

        let mut selected = BTreeSet::new();
        selected.insert("/repo/a".to_string());

        let items = selected_history_import_items(&scan, &selected);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].external_id, "s1");
    }

    #[test]
    fn wizard_layout_metrics_switches_between_split_and_compact_stages() {
        let large = WizardLayoutMetrics::for_viewport(2560.0, 1440.0);
        assert!(large.show_showcase);
        assert_eq!(large.stage_width, STAGE_SPLIT_MAX_WIDTH);
        assert_eq!(large.stage_height, STAGE_MAX_HEIGHT);
        assert!(large.showcase_width >= 328.0);
        assert!(large.content_width >= 450.0);

        let desktop = WizardLayoutMetrics::for_viewport(1280.0, 800.0);
        assert!(desktop.show_showcase);
        assert_eq!(desktop.stage_width, STAGE_SPLIT_MAX_WIDTH);
        assert_eq!(desktop.stage_height, STAGE_MAX_HEIGHT);

        let medium = WizardLayoutMetrics::for_viewport(780.0, 680.0);
        assert!(!medium.show_showcase);
        assert_eq!(medium.showcase_width, 0.0);
        assert_eq!(medium.stage_width, STAGE_COMPACT_MAX_WIDTH);

        let compact = WizardLayoutMetrics::for_viewport(480.0, 540.0);
        assert!(!compact.show_showcase);
        assert_eq!(compact.outer_pad_x, 16.0);
        assert_eq!(compact.outer_pad_y, 14.0);
        assert_eq!(compact.stage_width, 448.0);
        assert!(compact.stage_height < STAGE_MAX_HEIGHT);

        let narrow = WizardLayoutMetrics::for_viewport(280.0, 420.0);
        assert!(!narrow.show_showcase);
        assert_eq!(narrow.stage_width, 260.0);
        assert!(narrow.stage_height >= STAGE_MIN_HEIGHT);
    }

    #[test]
    fn welcome_showcase_surfaces_rotate_in_desktop_mobile_tui_order() {
        assert_eq!(
            WelcomeShowcaseSurface::ALL,
            [
                WelcomeShowcaseSurface::Desktop,
                WelcomeShowcaseSurface::Mobile,
                WelcomeShowcaseSurface::Tui,
            ]
        );
        assert_eq!(
            WelcomeShowcaseSurface::Desktop.next(),
            WelcomeShowcaseSurface::Mobile
        );
        assert_eq!(
            WelcomeShowcaseSurface::Mobile.next(),
            WelcomeShowcaseSurface::Tui
        );
        assert_eq!(
            WelcomeShowcaseSurface::Tui.next(),
            WelcomeShowcaseSurface::Desktop
        );
    }

    #[test]
    fn welcome_showcase_surfaces_provide_distinct_caption_copy() {
        let mut headlines = BTreeSet::new();
        let mut badges = BTreeSet::new();
        let mut summaries = BTreeSet::new();
        for surface in WelcomeShowcaseSurface::ALL {
            assert!(!surface.headline().trim().is_empty());
            assert!(!surface.platform_badge().trim().is_empty());
            assert!(!surface.summary().trim().is_empty());
            assert!(headlines.insert(surface.headline()));
            assert!(badges.insert(surface.platform_badge()));
            assert!(summaries.insert(surface.summary()));
        }
        assert_eq!(headlines.len(), 3);
        assert_eq!(badges.len(), 3);
        assert_eq!(summaries.len(), 3);
    }

    #[test]
    fn visible_onboarding_palettes_collapses_when_selected_palette_is_below_fold() {
        let all_light: Vec<std::sync::Arc<ThemeDefinition>> =
            themes_for(GpuiThemeMode::Light).collect();
        let collapsed_limit = 3 * PALETTE_COLLAPSED_ROWS;
        assert!(all_light.len() > collapsed_limit);

        let first_id = all_light[0].id.as_ref();
        let below_fold = &all_light[all_light.len() - 2];

        let expanded =
            visible_onboarding_palettes(&all_light, &below_fold.id, collapsed_limit, true);
        assert_eq!(expanded.len(), all_light.len());

        let collapsed_top =
            visible_onboarding_palettes(&all_light, first_id, collapsed_limit, false);
        assert_eq!(collapsed_top.len(), collapsed_limit);
        assert_eq!(collapsed_top[0].id, first_id);

        let collapsed_below =
            visible_onboarding_palettes(&all_light, &below_fold.id, collapsed_limit, false);
        assert_eq!(collapsed_below.len(), collapsed_limit);
        assert_eq!(collapsed_below.last().unwrap().id, below_fold.id);
        let unique_ids: BTreeSet<&str> =
            collapsed_below.iter().map(|def| def.id.as_ref()).collect();
        assert_eq!(unique_ids.len(), collapsed_limit);
    }

    #[test]
    fn welcome_agent_marquee_rows_include_all_visible_agents_with_brand_icons() {
        assert_eq!(USER_VISIBLE_AGENT_IDS.len(), 60);
        let expected: BTreeSet<&str> = USER_VISIBLE_AGENT_IDS.iter().copied().collect();

        for &(offset, stride, reversed) in &[(0, 1, false), (6, 1, true), (11, 5, true)] {
            let row = marquee_agent_row_order(offset, stride, reversed);
            assert_eq!(row.len(), 60);
            let unique: BTreeSet<&str> = row.iter().copied().collect();
            assert_eq!(unique, expected);
        }

        for agent_id in USER_VISIBLE_AGENT_IDS {
            assert!(
                assets::agent_brand_asset(agent_id).is_some(),
                "expected bundled brand icon for visible agent `{agent_id}`"
            );
        }
    }

    #[test]
    fn onboarding_copy_covers_all_shipped_languages() {
        let added_locales = [
            vibex_ui::locale::Locale::Ja,
            vibex_ui::locale::Locale::Ko,
            vibex_ui::locale::Locale::De,
            vibex_ui::locale::Locale::Fr,
            vibex_ui::locale::Locale::Es,
            vibex_ui::locale::Locale::PtBr,
            vibex_ui::locale::Locale::Ru,
        ];
        for key in [
            "Welcome to Vibex",
            "Multi-Agent Collaboration",
            "Build a Bot Team",
            "Native all-in-one workbench",
            "Stay in control anywhere",
            "Keyboard-first terminal flow",
            "GPU-accelerated workspace for multi-agent sessions, inline Git diffs, and built-in terminal.",
            "Pair over E2E encryption to follow live turns, approve tool calls, and browse files on the go.",
            "Borderless transcript and instant keyboard shortcuts built for local terminals and SSH sessions.",
            "16+ Agents Supported",
            "Get started",
            "Make Vibex yours",
            "Show {count} more palettes",
            "Connect your Agents",
            "Show {count} more Agents",
            "{count} ready",
            "Sign in to use",
            "Ready to launch",
            "Import local history ({count} found)",
            "Import {count}",
            "Pair Vibex Mobile after setup",
            "Start using Vibex",
            "Setup guide",
        ] {
            let row = vibex_ui::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for onboarding key `{key}`"));
            for locale in added_locales {
                assert_ne!(
                    row.get(locale),
                    key,
                    "onboarding key `{key}` must be translated for {locale:?}"
                );
            }
        }
    }

    struct EmptyDialogHost;

    impl Render for EmptyDialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui::test]
    fn proxy_dialog_enter_in_url_input_applies_and_closes(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let applied: std::rc::Rc<std::cell::RefCell<Vec<NetworkProxyUiState>>> =
            std::rc::Rc::default();
        let applied_cb = applied.clone();
        let initial = NetworkProxyUiState {
            mode: NetworkProxyMode::Custom,
            proxy_url: None,
            bypass: String::new(),
        };
        let dialog = cx.update(|window, cx| {
            open_onboarding_proxy_dialog_with_handler(
                &initial,
                std::rc::Rc::new(move |next, _| {
                    applied_cb.borrow_mut().push(next);
                    true
                }),
                window,
                cx,
            )
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| {
            let url_input = dialog.read(cx).url_input.clone();
            url_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_input("http://127.0.0.1:7890");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        let recorded = applied.borrow();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].mode, NetworkProxyMode::Custom);
        assert_eq!(
            recorded[0].proxy_url.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        cx.update(|window, cx| {
            assert!(
                !window.has_active_dialog(cx),
                "Enter with accepted proxy settings must close the dialog"
            );
        });
    }

    #[gpui::test]
    fn proxy_dialog_enter_stays_open_when_apply_rejects_invalid_proxy(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let applied: std::rc::Rc<std::cell::RefCell<Vec<NetworkProxyUiState>>> =
            std::rc::Rc::default();
        let applied_cb = applied.clone();
        let initial = NetworkProxyUiState {
            mode: NetworkProxyMode::Custom,
            proxy_url: None,
            bypass: String::new(),
        };
        let dialog = cx.update(|window, cx| {
            open_onboarding_proxy_dialog_with_handler(
                &initial,
                std::rc::Rc::new(move |next, _| {
                    applied_cb.borrow_mut().push(next);
                    false
                }),
                window,
                cx,
            )
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| {
            let url_input = dialog.read(cx).url_input.clone();
            url_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_input("not-a-valid-url");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert_eq!(applied.borrow().len(), 1);
        cx.update(|window, cx| {
            assert!(
                window.has_active_dialog(cx),
                "Enter with rejected proxy settings must keep the dialog open"
            );
        });
    }
}
