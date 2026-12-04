//! Full-window first-launch onboarding flow for Vibex Desktop.
//!
//! Covers the entire workbench window so first-time users configure language,
//! appearance, Agents, and an optional starting folder before landing in the
//! workbench. Progression is deliberately non-blocking: every step can advance
//! immediately without completing optional setup, and a top-level Skip control
//! exits straight into the workbench at any point.

use std::collections::BTreeSet;
use std::path::Path;

use gpui::{
    AnyElement, App, Context, Decorations, Entity, FocusHandle, IntoElement, KeyDownEvent,
    MouseButton, Render, ScrollHandle, SharedString, Task, WeakEntity, Window, WindowControlArea,
    div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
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
use crate::spinner::Spinner;
use crate::theme;

const PRIMARY_FEATURED_AGENT_IDS: &[&str] = &["claude", "codex"];
const HISTORY_PREVIEW_FOLDER_LIMIT: usize = 3;
const STAGE_MAX_WIDTH: f32 = 760.0;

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

/// Interactive preview tabs on Step 1.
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
            Self::RemoteAccess => locale::text("Remote Access", "远程与移动端", "遠端與行動端"),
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

/// Renders the full-window onboarding surface inside [`VibexWorkbench`].
pub(crate) fn render_onboarding_overlay(
    workbench: &mut VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let plate = theme::page_plate(is_dark);
    let border = cx.theme().border;
    let foreground = cx.theme().foreground;
    let viewport = window.viewport_size();
    let viewport_width = f32::from(viewport.width);
    let compact_header = viewport_width < 680.0;
    let step = workbench.onboarding.step;
    let reentry = workbench.onboarding.reentry;

    let step_body = match step {
        OnboardingStep::Welcome => render_welcome_step(workbench, cx),
        OnboardingStep::Appearance => render_appearance_step(workbench, viewport_width, cx),
        OnboardingStep::Agents => render_agents_step(workbench, cx),
        OnboardingStep::Workspace => render_workspace_step(workbench, cx),
    };

    div()
        .id("vibex-onboarding-overlay")
        .track_focus(&workbench.onboarding.focus_handle)
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .flex_col()
        .bg(plate)
        .text_color(foreground)
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if window.has_active_dialog(cx) {
                return;
            }
            if event.keystroke.key == "escape" && this.onboarding.reentry {
                this.dismiss_onboarding(window, cx);
                cx.stop_propagation();
            }
        }))
        .child(render_window_chrome_strip(window, cx))
        .child(render_top_step_header(step, reentry, compact_header, cx))
        .child(
            div()
                .id("onboarding-body-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .track_scroll(&workbench.onboarding.scroll_handle)
                .overflow_y_scroll()
                .pinned_scrollbar(&workbench.onboarding.scroll_handle, ScrollbarAxis::Vertical)
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(STAGE_MAX_WIDTH))
                        .mx_auto()
                        .px(px(28.0))
                        .pt(px(16.0))
                        .pb(px(32.0))
                        .gap(px(20.0))
                        .child(step_body),
                ),
        )
        .child(
            div()
                .w_full()
                .flex_none()
                .border_t_1()
                .border_color(border)
                .bg(plate)
                .child(render_footer(step, reentry, cx)),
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

fn render_top_step_header(
    current: OnboardingStep,
    reentry: bool,
    compact: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let border = cx.theme().border;
    let foreground = cx.theme().foreground;
    let muted_foreground = cx.theme().muted_foreground;
    let primary = cx.theme().primary;
    let primary_foreground = cx.theme().primary_foreground;
    let secondary = cx.theme().secondary;
    let accent = cx.theme().accent;

    let step_pills = OnboardingStep::ALL.into_iter().map(|step| {
        let is_current = step == current;
        let is_done = step < current;
        let badge_bg = if is_current {
            primary
        } else if is_done {
            primary.opacity(0.16)
        } else {
            secondary
        };
        let badge_fg = if is_current {
            primary_foreground
        } else if is_done {
            primary
        } else {
            muted_foreground
        };
        let label_color = if is_current {
            foreground
        } else {
            muted_foreground
        };

        h_flex()
            .id(SharedString::from(format!(
                "onboarding-step-nav-{}",
                step.index()
            )))
            .cursor_pointer()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(8.0))
            .when(is_current, |this| this.bg(accent.opacity(0.55)))
            .hover(|style| style.bg(accent.opacity(0.75)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_onboarding_step(step, cx);
            }))
            .child(
                div()
                    .size(px(20.0))
                    .flex_none()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(badge_bg)
                    .text_color(badge_fg)
                    .text_size(px(11.0))
                    .font_semibold()
                    .child(if is_done {
                        Icon::new(IconName::Check)
                            .size(px(11.0))
                            .text_color(badge_fg)
                            .into_any_element()
                    } else {
                        div()
                            .child(format!("{}", step.index() + 1))
                            .into_any_element()
                    }),
            )
            .when(!compact || is_current, |this| {
                this.child(
                    div()
                        .text_size(px(12.5))
                        .when(is_current, |this| this.font_medium())
                        .text_color(label_color)
                        .whitespace_nowrap()
                        .child(step.short_label()),
                )
            })
            .into_any_element()
    });

    let skip_label = if reentry {
        locale::text("Close", "关闭", "關閉")
    } else {
        locale::text("Skip", "跳过", "略過")
    };

    div()
        .w_full()
        .flex_none()
        .border_b_1()
        .border_color(border.opacity(0.7))
        .child(
            h_flex()
                .w_full()
                .max_w(px(STAGE_MAX_WIDTH))
                .mx_auto()
                .px(px(28.0))
                .py(px(10.0))
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_none()
                        .child(
                            Icon::default()
                                .path("icons/vibex/vibex-mark.svg")
                                .size(px(20.0))
                                .text_color(foreground),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_semibold()
                                .text_color(foreground)
                                .child("Vibex"),
                        ),
                )
                .child(h_flex().items_center().gap(px(4.0)).children(step_pills))
                .child(
                    Button::new("onboarding-skip")
                        .small()
                        .ghost()
                        .label(skip_label)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_onboarding(window, cx);
                        })),
                ),
        )
        .into_any_element()
}

fn render_step_heading(
    step: OnboardingStep,
    title: &'static str,
    subtitle: &'static str,
    cx: &App,
) -> AnyElement {
    let step_kicker = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => {
            format!(
                "第 {} 步 / 共 {} 步",
                step.index() + 1,
                ONBOARDING_STEP_COUNT
            )
        }
        locale::ResolvedLocale::ZhTw => {
            format!(
                "第 {} 步 / 共 {} 步",
                step.index() + 1,
                ONBOARDING_STEP_COUNT
            )
        }
        _ => format!("Step {} of {}", step.index() + 1, ONBOARDING_STEP_COUNT),
    };

    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_medium()
                .text_color(cx.theme().primary)
                .child(step_kicker),
        )
        .child(
            div()
                .text_size(px(24.0))
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.5))
                .text_color(cx.theme().muted_foreground)
                .child(subtitle),
        )
        .into_any_element()
}

fn section_card(cx: &App) -> gpui::Div {
    let card = theme::semantic_color("card", cx.theme().is_dark());
    v_flex()
        .w_full()
        .rounded(px(12.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(card)
        .p(px(18.0))
        .gap(px(14.0))
}

fn render_welcome_step(workbench: &VibexWorkbench, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let strings = locale::strings(locale::current_locale());
    let current_locale_mode = workbench.ui_state().appearance.locale;
    let feature_tab = workbench.onboarding.feature_tab;

    let locale_options: [(LocaleMode, &'static str); 11] = [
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

    let language_pills = locale_options.into_iter().map(|(mode, label)| {
        let selected = mode == current_locale_mode;
        let border = if selected {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        let bg = if selected {
            cx.theme().primary.opacity(0.12)
        } else {
            cx.theme().background
        };
        let fg = if selected {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        };

        h_flex()
            .id(SharedString::from(format!("onboarding-locale-{mode:?}")))
            .cursor_pointer()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(border)
            .bg(bg)
            .hover(|style| style.bg(cx.theme().accent.opacity(0.65)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.onboarding_set_locale(mode, window, cx);
            }))
            .when(selected, |this| {
                this.child(
                    Icon::new(IconName::Check)
                        .size(px(12.0))
                        .text_color(cx.theme().primary),
                )
            })
            .child(
                div()
                    .text_size(px(12.5))
                    .when(selected, |this| this.font_medium())
                    .text_color(fg)
                    .child(label),
            )
            .into_any_element()
    });

    let feature_tabs = OnboardingFeatureTab::ALL.into_iter().map(|tab| {
        let active = tab == feature_tab;
        Button::new(SharedString::from(format!("onboarding-feature-{tab:?}")))
            .small()
            .when(active, |btn| btn.primary())
            .when(!active, |btn| btn.ghost())
            .label(tab.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.onboarding.feature_tab = tab;
                cx.notify();
            }))
            .into_any_element()
    });

    let (feature_icon, feature_title, feature_desc, highlights): (
        &'static str,
        &'static str,
        &'static str,
        [&'static str; 3],
    ) = match feature_tab {
        OnboardingFeatureTab::MultiAgent => (
            "icons/vibex/sparkles.svg",
            locale::text(
                "Run your favorite coding Agents side by side",
                "在一个工作台中并行驱动多个 AI 编程 Agent",
                "在單一工作台中並行驅動多個 AI 程式設計 Agent",
            ),
            locale::text(
                "Use Claude Code, Codex, OpenCode, Gemini CLI, and more through a unified timeline with live approvals and tool inspection.",
                "通过统一的时间线、实时审批和工具调用视图，流畅使用 Claude Code、Codex、OpenCode、Gemini CLI 等多种 Agent。",
                "透過統一時間軸、即時核准與工具檢視，流暢使用 Claude Code、Codex、OpenCode、Gemini CLI 等多種 Agent。",
            ),
            [
                locale::text(
                    "Local-first runtime: your workspace and credentials stay on your machine",
                    "本地优先运行时：代码工作区与凭据始终保留在你的本机",
                    "本機優先執行階段：程式碼工作區與憑證始終保留在本機",
                ),
                locale::text(
                    "Compare outputs or orchestrate multi-Agent sessions in one place",
                    "在同一工作区中对比不同 Agent 或编排多 Agent 会话",
                    "在同一工作區中比較不同 Agent 或編排多 Agent 工作階段",
                ),
                locale::text(
                    "Clear permission prompts before commands or edits run",
                    "命令执行与文件修改前的清晰权限审批控制",
                    "命令執行與檔案修改前的清晰權限核准控制",
                ),
            ],
        ),
        OnboardingFeatureTab::Workbench => (
            "icons/vibex/file-terminal.svg",
            locale::text(
                "Review diffs, files, and terminals without switching windows",
                "无需切换窗口，即可审阅 Diff、浏览文件与运行终端",
                "無需切換視窗，即可檢視 Diff、瀏覽檔案與操作終端機",
            ),
            locale::text(
                "Every Agent session pairs cleanly with an integrated file explorer, Git diff inspector, code preview, and native PTY terminal.",
                "每个 Agent 会话都配有集成的文件树、Git Diff 检视、代码预览以及原生 PTY 终端。",
                "每個 Agent 工作階段都整合檔案樹、Git Diff 檢視、程式碼預覽與原生 PTY 終端機。",
            ),
            [
                locale::text(
                    "Isolated Git worktrees so parallel tasks never collide",
                    "原生 Git Worktree 隔离，多任务并行互不干扰",
                    "原生 Git Worktree 隔離，多任務並行互不干擾",
                ),
                locale::text(
                    "Inline diffs and quick edits right next to the Agent conversation",
                    "在会话旁直接查看代码变更与快速编辑",
                    "在工作階段旁直接檢視程式碼變更與快速編輯",
                ),
                locale::text(
                    "Built-in browser and preview panes for fast visual verification",
                    "内置预览与浏览器面板，修改结果所见即所得",
                    "內建預覽與瀏覽器面板，修改結果所見即所得",
                ),
            ],
        ),
        OnboardingFeatureTab::RemoteAccess => (
            "icons/vibex/smartphone.svg",
            locale::text(
                "Continue from your phone or connect to a remote workstation",
                "用手机随时跟进进度，或连接远程开发机",
                "透過手機隨時跟進進度，或連線到遠端開發機",
            ),
            locale::text(
                "Your desktop runtime stays the single source of truth while Vibex Mobile and remote SSH runtimes keep you productive anywhere.",
                "桌面端运行时始终作为唯一状态中心，配合 Vibex 移动端与远程 SSH 运行时，随时随地继续开发。",
                "桌面端執行階段始終作為唯一狀態中心，搭配 Vibex 行動端與遠端 SSH 執行階段，隨時隨地繼續開發。",
            ),
            [
                locale::text(
                    "Pair Vibex Mobile with a QR code to approve tasks on the go",
                    "扫码配对 Vibex 移动端，随时查看进度并响应审批",
                    "掃碼配對 Vibex 行動端，隨時檢視進度並回應核准",
                ),
                locale::text(
                    "Attach to remote Linux or macOS workstations over SSH",
                    "通过 SSH 接入远程 Linux 或 macOS 工作站运行时",
                    "透過 SSH 接入遠端 Linux 或 macOS 工作站執行階段",
                ),
                locale::text(
                    "Optional Vibex TUI for lightweight terminal workflows",
                    "可选本地 Vibex TUI，满足轻量终端交互需求",
                    "可選本機 Vibex TUI，滿足輕量終端機工作流",
                ),
            ],
        ),
    };

    v_flex()
        .w_full()
        .gap(px(18.0))
        .child(render_step_heading(
            OnboardingStep::Welcome,
            locale::text("Welcome to Vibex", "欢迎使用 Vibex", "歡迎使用 Vibex"),
            locale::text(
                "Let's take a quick moment to set up your workbench. Every step is optional and can be changed anytime in Settings.",
                "花一点时间快速完成初始配置。每一步都是可选的，之后随时可以在设置中修改。",
                "花一點時間快速完成初始設定。每一步都是可選的，之後隨時都可以在設定中調整。",
            ),
            cx,
        ))
        .child(
            section_card(cx)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Globe)
                                .size(px(16.0))
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(strings.language),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(strings.language_description),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(8.0))
                        .children(language_pills),
                ),
        )
        .child(
            section_card(cx)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "What you can do with Vibex",
                                    "Vibex 能为你做什么",
                                    "Vibex 能為你做什麼",
                                )),
                        )
                        .child(h_flex().items_center().gap(px(4.0)).children(feature_tabs)),
                )
                .child(
                    v_flex()
                        .w_full()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.8))
                        .bg(cx.theme().background)
                        .p(px(16.0))
                        .gap(px(12.0))
                        .child(
                            h_flex()
                                .items_start()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .size(px(36.0))
                                        .flex_none()
                                        .rounded(px(10.0))
                                        .bg(cx.theme().primary.opacity(0.12))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Icon::default()
                                                .path(feature_icon)
                                                .size(px(18.0))
                                                .text_color(cx.theme().primary),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(px(14.0))
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(feature_title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .text_color(cx.theme().muted_foreground)
                                                .child(feature_desc),
                                        ),
                                ),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(6.0))
                                .pl(px(4.0))
                                .children(highlights.into_iter().map(|item| {
                                    h_flex()
                                        .items_start()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .pt(px(2.0))
                                                .child(
                                                    Icon::new(IconName::Check)
                                                        .size(px(13.0))
                                                        .text_color(cx.theme().primary),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(12.5))
                                                .text_color(cx.theme().foreground)
                                                .child(item),
                                        )
                                        .into_any_element()
                                })),
                        ),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px(px(4.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Already running Vibex on another machine?",
                            "已在其他机器上运行 Vibex？",
                            "已在其他機器上執行 Vibex？",
                        )),
                )
                .child(
                    Button::new("onboarding-connect-remote")
                        .small()
                        .ghost()
                        .icon(Icon::default().path("icons/vibex/plug-zap.svg"))
                        .label(locale::text(
                            "Connect to a remote runtime…",
                            "连接远程运行时…",
                            "連線至遠端執行階段…",
                        ))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.complete_onboarding_with_action(
                                Some(OnboardingPostAction::OpenConnectionsSettings),
                                window,
                                cx,
                            );
                        })),
                ),
        )
        .into_any_element()
}

fn render_appearance_step(
    workbench: &VibexWorkbench,
    viewport_width: f32,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let strings = locale::strings(locale::current_locale());
    let appearance = &workbench.ui_state().appearance;
    let is_dark = cx.theme().is_dark();
    let close_behavior = workbench.ui_state().desktop_behavior.close_behavior;
    let picker_width = (viewport_width.min(STAGE_MAX_WIDTH) - 92.0).max(320.0);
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

    let light_selected = resolve_selection(&appearance.theme_selection, GpuiThemeMode::Light);
    let dark_selected = resolve_selection(&appearance.theme_selection, GpuiThemeMode::Dark);

    let light_palettes = render_palette_chips(GpuiThemeMode::Light, light_selected.id, cx);
    let dark_palettes = render_palette_chips(GpuiThemeMode::Dark, dark_selected.id, cx);

    v_flex()
        .w_full()
        .gap(px(18.0))
        .child(render_step_heading(
            OnboardingStep::Appearance,
            locale::text(
                "Choose your look and feel",
                "选择外观与窗口行为",
                "選擇外觀與視窗行為",
            ),
            locale::text(
                "Changes preview immediately. You can fine-tune fonts, wallpapers, and density later in Settings.",
                "所有更改都会实时生效。字体、背景和布局密度之后可在设置中进一步调整。",
                "所有變更都會即時套用。字體、背景與版面密度之後可在設定中進一步調整。",
            ),
            cx,
        ))
        .child(
            section_card(cx)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Palette)
                                .size(px(16.0))
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(strings.theme),
                        ),
                )
                .child(mode_picker)
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(cx.theme().border.opacity(0.6)),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Light palette",
                                    "浅色主题配色",
                                    "淺色主題配色",
                                )),
                        )
                        .child(light_palettes)
                        .child(
                            div()
                                .pt(px(4.0))
                                .text_size(px(12.5))
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Dark palette",
                                    "深色主题配色",
                                    "深色主題配色",
                                )),
                        )
                        .child(dark_palettes),
                ),
        )
        .child(
            section_card(cx)
                .child(
                    v_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(strings.close_behavior),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(cx.theme().muted_foreground)
                                .child(strings.close_behavior_description),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(render_close_behavior_option(
                            "onboarding-close-background",
                            CloseBehavior::RunInBackground,
                            close_behavior == CloseBehavior::RunInBackground,
                            locale::text("Run in background", "后台运行", "背景執行"),
                            locale::text(
                                "Keep Agents and mobile access running in the system tray.",
                                "保持 Agent 与移动端连接在系统托盘后台运行。",
                                "讓 Agent 與行動端連線於系統匣背景持續執行。",
                            ),
                            cx,
                        ))
                        .child(render_close_behavior_option(
                            "onboarding-close-quit",
                            CloseBehavior::Quit,
                            close_behavior == CloseBehavior::Quit,
                            locale::text("Quit", "直接退出", "直接結束"),
                            locale::text(
                                "Exit Vibex completely when you close the main window.",
                                "关闭主窗口时完全退出 Vibex。",
                                "關閉主視窗時完全退出 Vibex。",
                            ),
                            cx,
                        )),
                ),
        )
        .into_any_element()
}

fn render_palette_chips(
    mode: GpuiThemeMode,
    selected_id: &'static str,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let chips = themes_for(mode).map(|definition: &'static GpuiThemeDefinition| {
        let selected = definition.id == selected_id;
        let bg = theme::semantic_color_for(definition, "background");
        let card = theme::semantic_color_for(definition, "card");
        let accent = theme::semantic_color_for(definition, "sidebar-primary");
        let swatch_border = theme::semantic_color_for(definition, "border");
        let chip_border = if selected {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        let chip_bg = if selected {
            cx.theme().primary.opacity(0.12)
        } else {
            cx.theme().background
        };
        let theme_id = definition.id;

        h_flex()
            .id(SharedString::from(format!(
                "onboarding-palette-{mode:?}-{theme_id}"
            )))
            .cursor_pointer()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(chip_border)
            .bg(chip_bg)
            .hover(|style| style.bg(cx.theme().accent.opacity(0.65)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.onboarding_set_theme_variant(mode, theme_id, window, cx);
            }))
            .child(
                div()
                    .w(px(22.0))
                    .h(px(14.0))
                    .flex_none()
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .bg(bg)
                    .border_1()
                    .border_color(swatch_border)
                    .child(div().flex_1().h_full().bg(card))
                    .child(div().w(px(4.0)).h_full().bg(accent)),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .when(selected, |this| this.font_medium())
                    .text_color(cx.theme().foreground)
                    .child(definition.name),
            )
            .when(selected, |this| {
                this.child(
                    Icon::new(IconName::Check)
                        .size(px(12.0))
                        .text_color(cx.theme().primary),
                )
            })
            .into_any_element()
    });

    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(8.0))
        .children(chips)
        .into_any_element()
}

fn render_close_behavior_option(
    id: &'static str,
    behavior: CloseBehavior,
    selected: bool,
    title: &'static str,
    description: &'static str,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let border = if selected {
        cx.theme().primary
    } else {
        cx.theme().border
    };
    let bg = if selected {
        cx.theme().primary.opacity(0.10)
    } else {
        cx.theme().background
    };

    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .cursor_pointer()
        .rounded(px(10.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .p(px(12.0))
        .gap(px(4.0))
        .hover(|style| style.bg(cx.theme().accent.opacity(0.6)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.onboarding_set_close_behavior(behavior, cx);
        }))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .when(selected, |this| {
                    this.child(
                        Icon::new(IconName::CircleCheck)
                            .size(px(15.0))
                            .text_color(cx.theme().primary),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(description),
        )
        .into_any_element()
}

fn render_agents_step(workbench: &VibexWorkbench, cx: &mut Context<VibexWorkbench>) -> AnyElement {
    let snapshots = workbench.onboarding_agent_snapshots();
    let (primary, secondary) = partition_onboarding_agents(snapshots);
    let ready_count = snapshots
        .iter()
        .filter(|agent| {
            matches!(
                agent_readiness_status(
                    agent,
                    workbench
                        .onboarding
                        .installing_agent_ids
                        .contains(agent.id.as_str()),
                ),
                OnboardingAgentStatus::Ready | OnboardingAgentStatus::Installed
            )
        })
        .count();
    let installing_count = snapshots
        .iter()
        .filter(|agent| {
            agent_readiness_status(
                agent,
                workbench
                    .onboarding
                    .installing_agent_ids
                    .contains(agent.id.as_str()),
            ) == OnboardingAgentStatus::Installing
        })
        .count();

    let summary_text = if installing_count > 0 {
        match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("正在安装 {installing_count} 个 Agent…"),
            locale::ResolvedLocale::ZhTw => format!("正在安裝 {installing_count} 個 Agent…"),
            _ => format!("Installing {installing_count} Agent…"),
        }
    } else if ready_count > 0 {
        match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("已检测到 {ready_count} 个可用 Agent"),
            locale::ResolvedLocale::ZhTw => format!("已偵測到 {ready_count} 個可用 Agent"),
            _ => {
                if ready_count == 1 {
                    "1 Agent detected on this machine".to_string()
                } else {
                    format!("{ready_count} Agents detected on this machine")
                }
            }
        }
    } else {
        locale::text(
            "No Agents detected yet — install one below or continue and set up later",
            "暂未检测到已安装的 Agent，可在下方直接安装或先跳过后续再配置",
            "暫未偵測到已安裝的 Agent，可在下方直接安裝或先略過稍後再設定",
        )
        .to_string()
    };

    let show_all = workbench.onboarding.show_all_agents;
    let refreshing = workbench.onboarding.refreshing_agents;
    let secondary_count = secondary.len();

    let visible_rows = primary
        .into_iter()
        .chain(if show_all {
            secondary.into_iter()
        } else {
            Vec::new().into_iter()
        })
        .enumerate()
        .map(|(idx, agent)| {
            let row = render_agent_row(workbench, agent, cx);
            if idx == 0 {
                row
            } else {
                v_flex()
                    .w_full()
                    .child(div().w_full().h(px(1.0)).bg(cx.theme().border.opacity(0.6)))
                    .child(row)
                    .into_any_element()
            }
        })
        .collect::<Vec<_>>();

    let more_toggle_label = if show_all {
        locale::text("Show fewer Agents", "收起更多 Agent", "收合更多 Agent").to_string()
    } else {
        match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("展开更多 Agent（{secondary_count}）"),
            locale::ResolvedLocale::ZhTw => format!("展開更多 Agent（{secondary_count}）"),
            _ => format!("Show {secondary_count} more Agents"),
        }
    };

    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(render_step_heading(
            OnboardingStep::Agents,
            locale::text("Connect your coding Agents", "连接你的编程 Agent", "連接你的程式設計 Agent"),
            locale::text(
                "Vibex automatically detects installed CLIs and can install managed adapters for you. You can also skip this step and configure Agents anytime.",
                "Vibex 会自动检测本机已安装的 CLI，也支持一键安装托管适配器。你也可以直接继续，稍后在配置中心管理。",
                "Vibex 會自動偵測本機已安裝的 CLI，也支援一鍵安裝託管配接器。你也可以直接繼續，稍後在設定中心管理。",
            ),
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(if ready_count > 0 {
                            Icon::new(IconName::CircleCheck)
                                .size(px(15.0))
                                .text_color(cx.theme().success)
                                .into_any_element()
                        } else if installing_count > 0 {
                            Spinner::new()
                                .small()
                                .color(cx.theme().primary)
                                .into_any_element()
                        } else {
                            Icon::new(IconName::Info)
                                .size(px(15.0))
                                .text_color(cx.theme().muted_foreground)
                                .into_any_element()
                        })
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(summary_text),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("onboarding-network-proxy")
                                .small()
                                .outline()
                                .icon(Icon::new(IconName::Globe))
                                .label(locale::text(
                                    "Network proxy…",
                                    "网络代理…",
                                    "網路代理…",
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    open_onboarding_proxy_dialog(this, window, cx);
                                })),
                        )
                        .child(
                            Button::new("onboarding-refresh-agents")
                                .small()
                                .ghost()
                                .disabled(refreshing)
                                .icon(Icon::default().path("icons/vibex/rotate-ccw.svg"))
                                .label(locale::text("Refresh", "刷新", "重新整理"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding_refresh_agents(cx);
                                })),
                        ),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .rounded(px(12.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(theme::semantic_color("card", cx.theme().is_dark()))
                .overflow_hidden()
                .when(visible_rows.is_empty(), |this| {
                    this.p(px(20.0)).child(
                        h_flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(Spinner::new().small().color(cx.theme().muted_foreground))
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
                })
                .children(visible_rows),
        )
        .when(secondary_count > 0, |this| {
            this.child(
                h_flex().w_full().justify_start().child(
                    Button::new("onboarding-toggle-more-agents")
                        .small()
                        .ghost()
                        .icon(Icon::new(if show_all {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        }))
                        .label(more_toggle_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.onboarding.show_all_agents = !this.onboarding.show_all_agents;
                            cx.notify();
                        })),
                ),
            )
        })
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(8.0))
                .px(px(4.0))
                .child(
                    div().pt(px(2.0)).child(
                        Icon::new(IconName::Info)
                            .size(px(14.0))
                            .text_color(cx.theme().muted_foreground),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Need to sign in or set API keys? Click Configure… on any installed Agent, or continue now and visit Config Center anytime.",
                            "需要登录或配置 API 密钥？可点击任意已安装 Agent 的“配置…”，也可以先继续，稍后在配置中心随时完成。",
                            "需要登入或設定 API 金鑰？可點擊任一已安裝 Agent 的「設定…」，也可以先繼續，稍後隨時在設定中心完成。",
                        )),
                ),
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
        .contains(agent.id.as_str());
    let local_error = workbench
        .onboarding
        .agent_install_errors
        .get(agent.id.as_str())
        .cloned();
    let status = agent_readiness_status(agent, installing_locally);
    let brand_icon =
        assets::agent_brand_icon(agent.id.as_str(), px(18.0), Some(cx.theme().foreground));

    let (badge_label, badge_bg, badge_fg) = match status {
        OnboardingAgentStatus::Ready => (
            locale::text("Ready", "已就绪", "已就緒"),
            cx.theme().success.opacity(0.14),
            cx.theme().success,
        ),
        OnboardingAgentStatus::Installed => (
            locale::text("Installed", "已安装", "已安裝"),
            cx.theme().primary.opacity(0.12),
            cx.theme().primary,
        ),
        OnboardingAgentStatus::Installing => (
            locale::text("Installing…", "安装中…", "安裝中…"),
            cx.theme().primary.opacity(0.12),
            cx.theme().primary,
        ),
        OnboardingAgentStatus::Failed => (
            locale::text("Install failed", "安装失败", "安裝失敗"),
            cx.theme().danger.opacity(0.14),
            cx.theme().danger,
        ),
        OnboardingAgentStatus::Installable | OnboardingAgentStatus::ExternalMissing => (
            locale::text("Not installed", "未安装", "未安裝"),
            cx.theme().secondary,
            cx.theme().muted_foreground,
        ),
    };

    let error_detail = local_error.or_else(|| {
        (status == OnboardingAgentStatus::Failed)
            .then(|| agent.managed_install.last_error_message.clone())
            .flatten()
    });

    let subtitle = if let Some(err) = error_detail.as_deref() {
        err.to_string()
    } else if let Some(desc) = agent
        .description
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        desc.to_string()
    } else {
        match status {
            OnboardingAgentStatus::Ready => locale::text(
                "Ready to start sessions right away",
                "已就绪，可直接创建会话",
                "已就緒，可直接建立工作階段",
            )
            .to_string(),
            OnboardingAgentStatus::Installed => locale::text(
                "CLI detected — sign in or adjust settings if needed",
                "已检测到 CLI，如需登录或配置可进入配置中心",
                "已偵測到 CLI，如需登入或設定可進入設定中心",
            )
            .to_string(),
            OnboardingAgentStatus::Installing => locale::text(
                "Downloading and preparing the managed adapter…",
                "正在下载并准备托管适配器…",
                "正在下載並準備託管配接器…",
            )
            .to_string(),
            OnboardingAgentStatus::Installable => locale::text(
                "Managed one-click installation available",
                "支持 Vibex 一键安装托管适配器",
                "支援 Vibex 一鍵安裝託管配接器",
            )
            .to_string(),
            OnboardingAgentStatus::ExternalMissing | OnboardingAgentStatus::Failed => locale::text(
                "Install the CLI or configure a custom path in Config Center",
                "可安装对应 CLI 或在配置中心指定路径",
                "可安裝對應 CLI 或在設定中心指定路徑",
            )
            .to_string(),
        }
    };

    let install_url = agent_install_url(agent).map(str::to_string);
    let agent_id_for_install = agent_id_str.clone();
    let agent_id_for_config = agent.id.clone();

    let action_control: AnyElement = match status {
        OnboardingAgentStatus::Installing => Button::new(SharedString::from(format!(
            "onboarding-agent-installing-{agent_id_str}"
        )))
        .small()
        .outline()
        .disabled(true)
        .label(locale::text("Installing…", "安装中…", "安裝中…"))
        .into_any_element(),
        OnboardingAgentStatus::Ready | OnboardingAgentStatus::Installed => Button::new(
            SharedString::from(format!("onboarding-agent-configure-{agent_id_str}")),
        )
        .small()
        .ghost()
        .label(locale::text("Configure…", "配置…", "設定…"))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.complete_onboarding_with_action(
                Some(OnboardingPostAction::OpenAgentAuth(
                    agent_id_for_config.clone(),
                )),
                window,
                cx,
            );
        }))
        .into_any_element(),
        OnboardingAgentStatus::Installable | OnboardingAgentStatus::Failed
            if agent.managed_install.managed =>
        {
            let label = if status == OnboardingAgentStatus::Failed {
                locale::text("Retry", "重试", "重試")
            } else {
                locale::text("Install", "安装", "安裝")
            };
            Button::new(SharedString::from(format!(
                "onboarding-agent-install-{agent_id_str}"
            )))
            .small()
            .outline()
            .icon(Icon::default().path("icons/vibex/download.svg"))
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.onboarding_install_managed_agent(agent_id_for_install.clone(), cx);
            }))
            .into_any_element()
        }
        _ => {
            if let Some(url) = install_url {
                Button::new(SharedString::from(format!(
                    "onboarding-agent-guide-{agent_id_str}"
                )))
                .small()
                .ghost()
                .icon(Icon::new(IconName::ExternalLink))
                .label(locale::text("Install guide", "安装指南", "安裝指南"))
                .on_click(cx.listener(move |_, _, window, cx| {
                    match vibex_desktop_runtime::validate_external_open_url(&url) {
                        Ok(valid) => cx.open_url(&valid.url),
                        Err(_) => hint_layer::push(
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
                        ),
                    }
                }))
                .into_any_element()
            } else {
                div().into_any_element()
            }
        }
    };

    h_flex()
        .id(SharedString::from(format!(
            "onboarding-agent-row-{agent_id_str}"
        )))
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .size(px(34.0))
                        .flex_none()
                        .rounded(px(9.0))
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.8))
                        .bg(cx.theme().background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(brand_icon),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .truncate()
                                        .child(agent.label.clone()),
                                )
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(badge_bg)
                                        .text_color(badge_fg)
                                        .text_size(px(11.0))
                                        .font_medium()
                                        .whitespace_nowrap()
                                        .child(badge_label),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(if error_detail.is_some() {
                                    cx.theme().danger
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .truncate()
                                .child(subtitle),
                        ),
                ),
        )
        .child(h_flex().flex_none().items_center().child(action_control))
        .into_any_element()
}

fn render_workspace_step(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let selected_path = workbench.onboarding.selected_workspace_path.clone();
    let is_local = workbench.onboarding_is_local_authority();
    let open_pairing = workbench.onboarding.open_pairing_after_finish;

    let folder_card = section_card(cx)
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(px(16.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "Starting project folder (optional)",
                            "选择初始项目目录（可选）",
                            "選擇初始專案目錄（可選）",
                        )),
                ),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Pick a repository or folder to open right away, or leave this empty and open projects later from the sidebar.",
                    "选择一个代码仓库或目录直接打开，也可以留空，进入工作台后再随时添加项目。",
                    "選擇一個程式碼倉庫或目錄直接開啟，也可以留空，進入工作台後再隨時加入專案。",
                )),
        )
        .child(match selected_path {
            Some(path) => h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(cx.theme().primary.opacity(0.45))
                .bg(cx.theme().primary.opacity(0.08))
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
                                .child(folder_display_name(&path)),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(path),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("onboarding-change-folder")
                                .small()
                                .outline()
                                .label(locale::text("Change…", "更改…", "變更…"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.onboarding_open_directory_picker(window, cx);
                                })),
                        )
                        .child(
                            Button::new("onboarding-clear-folder")
                                .small()
                                .ghost()
                                .label(locale::text("Clear", "清除", "清除"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding.selected_workspace_path = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
            None => h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .p(px(14.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "No folder selected — Vibex will open directly into the home view.",
                            "未选择目录 — 将直接进入 Vibex 主界面。",
                            "未選擇目錄 — 將直接進入 Vibex 主介面。",
                        )),
                )
                .child(
                    Button::new("onboarding-choose-folder")
                        .small()
                        .outline()
                        .icon(Icon::new(IconName::FolderOpen))
                        .label(locale::text("Choose folder…", "选择目录…", "選擇目錄…"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.onboarding_open_directory_picker(window, cx);
                        })),
                )
                .into_any_element(),
        });

    let history_card = is_local.then(|| render_history_import_card(workbench, cx));

    let mobile_card = is_local.then(|| {
        section_card(cx).child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            div()
                                .size(px(34.0))
                                .flex_none()
                                .rounded(px(9.0))
                                .bg(cx.theme().primary.opacity(0.12))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/smartphone.svg")
                                        .size(px(17.0))
                                        .text_color(cx.theme().primary),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(locale::text(
                                            "Pair Vibex Mobile after setup",
                                            "完成后立即配对 Vibex 移动端",
                                            "完成後立即配對 Vibex 行動端",
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text(
                                            "Opens the pairing QR code once you enter the workbench so you can monitor sessions from your phone.",
                                            "进入工作台后自动打开配对二维码，方便通过手机随时查看会话并处理审批。",
                                            "進入工作台後自動開啟配對 QR 碼，方便透過手機隨時檢視工作階段並處理核准。",
                                        )),
                                ),
                        ),
                )
                .child(
                    Switch::new("onboarding-pair-mobile-toggle")
                        .small()
                        .checked(open_pairing)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.onboarding.open_pairing_after_finish = *checked;
                            cx.notify();
                        })),
                ),
        )
    });

    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(render_step_heading(
            OnboardingStep::Workspace,
            locale::text("Ready to start", "准备就绪", "準備就緒"),
            locale::text(
                "Optionally pick a starting folder or bring in existing CLI sessions. Everything here is optional.",
                "可按需选择一个初始项目目录或导入已有的本地 CLI 会话，也可以直接开始使用。",
                "可依需求選擇初始專案目錄或匯入既有的本機 CLI 工作階段，也可以直接開始使用。",
            ),
            cx,
        ))
        .child(folder_card)
        .when_some(history_card, |this, card| this.child(card))
        .when_some(mobile_card, |this, card| this.child(card))
        .into_any_element()
}

fn render_history_import_card(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let body: AnyElement = match &workbench.onboarding.history_scan {
        OnboardingHistoryScanState::Idle | OnboardingHistoryScanState::Scanning => h_flex()
            .items_center()
            .gap(px(10.0))
            .child(Spinner::new().small().color(cx.theme().muted_foreground))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Checking for local Claude Code, Codex, and other CLI sessions…",
                        "正在检查本机已有的 Claude Code、Codex 等 CLI 历史会话…",
                        "正在檢查本機既有的 Claude Code、Codex 等 CLI 歷史工作階段…",
                    )),
            )
            .into_any_element(),
        OnboardingHistoryScanState::Failed(error) => h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(error.clone()),
            )
            .child(
                Button::new("onboarding-rescan-history-failed")
                    .small()
                    .ghost()
                    .label(locale::text("Retry", "重试", "重試"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_onboarding_history_scan(cx);
                    })),
            )
            .into_any_element(),
        OnboardingHistoryScanState::Ready(scan) => {
            let importable_folders = scan
                .folders
                .iter()
                .filter(|folder| {
                    folder
                        .sessions
                        .iter()
                        .any(|session| session.status == LocalHistoryImportStatus::New)
                })
                .collect::<Vec<_>>();

            if importable_folders.is_empty() {
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "No local CLI sessions detected on this machine — you can import history anytime from the sidebar.",
                                "未检测到可导入的本地 CLI 会话，之后可随时从侧边栏导入。",
                                "未偵測到可匯入的本機 CLI 工作階段，之後可隨時從側邊欄匯入。",
                            )),
                    )
                    .child(
                        Button::new("onboarding-rescan-history-empty")
                            .small()
                            .ghost()
                            .icon(Icon::default().path("icons/vibex/rotate-ccw.svg"))
                            .label(locale::text("Rescan", "重新扫描", "重新掃描"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_onboarding_history_scan(cx);
                            })),
                    )
                    .into_any_element()
            } else {
                let total_importable = scan.importable_count;
                let total_projects = importable_folders.len();
                let summary = match locale::current_locale() {
                    locale::ResolvedLocale::ZhCn => {
                        format!(
                            "在 {total_projects} 个项目中发现 {total_importable} 个可导入的本地会话"
                        )
                    }
                    locale::ResolvedLocale::ZhTw => {
                        format!(
                            "在 {total_projects} 個專案中發現 {total_importable} 個可匯入的本機工作階段"
                        )
                    }
                    _ => format!(
                        "Found {total_importable} importable sessions across {total_projects} projects"
                    ),
                };

                let folder_rows = importable_folders
                    .iter()
                    .take(HISTORY_PREVIEW_FOLDER_LIMIT)
                    .enumerate()
                    .map(|(index, folder)| {
                        let root = folder.workspace_root.clone();
                        let checked = workbench
                            .onboarding
                            .selected_history_folders
                            .contains(&root);
                        let new_count = folder
                            .sessions
                            .iter()
                            .filter(|s| s.status == LocalHistoryImportStatus::New)
                            .count();
                        let count_label = match locale::current_locale() {
                            locale::ResolvedLocale::ZhCn => format!("{new_count} 个会话"),
                            locale::ResolvedLocale::ZhTw => format!("{new_count} 個工作階段"),
                            _ => {
                                if new_count == 1 {
                                    "1 session".to_string()
                                } else {
                                    format!("{new_count} sessions")
                                }
                            }
                        };
                        let root_for_toggle = root.clone();

                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.75))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Checkbox::new(SharedString::from(format!(
                                            "onboarding-history-folder-{index}"
                                        )))
                                        .small()
                                        .checked(checked)
                                        .on_click(
                                            cx.listener(move |this, is_checked, _, cx| {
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
                                            }),
                                        ),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_medium()
                                                    .text_color(cx.theme().foreground)
                                                    .truncate()
                                                    .child(folder_display_name(&root)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(cx.theme().muted_foreground)
                                                    .truncate()
                                                    .child(root),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(count_label),
                            )
                            .into_any_element()
                    })
                    .collect::<Vec<_>>();

                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(summary),
                            )
                            .child(
                                Button::new("onboarding-review-all-history")
                                    .small()
                                    .outline()
                                    .label(locale::text("Review all…", "查看全部…", "檢視全部…"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.onboarding_open_history_import_dialog(window, cx);
                                    })),
                            ),
                    )
                    .child(v_flex().w_full().gap(px(6.0)).children(folder_rows))
                    .into_any_element()
            }
        }
    };

    section_card(cx)
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Icon::default()
                        .path("icons/vibex/import.svg")
                        .size(px(16.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "Import existing CLI sessions",
                            "导入已有本地 CLI 会话",
                            "匯入既有本機 CLI 工作階段",
                        )),
                ),
        )
        .child(body)
        .into_any_element()
}

fn render_footer(
    step: OnboardingStep,
    reentry: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let finish_label = if reentry {
        locale::text("Done", "完成", "完成")
    } else {
        locale::text("Start using Vibex", "开始使用 Vibex", "開始使用 Vibex")
    };

    h_flex()
        .w_full()
        .max_w(px(STAGE_MAX_WIDTH))
        .mx_auto()
        .px(px(28.0))
        .py(px(14.0))
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(if let Some(prev) = step.previous() {
            Button::new("onboarding-back")
                .outline()
                .icon(Icon::new(IconName::ArrowLeft))
                .label(locale::text("Back", "上一步", "上一步"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_onboarding_step(prev, cx);
                }))
                .into_any_element()
        } else {
            div().into_any_element()
        })
        .child(if let Some(next) = step.next() {
            Button::new("onboarding-next")
                .primary()
                .label(locale::text("Next", "下一步", "下一步"))
                .icon(Icon::new(IconName::ArrowRight))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_onboarding_step(next, cx);
                }))
                .into_any_element()
        } else {
            Button::new("onboarding-finish")
                .primary()
                .label(finish_label)
                .icon(Icon::new(IconName::ArrowRight))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.complete_onboarding_with_action(None, window, cx);
                }))
                .into_any_element()
        })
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
