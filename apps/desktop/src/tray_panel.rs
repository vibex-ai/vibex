//! Customizable 4-column Bento Live Widget Panel for the Vibex System Tray.
//!
//! Replaces the static 6-line tray menu with a native GPUI control-center card
//! showing running sessions, pending approvals, today's token usage bar chart,
//! subscription quota meters, multi-agent workflow status, and quick actions.
//! Supports Edit mode (reorder, resize `2x1`/`4x1`/`2x2`/`4x2`, remove with
//! optimistic Undo toast, Add Widget drawer, 3 presets, Reset) and persists
//! widget layout in `DesktopBehaviorUiState::tray_widgets`.

use gpui::{
    AnyElement, BorrowAppContext as _, Context, ElementId, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Sizable as _,
    StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    progress::{Progress, ProgressCircle},
    scroll::ScrollbarAxis,
    v_flex,
};
use vibex_core::{AgentSessionState, VibexSessionId};
use vibex_desktop_model::{
    TrayPresetId, TrayWidgetItem, TrayWidgetKind, TrayWidgetSize, default_tray_widgets,
};

use crate::{
    glide_fill, gpui_ext::PinnedScrollbar as _, locale, undo_toast,
    workflow_flowchart::WorkflowLiveSummary,
};

const TRAY_SESSIONS_HOVER_TRACK: &str = "tray-bento-sessions-hover";
const TRAY_DRAWER_HOVER_TRACK: &str = "tray-bento-drawer-hover";

/// Default logical width of the floating Bento tray panel in CSS pixels.
pub const TRAY_PANEL_WIDTH: f32 = 384.0;
/// Default logical height of the floating Bento tray panel in CSS pixels.
pub const TRAY_PANEL_HEIGHT: f32 = 540.0;

struct TrayWidgetUndoNotification;

/// One active or recent session row displayed in the `ActiveSessions` widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySessionSummary {
    pub id: VibexSessionId,
    pub title: String,
    pub agent_label: String,
    pub state: AgentSessionState,
}

/// One pending approval item displayed in the `PendingApprovals` widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayApprovalSummary {
    pub session_id: VibexSessionId,
    pub session_title: String,
}

/// One bucket in the mini token-usage bar chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayUsageBucket {
    pub label: String,
    pub tokens: u64,
}

/// One provider subscription quota row displayed in `SubscriptionQuota`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayQuotaSummary {
    pub agent_label: String,
    pub plan_label: Option<String>,
    pub remaining_percent: f32,
}

/// Live data snapshot fed from [`crate::app::VibexWorkbench`] into [`TrayPanelView`].
#[derive(Debug, Clone, Default)]
pub struct TrayPanelSnapshot {
    pub active_sessions: Vec<TraySessionSummary>,
    pub running_session_count: usize,
    pub pending_approvals: Vec<TrayApprovalSummary>,
    pub today_tokens: u64,
    pub total_requests: u64,
    pub usage_buckets: Vec<TrayUsageBucket>,
    pub quotas: Vec<TrayQuotaSummary>,
    pub workflows: WorkflowLiveSummary,
    pub widgets: Vec<TrayWidgetItem>,
}

/// Action dispatched from [`TrayPanelView`] back to [`crate::system_tray::SystemTray`].
#[derive(Debug, Clone)]
pub enum TrayPanelAction {
    OpenMain,
    NewSession,
    OpenSession(VibexSessionId),
    OpenWorkflows,
    OpenConfigCenter,
    OpenSettings,
    OpenComputerUse,
    SaveWidgets(Vec<TrayWidgetItem>),
    HidePanel,
    Quit,
}

type TrayActionDispatcher = Box<dyn Fn(TrayPanelAction, &mut gpui::App) + 'static>;

/// Packs 4-column Bento widgets (`col_span == 2` or `4`) into visual rows so
/// two half-width (`2x1` / `2x2`) widgets share a row side-by-side.
pub fn pack_bento_rows(widgets: &[TrayWidgetItem]) -> Vec<Vec<(usize, TrayWidgetItem)>> {
    let mut rows: Vec<Vec<(usize, TrayWidgetItem)>> = Vec::new();
    let mut current_row: Vec<(usize, TrayWidgetItem)> = Vec::new();
    let mut used_cols = 0usize;

    for (idx, widget) in widgets.iter().enumerate() {
        let span = widget.size.col_span();
        if used_cols + span > 4 && !current_row.is_empty() {
            rows.push(std::mem::take(&mut current_row));
            used_cols = 0;
        }
        current_row.push((idx, widget.clone()));
        used_cols += span;
        if used_cols >= 4 {
            rows.push(std::mem::take(&mut current_row));
            used_cols = 0;
        }
    }
    if !current_row.is_empty() {
        rows.push(current_row);
    }
    rows
}

pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn widget_title(kind: TrayWidgetKind) -> &'static str {
    match kind {
        TrayWidgetKind::ActiveSessions => {
            locale::text("Active Sessions", "运行中会话", "執行中會話")
        }
        TrayWidgetKind::PendingApprovals => {
            locale::text("Pending Approvals", "待处理审批", "待處理審批")
        }
        TrayWidgetKind::TodayUsage => locale::text("Token Usage", "今日用量", "今日用量"),
        TrayWidgetKind::SubscriptionQuota => {
            locale::text("Subscription Quota", "套餐剩余额度", "方案剩餘額度")
        }
        TrayWidgetKind::WorkflowsStatus => {
            locale::text("Workflows", "多 Agent 流程", "多 Agent 流程")
        }
        TrayWidgetKind::QuickActions => locale::text("Quick Actions", "快捷操作", "快捷操作"),
    }
}

fn widget_icon_path(kind: TrayWidgetKind) -> &'static str {
    match kind {
        TrayWidgetKind::ActiveSessions => "icons/vibex/message-square.svg",
        TrayWidgetKind::PendingApprovals => "icons/vibex/shield-alert.svg",
        TrayWidgetKind::TodayUsage => "icons/vibex/speedometer.svg",
        TrayWidgetKind::SubscriptionQuota => "icons/vibex/gauge.svg",
        TrayWidgetKind::WorkflowsStatus => "icons/vibex/workflow.svg",
        TrayWidgetKind::QuickActions => "icons/vibex/sparkles.svg",
    }
}

fn preset_label(preset: TrayPresetId) -> &'static str {
    match preset {
        TrayPresetId::Balanced => locale::text("Balanced", "均衡", "均衡"),
        TrayPresetId::Compact => locale::text("Compact", "极简", "極簡"),
        TrayPresetId::Monitor => locale::text("Monitor", "监控", "監控"),
    }
}

fn size_badge_label(size: TrayWidgetSize) -> &'static str {
    match size {
        TrayWidgetSize::Small2x1 => "2x1",
        TrayWidgetSize::Medium2x2 => "2x2",
        TrayWidgetSize::Wide4x1 => "4x1",
        TrayWidgetSize::Large4x2 => "4x2",
    }
}

pub struct TrayPanelView {
    focus_handle: FocusHandle,
    snapshot: TrayPanelSnapshot,
    widgets: Vec<TrayWidgetItem>,
    edit_mode: bool,
    add_drawer_open: bool,
    /// When `true`, losing window focus does not auto-close the Bento panel.
    /// Defaults to `true` on Linux (where tiling compositors like Hyprland use
    /// focus-follows-mouse) and `false` on macOS/Windows.
    pinned: bool,
    scroll: ScrollHandle,
    dispatch: TrayActionDispatcher,
}

impl Focusable for TrayPanelView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TrayPanelView {
    pub fn new(
        snapshot: TrayPanelSnapshot,
        dispatch: impl Fn(TrayPanelAction, &mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let widgets = if snapshot.widgets.is_empty() {
            default_tray_widgets()
        } else {
            snapshot.widgets.clone()
        };
        Self {
            focus_handle: cx.focus_handle(),
            snapshot,
            widgets,
            edit_mode: false,
            add_drawer_open: false,
            pinned: cfg!(target_os = "linux"),
            scroll: ScrollHandle::new(),
            dispatch: Box::new(dispatch),
        }
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn handle_window_deactivated(&self, cx: &mut Context<Self>) {
        if !self.pinned {
            self.request_hide(cx);
        }
    }

    pub fn request_hide(&self, cx: &mut Context<Self>) {
        cx.defer(|cx| {
            if cx.has_global::<crate::system_tray::SystemTray>() {
                cx.update_global::<crate::system_tray::SystemTray, _>(|tray, cx| {
                    tray.close_bento_panel_from_view(cx);
                });
            }
        });
    }

    pub fn update_snapshot(&mut self, snapshot: TrayPanelSnapshot, cx: &mut Context<Self>) {
        if !self.edit_mode && !snapshot.widgets.is_empty() {
            self.widgets = snapshot.widgets.clone();
        }
        self.snapshot = snapshot;
        cx.notify();
    }

    fn emit(&self, action: TrayPanelAction, cx: &mut Context<Self>) {
        (self.dispatch)(action, cx);
    }

    fn persist_widgets(&self, cx: &mut Context<Self>) {
        self.emit(TrayPanelAction::SaveWidgets(self.widgets.clone()), cx);
    }

    fn move_widget(&mut self, index: usize, delta: isize, cx: &mut Context<Self>) {
        let next = index as isize + delta;
        if next < 0 || next as usize >= self.widgets.len() {
            return;
        }
        self.widgets.swap(index, next as usize);
        self.persist_widgets(cx);
        cx.notify();
    }

    fn cycle_widget_size(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(widget) = self.widgets.get_mut(index) else {
            return;
        };
        widget.size = widget.size.next_size();
        self.persist_widgets(cx);
        cx.notify();
    }

    fn remove_widget_with_undo(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.widgets.len() {
            return;
        }
        let removed = self.widgets.remove(index);
        self.persist_widgets(cx);
        let label = widget_title(removed.kind);
        let restore_item = removed.clone();
        let entity = cx.weak_entity();
        undo_toast::push_undo_toast::<TrayWidgetUndoNotification>(
            window,
            format!(
                "{} \"{}\"",
                locale::text("Removed widget", "已移除小组件", "已移除小工具"),
                label
            ),
            move |_, cx| {
                let _ = entity.update(cx, |this, cx| {
                    if !this.widgets.iter().any(|w| w.kind == restore_item.kind) {
                        let insert_at = index.min(this.widgets.len());
                        this.widgets.insert(insert_at, restore_item.clone());
                        this.persist_widgets(cx);
                        cx.notify();
                    }
                });
            },
            cx,
        );
        cx.notify();
    }

    fn add_widget(&mut self, kind: TrayWidgetKind, cx: &mut Context<Self>) {
        if self.widgets.iter().any(|w| w.kind == kind) {
            return;
        }
        self.widgets.push(TrayWidgetItem {
            kind,
            size: kind.default_size(),
        });
        self.persist_widgets(cx);
        cx.notify();
    }

    fn apply_preset(&mut self, preset: TrayPresetId, cx: &mut Context<Self>) {
        self.widgets = preset.widgets();
        self.persist_widgets(cx);
        cx.notify();
    }

    fn reset_widgets(&mut self, cx: &mut Context<Self>) {
        self.widgets = default_tray_widgets();
        self.persist_widgets(cx);
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let cmd = mods.platform || mods.control;

        if key == "escape" {
            if self.add_drawer_open {
                self.add_drawer_open = false;
                cx.notify();
            } else if self.edit_mode {
                self.edit_mode = false;
                cx.notify();
            } else {
                self.emit(TrayPanelAction::HidePanel, cx);
            }
            return;
        }

        if cmd {
            match key {
                "n" => self.emit(TrayPanelAction::NewSession, cx),
                "o" => self.emit(TrayPanelAction::OpenMain, cx),
                "," => self.emit(TrayPanelAction::OpenSettings, cx),
                "q" => self.emit(TrayPanelAction::Quit, cx),
                _ => {}
            }
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.snapshot.running_session_count;
        let approvals = self.snapshot.pending_approvals.len();

        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2p5()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.65))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.0)).rounded_full().bg(if approvals > 0 {
                        cx.theme().warning
                    } else if running > 0 {
                        cx.theme().success
                    } else {
                        cx.theme().muted_foreground.opacity(0.5)
                    }))
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child("Vibex"),
                    )
                    .when(running > 0, |this| {
                        this.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded_full()
                                .bg(cx.theme().success.opacity(0.14))
                                .text_color(cx.theme().success)
                                .text_size(px(10.5))
                                .font_medium()
                                .child(format!(
                                    "{running} {}",
                                    locale::text("running", "运行中", "執行中")
                                )),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("tray-bento-new-session")
                            .xsmall()
                            .primary()
                            .icon(IconName::Plus)
                            .label(locale::text("New", "新建", "新建"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit(TrayPanelAction::NewSession, cx);
                            })),
                    )
                    .child(
                        Button::new("tray-bento-open-main")
                            .xsmall()
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .tooltip(locale::text("Open Vibex", "打开主窗口", "開啟主視窗"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit(TrayPanelAction::OpenMain, cx);
                            })),
                    )
                    .child(
                        Button::new("tray-bento-pin-toggle")
                            .xsmall()
                            .when(self.pinned, Button::secondary)
                            .when(!self.pinned, Button::ghost)
                            .icon(
                                Icon::default()
                                    .path(if self.pinned {
                                        "icons/vibex/pin-filled.svg"
                                    } else {
                                        "icons/vibex/pin.svg"
                                    })
                                    .size(px(13.0)),
                            )
                            .tooltip(if self.pinned {
                                locale::text(
                                    "Pinned (stays open when focus moves)",
                                    "已固定（移开鼠标或失焦不自动收起）",
                                    "已釘選（移開滑鼠或失焦不自動收起）",
                                )
                            } else {
                                locale::text(
                                    "Auto-hide on focus loss (click to pin)",
                                    "失焦自动收起（点击固定面板）",
                                    "失焦自動收起（點擊釘選面板）",
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pinned = !this.pinned;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tray-bento-close")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip(locale::text("Close panel", "关闭面板", "關閉面板"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit(TrayPanelAction::HidePanel, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_edit_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut presets = h_flex().items_center().gap_1();
        for preset in TrayPresetId::ALL {
            presets = presets.child(
                Button::new(format!("tray-preset-{preset:?}"))
                    .xsmall()
                    .ghost()
                    .label(preset_label(preset))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_preset(preset, cx);
                    })),
            );
        }

        let missing: Vec<TrayWidgetKind> = TrayWidgetKind::ALL
            .into_iter()
            .filter(|kind| !self.widgets.iter().any(|w| w.kind == *kind))
            .collect();

        v_flex()
            .w_full()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().primary.opacity(0.3))
            .bg(cx.theme().primary.opacity(0.06))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(presets)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("tray-add-widget-toggle")
                                    .xsmall()
                                    .secondary()
                                    .icon(IconName::Plus)
                                    .disabled(missing.is_empty())
                                    .label(locale::text("Add", "添加", "新增"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_drawer_open = !this.add_drawer_open;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("tray-reset-widgets")
                                    .xsmall()
                                    .ghost()
                                    .icon(
                                        Icon::default()
                                            .path("icons/vibex/rotate-ccw.svg")
                                            .size(px(12.0)),
                                    )
                                    .tooltip(locale::text("Reset default", "恢复默认", "還原預設"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_widgets(cx);
                                    })),
                            ),
                    ),
            )
            .when(self.add_drawer_open && !missing.is_empty(), |this| {
                let owner = cx.entity_id();
                let hover_wash = glide_fill::glide_surface_color(cx);
                let mut drawer = v_flex()
                    .id("tray-add-widget-drawer")
                    .relative()
                    .w_full()
                    .gap_1()
                    .p_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .on_hover(glide_fill::glide_container_listener(
                        owner,
                        TRAY_DRAWER_HOVER_TRACK,
                    ))
                    .child(glide_fill::glide_backdrop(
                        TRAY_DRAWER_HOVER_TRACK,
                        hover_wash,
                        false,
                    ));

                for kind in missing {
                    let row_key = format!("add-{kind:?}");
                    drawer = drawer.child(
                        h_flex()
                            .id(ElementId::Name(format!("tray-add-row-{kind:?}").into()))
                            .w_full()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .py_1p5()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .on_hover(glide_fill::glide_row_listener(
                                owner,
                                TRAY_DRAWER_HOVER_TRACK,
                                row_key.clone(),
                                false,
                            ))
                            .on_prepaint(glide_fill::glide_row_prepaint(
                                TRAY_DRAWER_HOVER_TRACK,
                                row_key,
                                6.0,
                                false,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_widget(kind, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Icon::default()
                                            .path(widget_icon_path(kind))
                                            .size(px(14.0))
                                            .text_color(cx.theme().primary),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(cx.theme().foreground)
                                            .child(widget_title(kind)),
                                    ),
                            )
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(px(13.0))
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    );
                }
                this.child(drawer)
            })
            .into_any_element()
    }

    fn render_widget_card(
        &self,
        index: usize,
        widget: &TrayWidgetItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = self.widgets.len();
        let is_tall = widget.size.is_tall();
        let min_height = if is_tall { px(134.0) } else { px(76.0) };

        let body: AnyElement = match widget.kind {
            TrayWidgetKind::ActiveSessions => self.render_active_sessions_body(is_tall, cx),
            TrayWidgetKind::PendingApprovals => self.render_pending_approvals_body(cx),
            TrayWidgetKind::TodayUsage => self.render_today_usage_body(is_tall, cx),
            TrayWidgetKind::SubscriptionQuota => self.render_subscription_quota_body(cx),
            TrayWidgetKind::WorkflowsStatus => self.render_workflows_status_body(cx),
            TrayWidgetKind::QuickActions => self.render_quick_actions_body(cx),
        };

        v_flex()
            .id(ElementId::Name(
                format!("tray-widget-{}-{:?}", index, widget.kind).into(),
            ))
            .flex_1()
            .min_w_0()
            .min_h(min_height)
            .p_2p5()
            .gap_2()
            .rounded(px(12.0))
            .border_1()
            .border_color(if self.edit_mode {
                cx.theme().primary.opacity(0.42)
            } else {
                cx.theme().border.opacity(0.75)
            })
            .bg(cx
                .theme()
                .secondary
                .opacity(if cx.theme().is_dark() { 0.34 } else { 0.45 }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::default()
                                    .path(widget_icon_path(widget.kind))
                                    .size(px(13.0))
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(widget_title(widget.kind)),
                            ),
                    )
                    .when(self.edit_mode, |this| {
                        this.child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    Button::new(format!("tray-w-up-{index}"))
                                        .xsmall()
                                        .ghost()
                                        .disabled(index == 0)
                                        .icon(IconName::ArrowUp)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_widget(index, -1, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("tray-w-down-{index}"))
                                        .xsmall()
                                        .ghost()
                                        .disabled(index + 1 >= total)
                                        .icon(IconName::ArrowDown)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_widget(index, 1, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("tray-w-size-{index}"))
                                        .xsmall()
                                        .ghost()
                                        .label(size_badge_label(widget.size))
                                        .tooltip(locale::text(
                                            "Cycle widget size",
                                            "切换卡片尺寸",
                                            "切換卡片尺寸",
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cycle_widget_size(index, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("tray-w-del-{index}"))
                                        .xsmall()
                                        .ghost()
                                        .icon(
                                            Icon::default()
                                                .path("icons/vibex/trash-2.svg")
                                                .size(px(12.0)),
                                        )
                                        .tooltip(locale::text(
                                            "Remove widget",
                                            "移除小组件",
                                            "移除小工具",
                                        ))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.remove_widget_with_undo(index, window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(body)
            .into_any_element()
    }

    fn render_active_sessions_body(&self, is_tall: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.snapshot.active_sessions.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "No active sessions right now",
                    "当前暂无活跃会话",
                    "目前尚無活躍會話",
                ))
                .into_any_element();
        }
        let max_rows = if is_tall { 4 } else { 2 };
        let owner = cx.entity_id();
        let hover_wash = glide_fill::glide_surface_color(cx);

        let mut list = v_flex()
            .id("tray-active-sessions-list")
            .relative()
            .w_full()
            .gap_1()
            .on_hover(glide_fill::glide_container_listener(
                owner,
                TRAY_SESSIONS_HOVER_TRACK,
            ))
            .child(glide_fill::glide_backdrop(
                TRAY_SESSIONS_HOVER_TRACK,
                hover_wash,
                false,
            ));

        for session in self.snapshot.active_sessions.iter().take(max_rows) {
            let sid = session.id.clone();
            let row_key = sid.as_str().to_string();
            let dot_color = match session.state {
                AgentSessionState::Running | AgentSessionState::Initializing => cx.theme().success,
                AgentSessionState::NeedsInput => cx.theme().warning,
                AgentSessionState::Error => cx.theme().danger,
                _ => cx.theme().muted_foreground.opacity(0.6),
            };
            list = list.child(
                h_flex()
                    .id(ElementId::Name(
                        format!("tray-session-row:{}", sid.as_str()).into(),
                    ))
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .on_hover(glide_fill::glide_row_listener(
                        owner,
                        TRAY_SESSIONS_HOVER_TRACK,
                        row_key.clone(),
                        false,
                    ))
                    .on_prepaint(glide_fill::glide_row_prepaint(
                        TRAY_SESSIONS_HOVER_TRACK,
                        row_key,
                        7.0,
                        false,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.emit(TrayPanelAction::OpenSession(sid.clone()), cx);
                    }))
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .child(div().flex_none().size(px(7.0)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(session.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(session.agent_label.clone()),
                    ),
            );
        }

        list.into_any_element()
    }

    fn render_pending_approvals_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.snapshot.pending_approvals.len();
        let top = self.snapshot.pending_approvals.first().cloned();
        let accent = if count > 0 {
            cx.theme().warning
        } else {
            cx.theme().success
        };

        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .items_baseline()
                    .justify_between()
                    .child(
                        div()
                            .text_xl()
                            .font_bold()
                            .text_color(accent)
                            .child(count.to_string()),
                    )
                    .when_some(top.clone(), |this, item| {
                        let sid = item.session_id;
                        this.child(
                            Button::new("tray-open-pending-approval")
                                .xsmall()
                                .primary()
                                .label(locale::text("Review", "去审批", "去審批"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.emit(TrayPanelAction::OpenSession(sid.clone()), cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if let Some(item) = top {
                        SharedString::from(item.session_title)
                    } else {
                        SharedString::from(locale::text(
                            "All approvals clear",
                            "暂无卡住的审批",
                            "目前無待審批項目",
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_today_usage_body(&self, is_tall: bool, cx: &mut Context<Self>) -> AnyElement {
        let max_val = self
            .snapshot
            .usage_buckets
            .iter()
            .map(|b| b.tokens)
            .max()
            .unwrap_or(1)
            .max(1);
        let chart_h = if is_tall { 56.0 } else { 26.0 };
        let mut bars = h_flex().w_full().h(px(chart_h)).items_end().gap(px(3.0));
        if self.snapshot.usage_buckets.is_empty() {
            for idx in 0..7 {
                bars = bars.child(
                    div()
                        .id(ElementId::Name(format!("tray-usage-empty-{idx}").into()))
                        .flex_1()
                        .h(px(4.0))
                        .rounded_sm()
                        .bg(cx.theme().border.opacity(0.6)),
                );
            }
        } else {
            let bucket_count = self.snapshot.usage_buckets.len();
            for (idx, bucket) in self.snapshot.usage_buckets.iter().enumerate() {
                let ratio = (bucket.tokens as f32 / max_val as f32).clamp(0.12, 1.0);
                let is_latest = idx + 1 == bucket_count;
                bars = bars.child(
                    div()
                        .id(ElementId::Name(format!("tray-usage-bar-{idx}").into()))
                        .flex_1()
                        .h(px((chart_h * ratio).max(4.0)))
                        .rounded_t(px(3.0))
                        .bg(if is_latest {
                            cx.theme().primary
                        } else {
                            cx.theme().primary.opacity(0.4)
                        }),
                );
            }
        }

        v_flex()
            .w_full()
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .items_baseline()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_bold()
                            .text_color(cx.theme().foreground)
                            .child(format_compact_tokens(self.snapshot.today_tokens)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{} {}",
                                self.snapshot.total_requests,
                                locale::text("turns", "次对话", "次對話")
                            )),
                    ),
            )
            .child(bars)
            .into_any_element()
    }

    fn render_subscription_quota_body(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.snapshot.quotas.is_empty() {
            return div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Open Usage Statistics to sync live quotas",
                    "打开用量统计可同步套餐剩余额度",
                    "開啟用量統計可同步方案剩餘額度",
                ))
                .into_any_element();
        }

        let mut list = v_flex().w_full().gap_1p5();
        for (idx, quota) in self.snapshot.quotas.iter().take(2).enumerate() {
            let pct = quota.remaining_percent.clamp(0.0, 100.0);
            list = list.child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(quota.agent_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(if pct <= 15.0 {
                                        cx.theme().danger
                                    } else if pct <= 35.0 {
                                        cx.theme().warning
                                    } else {
                                        cx.theme().success
                                    })
                                    .child(format!("{}%", pct.round() as u32)),
                            ),
                    )
                    .child(
                        Progress::new(format!("tray-quota-progress-{idx}"))
                            .value(pct)
                            .h(px(5.0)),
                    ),
            );
        }
        list.into_any_element()
    }

    fn render_workflows_status_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let summary = &self.snapshot.workflows;
        let pct = if summary.active_total_steps == 0 {
            0.0
        } else {
            (summary.active_completed_steps as f32 / summary.active_total_steps as f32) * 100.0
        };

        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(
                        ProgressCircle::new("tray-workflow-progress-ring")
                            .value(pct)
                            .size(px(28.0)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(summary.active_title.clone().unwrap_or_else(|| {
                                        locale::text(
                                            "Multi-agent pipelines",
                                            "多 Agent 流水线",
                                            "多 Agent 流水線",
                                        )
                                        .to_string()
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} {} · {}/{}",
                                        summary.running_workflows,
                                        locale::text("running", "运行中", "執行中"),
                                        summary.active_completed_steps,
                                        summary.active_total_steps
                                    )),
                            ),
                    ),
            )
            .child(
                Button::new("tray-open-workflows")
                    .xsmall()
                    .secondary()
                    .label(locale::text("Open", "打开", "開啟"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.emit(TrayPanelAction::OpenWorkflows, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_quick_actions_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let actions: [(&str, &str, &str, TrayPanelAction); 4] = [
            (
                "tray-qa-new",
                "icons/vibex/message-square.svg",
                locale::text("New Chat", "新会话", "新會話"),
                TrayPanelAction::NewSession,
            ),
            (
                "tray-qa-workflows",
                "icons/vibex/workflow.svg",
                locale::text("Workflows", "工作流", "工作流"),
                TrayPanelAction::OpenWorkflows,
            ),
            (
                "tray-qa-config",
                "icons/vibex/extensions.svg",
                locale::text("Config", "配置中心", "設定中心"),
                TrayPanelAction::OpenConfigCenter,
            ),
            (
                "tray-qa-computer",
                "icons/vibex/terminal.svg",
                locale::text("Computer", "电脑操作", "電腦操作"),
                TrayPanelAction::OpenComputerUse,
            ),
        ];

        let mut grid = h_flex().w_full().gap_1p5();
        for (id, icon_path, label, action) in actions {
            grid = grid.child(
                div()
                    .id(ElementId::Name(id.into()))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .px_1p5()
                    .py_2()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.65))
                    .bg(cx.theme().background.opacity(0.75))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.emit(action.clone(), cx);
                    }))
                    .child(
                        Icon::default()
                            .path(icon_path)
                            .size(px(15.0))
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(label),
                    ),
            );
        }
        grid.into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.65))
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("tray-footer-settings")
                            .xsmall()
                            .ghost()
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/settings.svg")
                                    .size(px(13.0)),
                            )
                            .label(locale::text("Settings", "设置", "設定"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit(TrayPanelAction::OpenSettings, cx);
                            })),
                    )
                    .child(
                        Button::new("tray-footer-customize")
                            .xsmall()
                            .ghost()
                            .label(if self.edit_mode {
                                locale::text("Done", "完成", "完成")
                            } else {
                                locale::text("Customize", "自定义", "自訂")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit_mode = !this.edit_mode;
                                if !this.edit_mode {
                                    this.add_drawer_open = false;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Button::new("tray-footer-quit")
                    .xsmall()
                    .ghost()
                    .label(locale::text("Quit", "退出", "結束"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.emit(TrayPanelAction::Quit, cx);
                    })),
            )
            .into_any_element()
    }
}

impl Render for TrayPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = pack_bento_rows(&self.widgets);
        let mut grid = v_flex().w_full().gap_2().p_3();

        for (row_idx, row) in rows.into_iter().enumerate() {
            let mut row_el = h_flex()
                .id(ElementId::Name(format!("tray-bento-row-{row_idx}").into()))
                .w_full()
                .items_stretch()
                .gap_2();
            for (idx, widget) in row {
                row_el = row_el.child(self.render_widget_card(idx, &widget, cx));
            }
            grid = grid.child(row_el);
        }

        v_flex()
            .id("tray-bento-panel-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .rounded(px(14.0))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .overflow_hidden()
            .child(self.render_header(cx))
            .when(self.edit_mode, |this| {
                this.child(self.render_edit_toolbar(cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("tray-bento-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(grid),
                    )
                    .pinned_scrollbar(&self.scroll, ScrollbarAxis::Vertical),
            )
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bento_row_packing_pairs_half_width_widgets_and_isolates_full_width() {
        let widgets = TrayPresetId::Balanced.widgets();
        let rows = pack_bento_rows(&widgets);
        // Balanced: [PendingApprovals(2), TodayUsage(2)] | [ActiveSessions(4)] | [SubscriptionQuota(4)] | [QuickActions(4)]
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[1].len(), 1);
        assert_eq!(rows[2].len(), 1);
        assert_eq!(rows[3].len(), 1);
    }

    #[test]
    fn format_compact_tokens_formats_scales_cleanly() {
        assert_eq!(format_compact_tokens(420), "420");
        assert_eq!(format_compact_tokens(12_500), "12.5k");
        assert_eq!(format_compact_tokens(2_340_000), "2.3M");
    }
}
