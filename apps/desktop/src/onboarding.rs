//! Full-window first-launch onboarding flow for Vibex Desktop.
//!
//! Renders an asymmetric split-stage takeover covering the entire workbench
//! window so first-time users configure language, appearance, coding Agents,
//! and an optional starting folder before landing in the workbench.
//! Progression is deliberately non-blocking: every step can advance immediately
//! without completing optional setup, and a quiet top-level Skip control exits
//! straight into the workbench at any point.

use std::collections::BTreeSet;
use std::path::Path;

use gpui::{
    Anchor, AnyElement, App, BoxShadow, Context, Decorations, Entity, FocusHandle, Hsla,
    IntoElement, KeyDownEvent, MouseButton, Render, ScrollHandle, SharedString, Task, WeakEntity,
    Window, WindowControlArea, div, linear_color_stop, linear_gradient, prelude::*, px,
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
    v_flex,
};
use vibex_core::{
    AgentConfigStatus, AgentId, AgentInstallStatus, AgentManagedInstallStatus, AgentRuntimeStatus,
    AgentSnapshotEntry, LocalHistoryImportStatus, LocalHistoryScanResult, LocalHistorySelection,
    agent_install_url,
};
use vibex_desktop_model::{
    CloseBehavior, DEFAULT_NETWORK_PROXY_BYPASS, LocaleMode, NetworkProxyMode, NetworkProxyUiState,
    ONBOARDING_STEP_COUNT, ThemeMode as ModelThemeMode,
};
use vibex_ui::{GpuiThemeDefinition, GpuiThemeMode, resolve_selection, themes_for};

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
const SHOWCASE_AGENT_IDS: &[&str] = &["claude", "codex", "gemini", "opencode", "qwen"];
const HISTORY_PREVIEW_FOLDER_LIMIT: usize = 3;
const SPLIT_STAGE_BREAKPOINT: f32 = 880.0;
const LEFT_RAIL_WIDTH: f32 = 468.0;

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

/// Interactive preview tabs displayed on the Step 1 showcase stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingFeatureTab {
    #[default]
    MultiAgent,
    Workbench,
    RemoteAccess,
}

impl OnboardingFeatureTab {
    const ALL: [Self; 3] = [Self::MultiAgent, Self::Workbench, Self::RemoteAccess];

    fn label(self) -> &'static str {
        match self {
            Self::MultiAgent => locale::text("Multi-Agent", "多 Agent 协作", "多 Agent 協作"),
            Self::Workbench => locale::text("Code & Terminal", "代码与终端", "程式碼與終端機"),
            Self::RemoteAccess => locale::text("Remote & Mobile", "远程与移动端", "遠端與行動端"),
        }
    }
}

/// Follow-up view to open immediately after onboarding finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnboardingPostAction {
    OpenPairing,
    OpenConnectionsSettings,
    OpenAgentAuth(AgentId),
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
    pub step: OnboardingStep,
    pub feature_tab: OnboardingFeatureTab,
    pub show_all_agents: bool,
    pub installing_agent_ids: BTreeSet<String>,
    pub agent_install_errors: std::collections::BTreeMap<String, String>,
    pub refreshing_agents: bool,
    pub selected_workspace_path: Option<String>,
    pub history_scan: OnboardingHistoryScanState,
    pub selected_history_folders: BTreeSet<String>,
    pub open_pairing_after_finish: bool,
    pub focus_handle: FocusHandle,
    pub scroll_handle: ScrollHandle,
    pub history_scan_task: Option<Task<()>>,
    pub agent_install_tasks: std::collections::BTreeMap<String, Task<()>>,
}

impl OnboardingState {
    pub fn new(open: bool, initial_step: u8, focus_handle: FocusHandle) -> Self {
        Self {
            open,
            reentry: false,
            step: OnboardingStep::from_index(initial_step),
            feature_tab: OnboardingFeatureTab::default(),
            show_all_agents: false,
            installing_agent_ids: BTreeSet::new(),
            agent_install_errors: std::collections::BTreeMap::new(),
            refreshing_agents: false,
            selected_workspace_path: None,
            history_scan: OnboardingHistoryScanState::Idle,
            selected_history_folders: BTreeSet::new(),
            open_pairing_after_finish: false,
            focus_handle,
            scroll_handle: ScrollHandle::new(),
            history_scan_task: None,
            agent_install_tasks: std::collections::BTreeMap::new(),
        }
    }

    pub fn is_first_run_open(&self) -> bool {
        self.open && !self.reentry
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

/// Renders the full-window onboarding takeover covering the desktop workbench.
pub(crate) fn render_onboarding_overlay(
    workbench: &VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let page_plate = theme::page_plate(is_dark);
    let viewport = window.viewport_size();
    let viewport_width = f32::from(viewport.width);
    let wide_layout = viewport_width >= SPLIT_STAGE_BREAKPOINT;
    let step = workbench.onboarding.step;
    let reentry = workbench.onboarding.reentry;
    let focus_handle = workbench.onboarding.focus_handle.clone();

    let chrome = render_window_chrome_strip(window, cx);
    let left_column = render_left_column(workbench, step, reentry, wide_layout, viewport_width, cx);
    let right_stage = wide_layout.then(|| render_right_stage(workbench, step, cx));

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
        .bg(page_plate)
        .text_color(cx.theme().foreground)
        .child(chrome)
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_stretch()
                .child(left_column)
                .when_some(right_stage, |this, stage| this.child(stage)),
        )
        .into_any_element()
}

fn render_window_chrome_strip(window: &Window, cx: &App) -> AnyElement {
    let window_controls = window_control_layout_for_onboarding(window);
    let is_linux = cfg!(target_os = "linux");
    let is_client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });
    let is_maximized = window.is_maximized();
    let wide_controls = !window.is_fullscreen();

    h_flex()
        .id("onboarding-title-bar")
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
                .id("onboarding-drag-region")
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

fn render_left_column(
    workbench: &VibexWorkbench,
    step: OnboardingStep,
    reentry: bool,
    wide_layout: bool,
    viewport_width: f32,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let right_pad = if wide_layout { 44.0 } else { 28.0 };
    let left_pad = if wide_layout { 54.0 } else { 28.0 };
    let content_width = if wide_layout {
        LEFT_RAIL_WIDTH - left_pad - right_pad
    } else {
        (viewport_width - right_pad * 2.0).clamp(300.0, 500.0)
    };

    let head = render_left_head(step, reentry, cx);
    let body = match step {
        OnboardingStep::Welcome => render_welcome_left(reentry, cx),
        OnboardingStep::Appearance => render_appearance_left(workbench, content_width, cx),
        OnboardingStep::Agents => render_agents_left(workbench, cx),
        OnboardingStep::Workspace => render_workspace_left(workbench, cx),
    };
    let foot = render_left_footer(workbench, step, reentry, cx);

    let scroll_handle = workbench.onboarding.scroll_handle.clone();

    v_flex()
        .id("onboarding-left-column")
        .h_full()
        .min_h_0()
        .when(wide_layout, |this| this.w(px(LEFT_RAIL_WIDTH)).flex_none())
        .when(!wide_layout, |this| {
            this.flex_1().w_full().max_w(px(560.0)).mx_auto()
        })
        .pt(px(8.0))
        .pb(px(24.0))
        .child(
            div()
                .w_full()
                .pl(px(left_pad))
                .pr(px(right_pad))
                .child(head),
        )
        .child(
            div()
                .id("onboarding-left-scroll")
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .track_scroll(&scroll_handle)
                .overflow_y_scroll()
                .pinned_scrollbar(&scroll_handle, ScrollbarAxis::Vertical)
                .child(
                    v_flex()
                        .w_full()
                        .min_h_full()
                        .justify_center()
                        .pl(px(left_pad))
                        .pr(px(right_pad))
                        .py(px(18.0))
                        .child(body),
                ),
        )
        .child(
            div()
                .w_full()
                .flex_none()
                .pt(px(12.0))
                .pl(px(left_pad))
                .pr(px(right_pad))
                .child(foot),
        )
        .into_any_element()
}

fn render_left_head(
    step: OnboardingStep,
    reentry: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let skip_label = if reentry {
        locale::text("Close", "关闭", "關閉")
    } else {
        locale::text("Skip", "跳过", "略過")
    };

    h_flex()
        .w_full()
        .min_h(px(28.0))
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
                    div()
                        .id(SharedString::from(format!(
                            "onboarding-step-bar-{}",
                            candidate.index()
                        )))
                        .py(px(6.0))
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

fn render_left_footer(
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
            .gap(px(8.0))
            .child(render_language_dropdown(workbench, cx))
            .child(
                Button::new("onboarding-welcome-remote")
                    .small()
                    .ghost()
                    .icon(Icon::default().path("icons/vibex/server.svg"))
                    .label(locale::text("Connect remote…", "连接远程…", "連線遠端…"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.complete_onboarding_with_action(
                            Some(OnboardingPostAction::OpenConnectionsSettings),
                            window,
                            cx,
                        );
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
        .gap(px(8.0))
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
            Some(next_step) => Button::new("onboarding-next-step")
                .primary()
                .label(locale::text("Continue", "继续", "繼續"))
                .icon(IconName::ArrowRight)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_onboarding_step(next_step, cx);
                }))
                .into_any_element(),
            None => Button::new("onboarding-finish")
                .primary()
                .label(finish_label)
                .icon(IconName::ArrowRight)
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
                        .max_w(px(148.0))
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

fn render_editorial_header(title: &'static str, lead: &'static str, cx: &App) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(28.0))
                .line_height(px(34.0))
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(
            div()
                .max_w(px(364.0))
                .text_size(px(13.5))
                .line_height(px(21.0))
                .text_color(cx.theme().muted_foreground)
                .child(lead),
        )
        .into_any_element()
}

fn panel_shadow(is_dark: bool, cx: &App) -> Vec<BoxShadow> {
    let ink = if is_dark {
        gpui::black()
    } else {
        cx.theme().foreground
    };
    vec![
        BoxShadow::new(
            px(0.0),
            px(1.0),
            ink.opacity(if is_dark { 0.34 } else { 0.06 }),
        )
        .blur_radius(px(2.0)),
        BoxShadow::new(
            px(0.0),
            px(10.0),
            ink.opacity(if is_dark { 0.28 } else { 0.05 }),
        )
        .blur_radius(px(24.0))
        .spread_radius(px(-6.0)),
    ]
}

fn stage_card_shadow(is_dark: bool, cx: &App) -> Vec<BoxShadow> {
    let ink = if is_dark {
        gpui::black()
    } else {
        cx.theme().foreground
    };
    vec![
        BoxShadow::new(
            px(0.0),
            px(2.0),
            ink.opacity(if is_dark { 0.40 } else { 0.07 }),
        )
        .blur_radius(px(6.0)),
        BoxShadow::new(
            px(0.0),
            px(18.0),
            ink.opacity(if is_dark { 0.42 } else { 0.11 }),
        )
        .blur_radius(px(38.0))
        .spread_radius(px(-10.0)),
    ]
}

fn elevated_panel(cx: &App) -> gpui::Div {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);
    v_flex()
        .w_full()
        .rounded(px(14.0))
        .bg(card_bg)
        .border_1()
        .border_color(cx.theme().border.opacity(if is_dark { 0.72 } else { 0.85 }))
        .shadow(panel_shadow(is_dark, cx))
}

fn render_welcome_left(reentry: bool, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);

    v_flex()
        .w_full()
        .gap(px(22.0))
        .child(
            div()
                .size(px(52.0))
                .rounded(px(15.0))
                .bg(card_bg)
                .border_1()
                .border_color(cx.theme().border.opacity(0.8))
                .shadow(panel_shadow(is_dark, cx))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::default()
                        .path("icons/vibex/vibex-mark.svg")
                        .size(px(28.0))
                        .text_color(cx.theme().primary),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(32.0))
                        .line_height(px(38.0))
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
                        .max_w(px(360.0))
                        .text_size(px(14.0))
                        .line_height(px(22.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "A local-first coding workbench for orchestrating AI Agents, reviewing code, and staying in flow across desktop and mobile.",
                            "本地优先的 AI 编程工作台，在一个界面里协同多个 Agent、审查代码，并在桌面与移动端随时衔接。",
                            "本機優先的 AI 程式工作台，在單一介面中協作多個 Agent、檢視程式碼，並在桌面與行動端無縫銜接。",
                        )),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .pt(px(2.0))
                .child(
                    Button::new("onboarding-welcome-start")
                        .primary()
                        .large()
                        .label(locale::text("Get started", "开始设置", "開始設定"))
                        .icon(IconName::ArrowRight)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_onboarding_step(OnboardingStep::Appearance, cx);
                        })),
                )
                .child(
                    Button::new("onboarding-welcome-skip-inline")
                        .ghost()
                        .label(if reentry {
                            locale::text("Close", "关闭", "關閉")
                        } else {
                            locale::text("Skip for now", "暂时跳过", "暫時略過")
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_onboarding(window, cx);
                        })),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(7.0))
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(
                    Icon::new(IconName::CircleCheck)
                        .size(px(13.0))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(locale::text(
                    "Local by default. Every step is optional and editable later.",
                    "默认全本地运行，每一步都可跳过并在设置中随时修改。",
                    "預設全程本機執行，每一步皆可略過並隨時於設定中調整。",
                )),
        )
        .into_any_element()
}

fn render_appearance_left(
    workbench: &VibexWorkbench,
    content_width: f32,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let strings = locale::strings(locale::current_locale());
    let appearance = &workbench.ui_state().appearance;
    let is_dark = cx.theme().is_dark();
    let close_behavior = workbench.ui_state().desktop_behavior.close_behavior;
    let picker_width = content_width.max(300.0);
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

    v_flex()
        .w_full()
        .gap(px(20.0))
        .child(render_editorial_header(
            locale::text("Make it yours", "定制你的外观", "自訂你的外觀"),
            locale::text(
                "Pick a theme mode and palette. Every change previews across the window immediately.",
                "选择主题模式与配色方案，整个窗口会实时呈现切换效果。",
                "選擇主題模式與配色方案，整個視窗會即時呈現切換效果。",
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
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(if is_dark {
                                    locale::text("Dark palette", "深色配色", "深色配色")
                                } else {
                                    locale::text("Light palette", "浅色配色", "淺色配色")
                                }),
                        )
                        .child(render_opposite_palette_dropdown(
                            opposite_mode,
                            opposite_palette,
                            cx,
                        )),
                )
                .child(render_palette_pills(active_mode, active_palette.id, cx)),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(strings.close_behavior),
                )
                .child(
                    elevated_panel(cx)
                        .p(px(4.0))
                        .gap(px(2.0))
                        .child(render_close_behavior_row(
                            "onboarding-close-background",
                            CloseBehavior::RunInBackground,
                            close_behavior == CloseBehavior::RunInBackground,
                            locale::text("Run in background", "后台运行", "背景執行"),
                            locale::text(
                                "Keep Agents and mobile pairing active in the tray",
                                "保持 Agent 与移动端连接在托盘后台运行",
                                "讓 Agent 與行動端連線於系統匣背景持續運作",
                            ),
                            cx,
                        ))
                        .child(render_close_behavior_row(
                            "onboarding-close-quit",
                            CloseBehavior::Quit,
                            close_behavior == CloseBehavior::Quit,
                            locale::text("Quit", "直接退出", "直接結束"),
                            locale::text(
                                "Exit Vibex completely when closing the window",
                                "关闭主窗口时直接退出应用",
                                "關閉主視窗時直接結束應用程式",
                            ),
                            cx,
                        )),
                ),
        )
        .into_any_element()
}

fn render_opposite_palette_dropdown(
    mode: GpuiThemeMode,
    selected: &'static GpuiThemeDefinition,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let entity = cx.weak_entity();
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
            menu = menu.min_w(px(176.0));
            for def in themes_for(mode) {
                let entity = entity.clone();
                let theme_id = def.id;
                menu = menu.item(
                    PopupMenuItem::new(def.name)
                        .checked(def.id == selected.id)
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.onboarding_set_theme_variant(mode, theme_id, window, cx);
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn render_palette_pills(
    mode: GpuiThemeMode,
    selected_id: &'static str,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);

    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(7.0))
        .children(themes_for(mode).map(|def: &'static GpuiThemeDefinition| {
            let selected = def.id == selected_id;
            let theme_id = def.id;
            let bg = theme::semantic_color_for(def, "background");
            let accent = theme::semantic_color_for(def, "sidebar-primary");
            let swatch_border = theme::semantic_color_for(def, "border");
            let chip_bg = if selected {
                mix(
                    card_bg,
                    cx.theme().primary,
                    if is_dark { 0.14 } else { 0.08 },
                )
            } else {
                card_bg
            };
            let chip_border = if selected {
                cx.theme().primary
            } else {
                cx.theme().border.opacity(0.8)
            };

            h_flex()
                .id(SharedString::from(format!(
                    "onboarding-palette-{mode:?}-{}",
                    def.id
                )))
                .items_center()
                .gap(px(6.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(9.0))
                .bg(chip_bg)
                .border_1()
                .border_color(chip_border)
                .hover(|this| this.bg(cx.theme().accent.opacity(0.45)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.onboarding_set_theme_variant(mode, theme_id, window, cx);
                }))
                .child(
                    div()
                        .w(px(16.0))
                        .h(px(11.0))
                        .rounded(px(3.5))
                        .overflow_hidden()
                        .border_1()
                        .border_color(swatch_border)
                        .flex()
                        .flex_row()
                        .bg(bg)
                        .child(div().flex_1().h_full().bg(bg))
                        .child(div().w(px(5.0)).h_full().bg(accent)),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_medium()
                        .text_color(if selected {
                            cx.theme().foreground
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(def.name),
                )
                .into_any_element()
        }))
        .into_any_element()
}

fn render_close_behavior_row(
    id: &'static str,
    behavior: CloseBehavior,
    selected: bool,
    title: &'static str,
    description: &'static str,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let row_bg = if selected {
        cx.theme()
            .primary
            .opacity(if is_dark { 0.12 } else { 0.07 })
    } else {
        gpui::transparent_black()
    };

    h_flex()
        .id(id)
        .w_full()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(row_bg)
        .hover(|this| this.bg(cx.theme().accent.opacity(0.42)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.onboarding_set_close_behavior(behavior, cx);
        }))
        .child(
            div()
                .size(px(15.0))
                .rounded_full()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(if selected {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .when(selected, |this| {
                    this.child(div().size(px(7.0)).rounded_full().bg(cx.theme().primary))
                }),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(description),
                ),
        )
        .into_any_element()
}

fn render_agents_left(workbench: &VibexWorkbench, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let agents = workbench.onboarding_agent_snapshots();
    let (primary, secondary) = partition_onboarding_agents(agents);
    let show_all = workbench.onboarding.show_all_agents;
    let refreshing = workbench.onboarding.refreshing_agents;
    let proxy_mode = workbench.ui_state().network_proxy.mode;

    let ready_count = agents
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
        .count();

    let status_pill = if ready_count > 0 {
        h_flex()
            .items_center()
            .gap(px(6.0))
            .px(px(9.0))
            .py(px(3.5))
            .rounded_full()
            .bg(cx.theme().success.opacity(0.14))
            .text_size(px(11.5))
            .font_medium()
            .text_color(cx.theme().success)
            .child(div().size(px(6.0)).rounded_full().bg(cx.theme().success))
            .child(match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => format!("{ready_count} 个已就绪"),
                locale::ResolvedLocale::ZhTw => format!("{ready_count} 個已就緒"),
                _ if ready_count == 1 => "1 ready".to_string(),
                _ => format!("{ready_count} ready"),
            })
    } else {
        h_flex()
            .items_center()
            .gap(px(6.0))
            .px(px(9.0))
            .py(px(3.5))
            .rounded_full()
            .bg(cx.theme().secondary)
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
        .child(render_editorial_header(
            locale::text("Your coding Agents", "连接编程 Agent", "連線程式 Agent"),
            locale::text(
                "Vibex detects local CLIs automatically. Install or sign in now, or continue without setting up an Agent.",
                "Vibex 会自动检测本机已安装的 CLI。现在安装或配置，也可以直接进入工作台后再说。",
                "Vibex 會自動偵測本機已安裝的 CLI。現在安裝或設定，也可以直接進入工作台後再說。",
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
                                    locale::text("Proxy (Custom)…", "代理（自定义）…", "代理（自訂）…")
                                } else {
                                    locale::text("Proxy…", "代理…", "代理…")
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
                                .icon(Icon::default().path("icons/vibex/rotate-ccw.svg"))
                                .label(if refreshing {
                                    locale::text("Checking…", "检测中…", "偵測中…")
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
            elevated_panel(cx)
                .p(px(18.0))
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(Spinner::new().small().color(cx.theme().primary))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Detecting installed Agents…",
                                    "正在检测本机已安装的 Agent…",
                                    "正在偵測本機已安裝的 Agent…",
                                )),
                        ),
                )
                .into_any_element()
        } else {
            elevated_panel(cx)
                .p(px(6.0))
                .gap(px(2.0))
                .children(
                    visible_agents
                        .into_iter()
                        .map(|agent| render_agent_row(workbench, agent, cx)),
                )
                .when(!secondary.is_empty(), |this| {
                    let count = secondary.len();
                    this.child(
                        div()
                            .w_full()
                            .pt(px(4.0))
                            .border_t_1()
                            .border_color(cx.theme().border.opacity(0.45))
                            .child(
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
                                        locale::text("Show fewer", "收起更多", "收起更多")
                                            .to_string()
                                    } else {
                                        match locale::current_locale() {
                                            locale::ResolvedLocale::ZhCn => {
                                                format!("展开更多 Agent（{count}）")
                                            }
                                            locale::ResolvedLocale::ZhTw => {
                                                format!("展開更多 Agent（{count}）")
                                            }
                                            _ => format!("Show {count} more Agents"),
                                        }
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.onboarding.show_all_agents =
                                            !this.onboarding.show_all_agents;
                                        cx.notify();
                                    })),
                            ),
                    )
                })
                .into_any_element()
        })
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "You can install, switch, or add custom Agents anytime in Config Center.",
                    "之后可随时在配置中心安装、切换或添加自定义 Agent。",
                    "之後可隨時在設定中心安裝、切換或新增自訂 Agent。",
                )),
        )
        .into_any_element()
}

fn render_agent_row(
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

    let installed_version = agent
        .managed_install
        .installed_version
        .as_deref()
        .filter(|v| !v.trim().is_empty());

    let subtitle = if let Some(err) = local_error.as_deref() {
        err.to_string()
    } else if matches!(status, OnboardingAgentStatus::Installing) {
        locale::text("Installing…", "正在安装…", "正在安裝…").to_string()
    } else if let Some(version) = installed_version {
        if matches!(status, OnboardingAgentStatus::Ready) {
            format!("v{}", version.trim_start_matches('v'))
        } else {
            match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => {
                    format!("v{} · 需登录或配置", version.trim_start_matches('v'))
                }
                locale::ResolvedLocale::ZhTw => {
                    format!("v{} · 需登入或設定", version.trim_start_matches('v'))
                }
                _ => format!("v{} · Sign in to use", version.trim_start_matches('v')),
            }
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
                locale::text("Installing…", "正在安装…", "正在安裝…").to_string()
            }
        }
    };

    let trailing: AnyElement = match status {
        OnboardingAgentStatus::Ready => h_flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .font_medium()
            .text_color(cx.theme().success)
            .child(div().size(px(6.0)).rounded_full().bg(cx.theme().success))
            .child(locale::text("Ready", "就绪", "就緒"))
            .into_any_element(),
        OnboardingAgentStatus::Installed => {
            let agent_id_for_auth = agent.id.clone();
            Button::new(SharedString::from(format!(
                "onboarding-agent-config-{agent_id_str}"
            )))
            .xsmall()
            .outline()
            .label(locale::text("Configure…", "去配置…", "去設定…"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.complete_onboarding_with_action(
                    Some(OnboardingPostAction::OpenAgentAuth(
                        agent_id_for_auth.clone(),
                    )),
                    window,
                    cx,
                );
            }))
            .into_any_element()
        }
        OnboardingAgentStatus::Installing => h_flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .text_size(px(11.5))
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

    h_flex()
        .id(SharedString::from(format!(
            "onboarding-agent-row-{agent_id_str}"
        )))
        .w_full()
        .items_center()
        .gap(px(11.0))
        .px(px(9.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .hover(|this| this.bg(cx.theme().accent.opacity(if is_dark { 0.32 } else { 0.45 })))
        .child(
            div()
                .size(px(34.0))
                .rounded(px(9.0))
                .flex_none()
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border.opacity(0.7))
                .flex()
                .items_center()
                .justify_center()
                .child(assets::agent_brand_icon(
                    &agent_id_str,
                    px(19.0),
                    Some(cx.theme().foreground),
                )),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_medium()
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

fn render_workspace_left(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let selected_path = workbench.onboarding.selected_workspace_path.as_deref();
    let open_pairing = workbench.onboarding.open_pairing_after_finish;
    let is_local = workbench.onboarding_is_local_authority();

    let history_section = is_local
        .then(|| render_compact_history_section(workbench, cx))
        .flatten();

    v_flex()
        .w_full()
        .gap(px(18.0))
        .child(render_editorial_header(
            locale::text("Ready to start", "准备就绪，开始使用", "準備就緒，開始使用"),
            locale::text(
                "Optionally pick a project folder to open right away, or jump straight into Vibex.",
                "可选一个项目目录直接打开，也可以不选目录先进入工作台。",
                "可選一個專案目錄直接開啟，也可以不選目錄先進入工作台。",
            ),
            cx,
        ))
        .child(
            elevated_panel(cx)
                .child(render_workspace_folder_row(selected_path, cx))
                .when_some(history_section, |this, section| {
                    this.child(
                        div()
                            .w_full()
                            .h(px(1.0))
                            .bg(cx.theme().border.opacity(0.55)),
                    )
                    .child(section)
                })
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(cx.theme().border.opacity(0.55)),
                )
                .child(render_mobile_pairing_row(open_pairing, cx)),
        )
        .into_any_element()
}

fn render_workspace_folder_row(
    selected_path: Option<&str>,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let has_path = selected_path.is_some();

    h_flex()
        .w_full()
        .items_center()
        .gap(px(12.0))
        .p(px(14.0))
        .child(
            div()
                .size(px(36.0))
                .rounded(px(10.0))
                .flex_none()
                .bg(if has_path {
                    cx.theme().primary.opacity(0.14)
                } else {
                    cx.theme().secondary
                })
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(17.0))
                        .text_color(if has_path {
                            cx.theme().primary
                        } else {
                            cx.theme().foreground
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
                                "Skip to start directly without a folder",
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
                            locale::text("Change…", "更换…", "更換…")
                        } else {
                            locale::text("Choose…", "选择…", "選擇…")
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.onboarding_open_directory_picker(window, cx);
                        })),
                ),
        )
        .into_any_element()
}

fn render_compact_history_section(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    match &workbench.onboarding.history_scan {
        OnboardingHistoryScanState::Idle | OnboardingHistoryScanState::Failed(_) => None,
        OnboardingHistoryScanState::Scanning => Some(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .child(Spinner::new().small().color(cx.theme().primary))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Scanning local CLI history…",
                            "正在扫描本机 CLI 历史会话…",
                            "正在掃描本機 CLI 歷史會話…",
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
                    .gap(px(8.0))
                    .p(px(14.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        Icon::default()
                                            .path("icons/vibex/import.svg")
                                            .size(px(14.0))
                                            .text_color(cx.theme().primary),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(match locale::current_locale() {
                                                locale::ResolvedLocale::ZhCn => {
                                                    format!("导入本机历史（发现 {total_new} 条）")
                                                }
                                                locale::ResolvedLocale::ZhTw => {
                                                    format!("匯入本機歷史（發現 {total_new} 筆）")
                                                }
                                                _ => format!(
                                                    "Import local history ({total_new} found)"
                                                ),
                                            }),
                                    ),
                            )
                            .child(
                                Button::new("onboarding-history-review-all")
                                    .xsmall()
                                    .ghost()
                                    .label(locale::text("Review all…", "查看全部…", "檢視全部…"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.onboarding_open_history_import_dialog(window, cx);
                                    })),
                            ),
                    )
                    .child(v_flex().w_full().gap(px(4.0)).children(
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
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(if checked {
                                    cx.theme().primary.opacity(0.08)
                                } else {
                                    cx.theme().secondary.opacity(0.55)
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
                                            locale::ResolvedLocale::ZhCn => {
                                                format!("{count} 条")
                                            }
                                            locale::ResolvedLocale::ZhTw => {
                                                format!("{count} 筆")
                                            }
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

fn render_mobile_pairing_row(open_pairing: bool, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(12.0))
        .p(px(14.0))
        .child(
            div()
                .size(px(36.0))
                .rounded(px(10.0))
                .flex_none()
                .bg(if open_pairing {
                    cx.theme().primary.opacity(0.14)
                } else {
                    cx.theme().secondary
                })
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::default()
                        .path("icons/vibex/smartphone.svg")
                        .size(px(17.0))
                        .text_color(if open_pairing {
                            cx.theme().primary
                        } else {
                            cx.theme().foreground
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
                        .truncate()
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

// ============================================================================
// Right Atmospheric Visual Stage
// ============================================================================

fn render_right_stage(
    workbench: &VibexWorkbench,
    step: OnboardingStep,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let sidebar_bg = theme::semantic_color("sidebar", is_dark);
    let page_bg = cx.theme().background;
    let primary = cx.theme().primary;

    let sky_top = mix(sidebar_bg, primary, if is_dark { 0.14 } else { 0.08 });
    let sky_bottom = mix(page_bg, sidebar_bg, if is_dark { 0.72 } else { 0.50 });
    let ambient_glow = primary.opacity(if is_dark { 0.16 } else { 0.10 });

    let stage_scene = match step {
        OnboardingStep::Welcome => render_welcome_stage(workbench, cx),
        OnboardingStep::Appearance => render_appearance_stage(workbench, cx),
        OnboardingStep::Agents => render_agents_stage(workbench, cx),
        OnboardingStep::Workspace => render_workspace_stage(workbench, cx),
    };

    div()
        .id("onboarding-right-stage-outer")
        .flex_1()
        .min_w_0()
        .h_full()
        .pr(px(14.0))
        .pb(px(14.0))
        .child(
            div()
                .id("onboarding-right-stage")
                .relative()
                .size_full()
                .rounded(px(18.0))
                .overflow_hidden()
                .border_1()
                .border_color(cx.theme().border.opacity(if is_dark { 0.55 } else { 0.75 }))
                .bg(linear_gradient(
                    165.0,
                    linear_color_stop(sky_top, 0.0),
                    linear_color_stop(sky_bottom, 1.0),
                ))
                // Soft ambient top wash for atmospheric depth.
                .child(div().absolute().top_0().left_0().right_0().h(px(260.0)).bg(
                    linear_gradient(
                        180.0,
                        linear_color_stop(ambient_glow, 0.0),
                        linear_color_stop(ambient_glow.opacity(0.0), 1.0),
                    ),
                ))
                .child(
                    v_flex()
                        .relative()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .px(px(32.0))
                        .py(px(28.0))
                        .child(stage_scene),
                ),
        )
        .into_any_element()
}

fn render_welcome_stage(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);
    let active_tab = workbench.onboarding.feature_tab;

    let constellation = h_flex()
        .items_end()
        .justify_center()
        .gap(px(14.0))
        .children(
            SHOWCASE_AGENT_IDS
                .iter()
                .enumerate()
                .map(|(idx, agent_id)| {
                    let offset_bottom = match idx {
                        0 | 4 => 0.0,
                        1 | 3 => 12.0,
                        _ => 18.0,
                    };
                    let tile_size = if idx == 2 { 50.0 } else { 44.0 };
                    let icon_size = if idx == 2 { 24.0 } else { 21.0 };
                    div()
                        .mb(px(offset_bottom))
                        .size(px(tile_size))
                        .rounded(px(14.0))
                        .bg(card_bg)
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.75))
                        .shadow(stage_card_shadow(is_dark, cx))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(assets::agent_brand_icon(
                            agent_id,
                            px(icon_size),
                            Some(cx.theme().foreground),
                        ))
                        .into_any_element()
                }),
        );

    let (preview_pill_icon, preview_pill_text, preview_caption) = match active_tab {
        OnboardingFeatureTab::MultiAgent => (
            "icons/vibex/sparkles.svg",
            locale::text(
                "Claude · Codex · Gemini running in parallel",
                "Claude · Codex · Gemini 并行协作",
                "Claude · Codex · Gemini 並行協作",
            ),
            locale::text(
                "Switch Agents or run multiple sessions side by side in one timeline.",
                "在统一时间线中切换 Agent 或并行推进多个任务会话。",
                "在統一時間線中切換 Agent 或並行推進多個任務會話。",
            ),
        ),
        OnboardingFeatureTab::Workbench => (
            "icons/vibex/file-terminal.svg",
            locale::text(
                "Editor · Git diff · Integrated terminal",
                "代码编辑 · Git 差异 · 集成终端",
                "程式碼編輯 · Git 差異 · 整合終端機",
            ),
            locale::text(
                "Inspect diffs, edit files, and run commands right beside every Agent turn.",
                "在每次对话旁直接审阅变更、编辑文件并运行终端命令。",
                "在每次對話旁直接檢視變更、編輯檔案並執行終端機指令。",
            ),
        ),
        OnboardingFeatureTab::RemoteAccess => (
            "icons/vibex/smartphone.svg",
            locale::text(
                "Desktop ↔ Mobile · End-to-end encrypted",
                "桌面 ↔ 移动端 · 端到端加密",
                "桌面 ↔ 行動端 · 端對端加密",
            ),
            locale::text(
                "Continue sessions, approve tool calls, and check progress from your phone.",
                "离开电脑也能在手机上查看进度、回复消息与审批工具调用。",
                "離開電腦也能在手機上檢視進度、回覆訊息與審批工具呼叫。",
            ),
        ),
    };

    let hero_card = v_flex()
        .w_full()
        .max_w(px(420.0))
        .rounded(px(20.0))
        .bg(card_bg)
        .border_1()
        .border_color(cx.theme().border.opacity(if is_dark { 0.72 } else { 0.85 }))
        .shadow(stage_card_shadow(is_dark, cx))
        .p(px(22.0))
        .gap(px(16.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    Icon::default()
                        .path("icons/vibex/vibex-mark.svg")
                        .size(px(20.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "What are we building today?",
                            "今天准备一起构建什么？",
                            "今天準備一起建構什麼？",
                        )),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .rounded(px(14.0))
                .bg(cx
                    .theme()
                    .secondary
                    .opacity(if is_dark { 0.8 } else { 0.9 }))
                .border_1()
                .border_color(cx.theme().border.opacity(0.6))
                .p(px(14.0))
                .gap(px(18.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::default()
                                .path(preview_pill_icon)
                                .size(px(14.0))
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(preview_pill_text),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(stage_mini_chip(
                                    "icons/vibex/folder.svg",
                                    locale::text("workspace", "工作区", "工作區"),
                                    false,
                                    cx,
                                ))
                                .child(stage_mini_chip(
                                    "icons/vibex/claude.svg",
                                    "Agent",
                                    true,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .size(px(26.0))
                                .rounded_full()
                                .bg(cx.theme().primary)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::ArrowUp)
                                        .size(px(13.0))
                                        .text_color(cx.theme().primary_foreground),
                                ),
                        ),
                ),
        );

    let tab_switcher = h_flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .p(px(4.0))
        .rounded_full()
        .bg(card_bg.opacity(if is_dark { 0.85 } else { 0.92 }))
        .border_1()
        .border_color(cx.theme().border.opacity(0.7))
        .children(OnboardingFeatureTab::ALL.into_iter().map(|tab| {
            let active = tab == active_tab;
            Button::new(SharedString::from(format!("onboarding-stage-tab-{tab:?}")))
                .xsmall()
                .rounded(px(999.0))
                .when(active, |btn| btn.primary())
                .when(!active, |btn| btn.ghost())
                .label(tab.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding.feature_tab = tab;
                    cx.notify();
                }))
                .into_any_element()
        }));

    v_flex()
        .w_full()
        .max_w(px(480.0))
        .items_center()
        .gap(px(20.0))
        .child(constellation)
        .child(hero_card)
        .child(
            v_flex()
                .items_center()
                .gap(px(10.0))
                .child(tab_switcher)
                .child(
                    div()
                        .max_w(px(380.0))
                        .text_center()
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(preview_caption),
                ),
        )
        .into_any_element()
}

fn stage_mini_chip(
    icon_path: &'static str,
    label: &'static str,
    highlighted: bool,
    cx: &App,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);
    h_flex()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded_full()
        .bg(if highlighted {
            card_bg
        } else {
            card_bg.opacity(0.55)
        })
        .border_1()
        .border_color(
            cx.theme()
                .border
                .opacity(if highlighted { 0.75 } else { 0.45 }),
        )
        .child(
            Icon::default()
                .path(icon_path)
                .size(px(12.0))
                .text_color(if highlighted {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                }),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_medium()
                .text_color(if highlighted {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                })
                .child(label),
        )
        .into_any_element()
}

fn render_appearance_stage(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let appearance = &workbench.ui_state().appearance;
    let active_mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let active_palette = resolve_selection(&appearance.theme_selection, active_mode);
    let close_behavior = workbench.ui_state().desktop_behavior.close_behavior;

    let bg = cx.theme().background;
    let sidebar = theme::semantic_color("sidebar", is_dark);
    let card = theme::semantic_color("card", is_dark);
    let border = cx.theme().border;
    let primary = cx.theme().primary;
    let success = cx.theme().success;
    let danger = cx.theme().danger;
    let muted_fg = cx.theme().muted_foreground;

    let mini_window = v_flex()
        .w_full()
        .max_w(px(460.0))
        .rounded(px(16.0))
        .overflow_hidden()
        .bg(bg)
        .border_1()
        .border_color(border.opacity(if is_dark { 0.8 } else { 0.9 }))
        .shadow(stage_card_shadow(is_dark, cx))
        // Mini title bar
        .child(
            h_flex()
                .w_full()
                .h(px(34.0))
                .px(px(12.0))
                .items_center()
                .justify_between()
                .bg(sidebar)
                .border_b_1()
                .border_color(border.opacity(0.65))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().size(px(8.0)).rounded_full().bg(danger.opacity(0.65)))
                        .child(
                            div()
                                .size(px(8.0))
                                .rounded_full()
                                .bg(cx.theme().warning.opacity(0.65)),
                        )
                        .child(div().size(px(8.0)).rounded_full().bg(success.opacity(0.65))),
                )
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(2.5))
                        .rounded_full()
                        .bg(bg.opacity(0.85))
                        .text_size(px(10.5))
                        .font_medium()
                        .text_color(muted_fg)
                        .child("Vibex"),
                )
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(primary.opacity(0.14))
                        .text_size(px(10.0))
                        .font_medium()
                        .text_color(primary)
                        .child(active_palette.name),
                ),
        )
        // Mini split workbench body
        .child(
            h_flex()
                .w_full()
                .h(px(252.0))
                .items_stretch()
                // Mini sidebar
                .child(
                    v_flex()
                        .w(px(136.0))
                        .flex_none()
                        .h_full()
                        .bg(sidebar)
                        .border_r_1()
                        .border_color(border.opacity(0.6))
                        .p(px(10.0))
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    Icon::new(IconName::Folder)
                                        .size(px(12.0))
                                        .text_color(muted_fg),
                                )
                                .child(skeleton_bar(
                                    66.0,
                                    7.0,
                                    cx.theme().foreground.opacity(0.28),
                                )),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .py(px(7.0))
                                .rounded(px(8.0))
                                .bg(primary.opacity(0.14))
                                .child(div().size(px(6.0)).rounded_full().bg(primary))
                                .child(skeleton_bar(72.0, 7.0, primary.opacity(0.7))),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .py(px(6.0))
                                .child(div().size(px(6.0)).rounded_full().bg(success.opacity(0.8)))
                                .child(skeleton_bar(60.0, 6.5, border)),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .py(px(6.0))
                                .child(div().size(px(6.0)).rounded_full().bg(border))
                                .child(skeleton_bar(50.0, 6.5, border)),
                        ),
                )
                // Mini timeline + diff + composer
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .bg(bg)
                        .p(px(14.0))
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(10.0))
                                // User bubble
                                .child(
                                    h_flex().w_full().justify_end().child(
                                        div()
                                            .px(px(10.0))
                                            .py(px(7.0))
                                            .rounded(px(10.0))
                                            .bg(cx.theme().secondary)
                                            .child(skeleton_bar(
                                                126.0,
                                                7.0,
                                                cx.theme().foreground.opacity(0.26),
                                            )),
                                    ),
                                )
                                // Agent response + code diff strip
                                .child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(6.0))
                                        .p(px(10.0))
                                        .rounded(px(11.0))
                                        .bg(card)
                                        .border_1()
                                        .border_color(border.opacity(0.65))
                                        .child(skeleton_bar(
                                            168.0,
                                            7.0,
                                            cx.theme().foreground.opacity(0.28),
                                        ))
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .gap(px(4.0))
                                                .p(px(7.0))
                                                .rounded(px(7.0))
                                                .bg(sidebar)
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .w(px(3.0))
                                                                .h(px(10.0))
                                                                .rounded_full()
                                                                .bg(success),
                                                        )
                                                        .child(skeleton_bar(
                                                            118.0,
                                                            6.0,
                                                            success.opacity(0.45),
                                                        )),
                                                )
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .w(px(3.0))
                                                                .h(px(10.0))
                                                                .rounded_full()
                                                                .bg(danger.opacity(0.8)),
                                                        )
                                                        .child(skeleton_bar(
                                                            86.0,
                                                            6.0,
                                                            danger.opacity(0.35),
                                                        )),
                                                ),
                                        ),
                                ),
                        )
                        // Mini composer bar
                        .child(
                            h_flex()
                                .w_full()
                                .h(px(32.0))
                                .px(px(10.0))
                                .items_center()
                                .justify_between()
                                .rounded(px(10.0))
                                .bg(card)
                                .border_1()
                                .border_color(border.opacity(0.7))
                                .child(skeleton_bar(104.0, 6.5, border))
                                .child(div().size(px(18.0)).rounded_full().bg(primary)),
                        ),
                ),
        );

    let token_pill = h_flex()
        .items_center()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(8.0))
        .rounded_full()
        .bg(card)
        .border_1()
        .border_color(border.opacity(0.75))
        .shadow(panel_shadow(is_dark, cx))
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .child(swatch_dot(bg, border))
                .child(swatch_dot(sidebar, border))
                .child(swatch_dot(card, border))
                .child(swatch_dot(primary, primary)),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(active_palette.name),
        )
        .child(div().w(px(1.0)).h(px(12.0)).bg(border))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(muted_fg)
                .child(match close_behavior {
                    CloseBehavior::RunInBackground => {
                        locale::text("Tray background", "托盘后台运行", "系統匣背景執行")
                    }
                    CloseBehavior::Quit => {
                        locale::text("Quit on close", "关闭即退出", "關閉即結束")
                    }
                }),
        );

    v_flex()
        .w_full()
        .max_w(px(480.0))
        .items_center()
        .gap(px(20.0))
        .child(mini_window)
        .child(token_pill)
        .into_any_element()
}

fn render_agents_stage(workbench: &VibexWorkbench, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);
    let agents = workbench.onboarding_agent_snapshots();

    let detected: Vec<&AgentSnapshotEntry> = agents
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
        .take(4)
        .collect();

    if detected.is_empty() {
        let tiles = h_flex()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .children(SHOWCASE_AGENT_IDS.iter().map(|agent_id| {
                div()
                    .size(px(48.0))
                    .rounded(px(14.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .shadow(stage_card_shadow(is_dark, cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(assets::agent_brand_icon(
                        agent_id,
                        px(23.0),
                        Some(cx.theme().foreground),
                    ))
                    .into_any_element()
            }));

        return v_flex()
            .w_full()
            .max_w(px(440.0))
            .items_center()
            .gap(px(20.0))
            .child(tiles)
            .child(
                v_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(locale::text(
                                "Bring your favorite Agents",
                                "兼容你熟悉的各类 Agent",
                                "相容你熟悉的各類 Agent",
                            )),
                    )
                    .child(
                        div()
                            .max_w(px(340.0))
                            .text_center()
                            .text_size(px(12.5))
                            .line_height(px(19.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "Install one with a click on the left, or jump right in and configure anytime later.",
                                "可在左侧一键安装，也可以先跳过进入工作台，之后随时配置。",
                                "可在左側一鍵安裝，也可以先略過進入工作台，之後隨時設定。",
                            )),
                    ),
            )
            .into_any_element();
    }

    let menu_card = v_flex()
        .w_full()
        .max_w(px(360.0))
        .rounded(px(18.0))
        .bg(card_bg)
        .border_1()
        .border_color(cx.theme().border.opacity(0.8))
        .shadow(stage_card_shadow(is_dark, cx))
        .p(px(10.0))
        .gap(px(4.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .py(px(6.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Detected on this machine",
                            "本机已检测到的 Agent",
                            "本機已偵測到的 Agent",
                        )),
                )
                .child(div().size(px(7.0)).rounded_full().bg(cx.theme().success)),
        )
        .children(detected.iter().enumerate().map(|(index, agent)| {
            let selected = index == 0;
            let ready = agent_readiness_status(agent, false) == OnboardingAgentStatus::Ready;
            let version = agent
                .managed_install
                .installed_version
                .as_deref()
                .filter(|v| !v.trim().is_empty());

            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.0))
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(11.0))
                .bg(if selected {
                    cx.theme()
                        .primary
                        .opacity(if is_dark { 0.16 } else { 0.09 })
                } else {
                    gpui::transparent_black()
                })
                .child(assets::agent_brand_icon(
                    agent.id.as_str(),
                    px(19.0),
                    Some(cx.theme().foreground),
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(agent.label.clone()),
                        )
                        .when_some(version, |this, version| {
                            this.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("v{}", version.trim_start_matches('v'))),
                            )
                        }),
                )
                .child(if selected {
                    Icon::new(IconName::Check)
                        .size(px(14.0))
                        .text_color(cx.theme().primary)
                        .into_any_element()
                } else if ready {
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(cx.theme().success)
                        .into_any_element()
                } else {
                    div().into_any_element()
                })
                .into_any_element()
        }));

    v_flex()
        .w_full()
        .max_w(px(440.0))
        .items_center()
        .gap(px(18.0))
        .child(menu_card)
        .child(
            div()
                .text_center()
                .text_size(px(12.5))
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Ready to launch directly from the new session composer.",
                    "进入工作台后即可在新建会话中直接调用这些 Agent。",
                    "進入工作台後即可在新建會話中直接呼叫這些 Agent。",
                )),
        )
        .into_any_element()
}

fn render_workspace_stage(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);
    let selected_path = workbench.onboarding.selected_workspace_path.as_deref();
    let open_pairing = workbench.onboarding.open_pairing_after_finish;
    let selected_history_count = match &workbench.onboarding.history_scan {
        OnboardingHistoryScanState::Ready(scan) => {
            selected_history_import_items(scan, &workbench.onboarding.selected_history_folders)
                .len()
        }
        _ => 0,
    };

    let workspace_node = stage_topology_node(
        "icons/vibex/folder.svg",
        match selected_path {
            Some(path) => folder_display_name(path),
            None => locale::text("Any workspace", "任意工作区", "任意工作區").to_string(),
        },
        match selected_path {
            Some(path) => path.to_string(),
            None => locale::text(
                "Open folder anytime",
                "随时添加项目目录",
                "隨時加入專案目錄",
            )
            .to_string(),
        },
        selected_path.is_some(),
        cx,
    );

    let mobile_node = stage_topology_node(
        "icons/vibex/smartphone.svg",
        locale::text("Vibex Mobile", "Vibex 移动端", "Vibex 行動端").to_string(),
        if open_pairing {
            locale::text(
                "Will open QR pairing",
                "完成后打开二维码配对",
                "完成後開啟 QR 配對",
            )
            .to_string()
        } else {
            locale::text(
                "Pair anytime in toolbar",
                "可在顶栏随时配对",
                "可在頂列隨時配對",
            )
            .to_string()
        },
        open_pairing,
        cx,
    );

    let runtime_subtitle = if selected_history_count > 0 {
        match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => {
                format!("本地就绪 · 将导入 {selected_history_count} 条历史")
            }
            locale::ResolvedLocale::ZhTw => {
                format!("本機就緒 · 將匯入 {selected_history_count} 筆歷史")
            }
            _ => format!("Ready locally · Importing {selected_history_count} sessions"),
        }
    } else {
        locale::text(
            "Local runtime · Ready",
            "本机运行时 · 已就绪",
            "本機執行時 · 已就緒",
        )
        .to_string()
    };

    let hub_pill = h_flex()
        .items_center()
        .gap(px(12.0))
        .px(px(18.0))
        .py(px(12.0))
        .rounded_full()
        .bg(card_bg)
        .border_1()
        .border_color(
            cx.theme()
                .primary
                .opacity(if is_dark { 0.45 } else { 0.35 }),
        )
        .shadow(stage_card_shadow(is_dark, cx))
        .child(
            div()
                .size(px(34.0))
                .rounded_full()
                .bg(cx.theme().primary.opacity(0.14))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::default()
                        .path("icons/vibex/vibex-mark.svg")
                        .size(px(19.0))
                        .text_color(cx.theme().primary),
                ),
        )
        .child(
            v_flex()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child("Vibex Desktop"),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().size(px(6.5)).rounded_full().bg(cx.theme().success))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(cx.theme().muted_foreground)
                                .child(runtime_subtitle),
                        ),
                ),
        );

    v_flex()
        .w_full()
        .max_w(px(460.0))
        .items_center()
        .gap(px(0.0))
        .child(
            h_flex()
                .w_full()
                .gap(px(12.0))
                .child(workspace_node)
                .child(mobile_node),
        )
        // Connector stem
        .child(
            v_flex()
                .items_center()
                .child(div().w(px(1.5)).h(px(22.0)).bg(cx.theme().border))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(card_bg)
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.75))
                        .text_size(px(11.0))
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(div().size(px(6.0)).rounded_full().bg(cx.theme().success))
                        .child(locale::text(
                            "Local-first · Private",
                            "本地优先 · 私密可控",
                            "本機優先 · 私密可控",
                        )),
                )
                .child(div().w(px(1.5)).h(px(22.0)).bg(cx.theme().border)),
        )
        .child(hub_pill)
        .child(
            div()
                .pt(px(20.0))
                .text_center()
                .text_size(px(12.5))
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Your code, sessions, and Agents stay on this machine.",
                    "你的代码、会话与 Agent 运行都保留在你的本机。",
                    "你的程式碼、會話與 Agent 執行都保留在你的本機。",
                )),
        )
        .into_any_element()
}

fn stage_topology_node(
    icon_path: &'static str,
    title: String,
    subtitle: String,
    highlighted: bool,
    cx: &App,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let card_bg = theme::semantic_color("card", is_dark);

    h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(10.0))
        .p(px(13.0))
        .rounded(px(14.0))
        .bg(card_bg)
        .border_1()
        .border_color(if highlighted {
            cx.theme().primary.opacity(0.75)
        } else {
            cx.theme().border.opacity(0.75)
        })
        .shadow(stage_card_shadow(is_dark, cx))
        .child(
            div()
                .size(px(34.0))
                .rounded(px(10.0))
                .flex_none()
                .bg(if highlighted {
                    cx.theme().primary.opacity(0.14)
                } else {
                    cx.theme().secondary
                })
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::default()
                        .path(icon_path)
                        .size(px(17.0))
                        .text_color(if highlighted {
                            cx.theme().primary
                        } else {
                            cx.theme().foreground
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
                        .text_size(px(12.5))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(if highlighted {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        })
                        .truncate()
                        .child(subtitle),
                ),
        )
        .into_any_element()
}

fn skeleton_bar(width: f32, height: f32, color: Hsla) -> AnyElement {
    div()
        .w(px(width))
        .h(px(height))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

fn swatch_dot(fill: Hsla, border: Hsla) -> AnyElement {
    div()
        .size(px(11.0))
        .rounded_full()
        .bg(fill)
        .border_1()
        .border_color(border)
        .into_any_element()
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

/// Compact modal dialog for configuring network proxy settings from Step 3
/// without leaving onboarding.
struct OnboardingProxyDialog {
    workbench: WeakEntity<VibexWorkbench>,
    mode: NetworkProxyMode,
    url_input: Entity<InputState>,
    bypass_input: Entity<InputState>,
}

impl OnboardingProxyDialog {
    fn new(
        workbench: WeakEntity<VibexWorkbench>,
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
            workbench,
            mode: initial.mode,
            url_input,
            bypass_input,
        }
    }

    fn apply_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.mode;
        let url = self.url_input.read(cx).value().to_string();
        let bypass = self.bypass_input.read(cx).value().to_string();
        let applied = self
            .workbench
            .update(cx, |workbench, cx| {
                workbench.onboarding_apply_network_proxy(
                    NetworkProxyUiState {
                        mode,
                        proxy_url: (!url.trim().is_empty()).then_some(url.trim().to_string()),
                        bypass,
                    },
                    cx,
                )
            })
            .unwrap_or(false);
        if applied {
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
                    .gap(px(6.0))
                    .children(modes.into_iter().map(|(mode, label)| {
                        let active = self.mode == mode;
                        Button::new(SharedString::from(format!(
                            "onboarding-proxy-mode-{mode:?}"
                        )))
                        .small()
                        .when(active, |btn| btn.primary())
                        .when(!active, |btn| btn.outline())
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
    let dialog_view = cx.new(|cx| OnboardingProxyDialog::new(weak_wb, &current, window, cx));
    let dialog_entity = dialog_view.downgrade();
    let title = locale::text("Network proxy", "网络代理", "網路代理");
    let viewport = window.viewport_size();
    let dialog_width = (f32::from(viewport.width) - 48.0).clamp(320.0, 480.0);

    window.open_dialog(cx, move |dialog, _, cx| {
        let is_dark = cx.theme().is_dark();
        let popover = theme::semantic_color("popover", is_dark);
        let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
        let footer = dialog_entity
            .update(cx, |view, cx| view.render_footer(cx))
            .unwrap_or_else(|_| div().into_any_element());
        let content_view = dialog_view.clone();

        dialog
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
    });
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
}
