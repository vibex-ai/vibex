//! Customizable 4-column Bento Live Widget Panel for the Vibex System Tray.
//!
//! Replaces the static 6-line tray menu with a native GPUI control-center card
//! showing running sessions (with Agent brand logos and live 3D animated Bot
//! avatars), pending approvals, independent Today token usage, Bot fleet
//! monitor, runtime health, Repo Hub & CI status, subscription quota meters,
//! multi-agent workflow status, and quick actions.
//! Supports Edit mode (reorder, resize `2x1`/`4x1`/`2x2`/`4x2`, remove with
//! optimistic Undo toast, Add Widget drawer, 3 presets, Reset) and persists
//! widget layout in `DesktopBehaviorUiState::tray_widgets`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, BorrowAppContext as _, Bounds, Context, ElementId, FillOptions, FillRule,
    FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, LineCap,
    LineJoin, ObjectFit, ParentElement as _, PathBuilder, PathStyle, Pixels, Render, Rgba,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, StrokeOptions, Styled as _,
    StyledImage as _, Task, Window, canvas, div, img, point, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Sizable as _,
    StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    progress::{Progress, ProgressCircle},
    scroll::ScrollbarAxis,
    tooltip::Tooltip,
    v_flex,
};
use vibex_core::{
    AgentSessionState, AgentUsageTrendBucket, BotAvatar, BotAvatarKind, BotExpressionState, BotId,
    VibexSessionId,
};
use vibex_desktop_model::{
    TrayPresetId, TrayWidgetItem, TrayWidgetKind, TrayWidgetSize, default_tray_widgets,
};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarRenderPalette, AvatarRgba,
    BotIdlePersonality, DEFAULT_AVATAR_DEPTH, ProjectedEye, ProjectedRibbon, SliceFillRule,
    compute_pose_with_personality, gallery_presets, get_or_build_volume, hash_seed, project_frame,
    resolve_bot_silhouette,
};

use crate::{
    assets::agent_brand_icon, glide_fill, gpui_ext::PinnedScrollbar as _, locale, undo_toast,
    workflow_flowchart::WorkflowLiveSummary,
};

const TRAY_SESSIONS_HOVER_TRACK: &str = "tray-bento-sessions-hover";
const TRAY_BOTS_HOVER_TRACK: &str = "tray-bento-bots-hover";
const TRAY_DRAWER_HOVER_TRACK: &str = "tray-bento-drawer-hover";
const TRAY_AVATAR_ANIM_INTERVAL: Duration = Duration::from_millis(42);

/// Default logical width of the floating Bento tray panel in CSS pixels.
pub const TRAY_PANEL_WIDTH: f32 = 384.0;
/// Default logical height of the floating Bento tray panel in CSS pixels.
pub const TRAY_PANEL_HEIGHT: f32 = 540.0;

struct TrayWidgetUndoNotification;

/// Bot identity & live 3D avatar descriptor attached to Bot rows in the panel.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayBotAvatarInfo {
    pub bot_id: BotId,
    pub bot_name: String,
    pub avatar: BotAvatar,
    pub expression: BotExpressionState,
}

/// One active or recent session row displayed in the `ActiveSessions` widget.
#[derive(Debug, Clone, PartialEq)]
pub struct TraySessionSummary {
    pub id: VibexSessionId,
    pub title: String,
    pub agent_id: String,
    pub agent_label: String,
    pub state: AgentSessionState,
    pub bot_avatar: Option<TrayBotAvatarInfo>,
}

/// One pending approval item displayed in the `PendingApprovals` widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayApprovalSummary {
    pub session_id: VibexSessionId,
    pub session_title: String,
}

/// One bucket in the mini Today token-usage bar chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayUsageBucket {
    pub label: String,
    pub tokens: u64,
    pub is_current: bool,
    pub is_future: bool,
}

/// One provider subscription quota row displayed in `SubscriptionQuota`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayQuotaSummary {
    pub agent_label: String,
    pub plan_label: Option<String>,
    pub remaining_percent: f32,
}

/// One Bot status row displayed in the `BotsOverview` monitor widget.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayBotSummary {
    pub bot_id: BotId,
    pub name: String,
    pub avatar: BotAvatar,
    pub expression: BotExpressionState,
    pub paused: bool,
    pub active_workers: usize,
    pub needs_you_count: usize,
    pub unread_count: usize,
}

/// Connection health state of one local or remote runtime instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayRuntimeHealthState {
    Online,
    Connecting,
    Attention,
    Offline,
    Paused,
}

/// One runtime instance row displayed in the `RuntimeHealth` monitor widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayRuntimeEntry {
    pub id: String,
    pub name: String,
    pub route_label: String,
    pub state: TrayRuntimeHealthState,
    pub is_active: bool,
}

/// Cached Repo Hub & local Git monitor metrics displayed in `RepoHubStatus`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayRepoHubSummary {
    pub repo_name: Option<String>,
    pub open_prs: usize,
    pub ci_running: usize,
    pub ci_failing: usize,
    pub ci_passing: usize,
    pub git_pending_commits: u32,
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
    pub workflows_enabled: bool,
    pub workflows: WorkflowLiveSummary,
    pub bots: Vec<TrayBotSummary>,
    pub runtimes: Vec<TrayRuntimeEntry>,
    pub repo_hub: TrayRepoHubSummary,
    pub widgets: Vec<TrayWidgetItem>,
}

/// Action dispatched from [`TrayPanelView`] back to [`crate::system_tray::SystemTray`].
#[derive(Debug, Clone)]
pub enum TrayPanelAction {
    OpenMain,
    NewSession,
    OpenSession(VibexSessionId),
    OpenBot(BotId),
    OpenBots,
    OpenWorkflows,
    OpenConfigCenter,
    OpenRepoHub,
    OpenSettings,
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

/// Aggregates Today's 24 hourly trend buckets into 8 three-hour blocks
/// (`00:00–03:00` .. `21:00–24:00`) so the mini bar chart reflects the whole
/// day cleanly, highlights the current 3-hour window, and distinguishes future
/// hours from elapsed zero-usage hours.
pub fn aggregate_today_usage_buckets(
    buckets: &[AgentUsageTrendBucket],
    current_hour: usize,
) -> Vec<TrayUsageBucket> {
    if buckets.is_empty() {
        return Vec::new();
    }
    if buckets.len() == 24 {
        let active_slot = (current_hour.min(23)) / 3;
        return (0..8)
            .map(|slot| {
                let start_h = slot * 3;
                let end_h = start_h + 3;
                let tokens = buckets[start_h..end_h]
                    .iter()
                    .map(|b| b.aggregate.total_tokens.value.unwrap_or(0))
                    .fold(0u64, u64::saturating_add);
                TrayUsageBucket {
                    label: format!("{start_h:02}:00-{end_h:02}:00"),
                    tokens,
                    is_current: slot == active_slot,
                    is_future: slot > active_slot,
                }
            })
            .collect();
    }

    let tail: Vec<&AgentUsageTrendBucket> = buckets.iter().rev().take(7).rev().collect();
    let count = tail.len();
    tail.into_iter()
        .enumerate()
        .map(|(idx, bucket)| TrayUsageBucket {
            label: bucket.label.clone(),
            tokens: bucket.aggregate.total_tokens.value.unwrap_or(0),
            is_current: idx + 1 == count,
            is_future: false,
        })
        .collect()
}

fn widget_title(kind: TrayWidgetKind) -> &'static str {
    match kind {
        TrayWidgetKind::ActiveSessions => {
            locale::text("Active Sessions", "运行中会话", "執行中會話")
        }
        TrayWidgetKind::PendingApprovals => {
            locale::text("Pending Approvals", "待处理审批", "待處理審批")
        }
        TrayWidgetKind::TodayUsage => locale::text("Today Usage", "今日用量", "今日用量"),
        TrayWidgetKind::SubscriptionQuota => {
            locale::text("Subscription Quota", "套餐剩余额度", "方案剩餘額度")
        }
        TrayWidgetKind::WorkflowsStatus => {
            locale::text("Workflows", "多 Agent 流程", "多 Agent 流程")
        }
        TrayWidgetKind::QuickActions => locale::text("Quick Actions", "快捷操作", "快捷操作"),
        TrayWidgetKind::BotsOverview => locale::text("Bots", "Bot 监控", "Bot 監控"),
        TrayWidgetKind::RuntimeHealth => locale::text("Runtimes", "运行环境", "執行環境"),
        TrayWidgetKind::RepoHubStatus => locale::text("Repo & CI", "仓库与 CI", "倉庫與 CI"),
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
        TrayWidgetKind::BotsOverview => "icons/vibex/bot-circle-fill.svg",
        TrayWidgetKind::RuntimeHealth => "icons/vibex/server.svg",
        TrayWidgetKind::RepoHubStatus => "icons/vibex/git-branch.svg",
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

fn bot_expression_label(expression: BotExpressionState, paused: bool) -> &'static str {
    if paused || expression == BotExpressionState::Paused {
        return locale::text("Paused", "已暂停", "已暫停");
    }
    match expression {
        BotExpressionState::Working => locale::text("Working", "运行中", "執行中"),
        BotExpressionState::NeedsYou => locale::text("Needs you", "待关注", "待關注"),
        BotExpressionState::Waiting => locale::text("Waiting", "等待中", "等待中"),
        BotExpressionState::Celebration => locale::text("Done", "已完成", "已完成"),
        BotExpressionState::Paused => locale::text("Paused", "已暂停", "已暫停"),
        BotExpressionState::Idle => locale::text("Idle", "空闲", "閒置"),
    }
}

fn avatar_rgba_to_hsla(c: AvatarRgba) -> Hsla {
    Hsla::from(Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: c.a,
    })
}

fn blend_avatar_rgba(a: AvatarRgba, b: AvatarRgba, t: f32, opacity: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let r = (f32::from(a.r) * inv + f32::from(b.r) * t) / 255.0;
    let g = (f32::from(a.g) * inv + f32::from(b.g) * t) / 255.0;
    let bl = (f32::from(a.b) * inv + f32::from(b.b) * t) / 255.0;
    let alpha = ((a.a * inv + b.a * t) * opacity).clamp(0.0, 1.0);
    Hsla::from(Rgba {
        r,
        g,
        b: bl,
        a: alpha,
    })
}

fn resolve_idle_personality(silhouette_id: &str) -> BotIdlePersonality {
    gallery_presets()
        .into_iter()
        .find(|preset| preset.spec.id == silhouette_id)
        .map(|preset| preset.personality)
        .unwrap_or_default()
}

fn paint_ribbon_gpui(ribbon: &ProjectedRibbon, ox: f32, oy: f32, scale: f32, window: &mut Window) {
    if ribbon.points.len() < 2 {
        return;
    }
    let width = (ribbon.stroke_width * scale).max(0.75);
    let seg_count = (ribbon.points.len() - 1) as f32;
    for (idx, seg) in ribbon.points.windows(2).enumerate() {
        let mut pb = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
            line_width: width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        }));
        pb.move_to(point(
            px(ox + seg[0][0] * scale),
            px(oy + seg[0][1] * scale),
        ));
        pb.line_to(point(
            px(ox + seg[1][0] * scale),
            px(oy + seg[1][1] * scale),
        ));
        if let Ok(path) = pb.build() {
            let t = (idx as f32 + 0.5) / seg_count;
            let color = blend_avatar_rgba(ribbon.start_color, ribbon.end_color, t, ribbon.opacity);
            window.paint_path(path, color);
        }
    }
}

fn paint_circle_gpui(
    center_vb: [f32; 2],
    radius_vb: f32,
    origin: (f32, f32),
    scale: f32,
    color: Hsla,
    window: &mut Window,
) {
    const SEGMENTS: usize = 12;
    let r = (radius_vb * scale).max(0.5);
    let cx = origin.0 + center_vb[0] * scale;
    let cy = origin.1 + center_vb[1] * scale;
    let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
        fill_rule: FillRule::NonZero,
    }));
    for idx in 0..SEGMENTS {
        let angle = (idx as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + r * angle.cos()), px(cy + r * angle.sin()));
        if idx == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Paints a projected 3D volumetric [`AvatarFrame`] onto a native GPUI canvas.
fn paint_avatar_frame_gpui(frame: &AvatarFrame, bounds: Bounds<Pixels>, window: &mut Window) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let span = w.min(h);
    if span <= 1.0 {
        return;
    }
    let scale = (span / 100.0).max(0.05);
    let ox = f32::from(bounds.origin.x) + (w - span) * 0.5;
    let oy = f32::from(bounds.origin.y) + (h - span) * 0.5;

    for ribbon in &frame.back_ribbons {
        paint_ribbon_gpui(ribbon, ox, oy, scale, window);
    }

    for slice in &frame.slices {
        if slice.loops.is_empty() {
            continue;
        }
        let fill_rule = match slice.fill_rule {
            SliceFillRule::NonZero => FillRule::NonZero,
            SliceFillRule::EvenOdd => FillRule::EvenOdd,
        };
        let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule }));
        for poly in &slice.loops {
            if poly.len() < 3 {
                continue;
            }
            pb.move_to(point(
                px(ox + poly[0][0] * scale),
                px(oy + poly[0][1] * scale),
            ));
            for pt in &poly[1..] {
                pb.line_to(point(px(ox + pt[0] * scale), px(oy + pt[1] * scale)));
            }
            pb.close();
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, avatar_rgba_to_hsla(slice.fill));
        }
    }

    for eye in &frame.eyes {
        match eye {
            ProjectedEye::Filled {
                polygon,
                fill,
                catchlight,
            } => {
                if polygon.len() >= 3 {
                    let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
                        fill_rule: FillRule::NonZero,
                    }));
                    pb.move_to(point(
                        px(ox + polygon[0][0] * scale),
                        px(oy + polygon[0][1] * scale),
                    ));
                    for pt in &polygon[1..] {
                        pb.line_to(point(px(ox + pt[0] * scale), px(oy + pt[1] * scale)));
                    }
                    pb.close();
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, avatar_rgba_to_hsla(*fill));
                    }
                }
                if let Some((cp, cr, col)) = catchlight {
                    paint_circle_gpui(*cp, *cr, (ox, oy), scale, avatar_rgba_to_hsla(*col), window);
                }
            }
            ProjectedEye::Stroked {
                points,
                stroke_width,
                stroke,
            } => {
                if points.len() >= 2 {
                    let width = (*stroke_width * scale).max(0.8);
                    let mut pb = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(
                        StrokeOptions {
                            line_width: width,
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            ..Default::default()
                        },
                    ));
                    pb.move_to(point(
                        px(ox + points[0][0] * scale),
                        px(oy + points[0][1] * scale),
                    ));
                    for pt in &points[1..] {
                        pb.line_to(point(px(ox + pt[0] * scale), px(oy + pt[1] * scale)));
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, avatar_rgba_to_hsla(*stroke));
                    }
                }
            }
        }
    }

    for ribbon in &frame.front_ribbons {
        paint_ribbon_gpui(ribbon, ox, oy, scale, window);
    }
}

/// Renders a live 3D dynamic volumetric Bot avatar (or emoji / custom image
/// avatar) directly inside GPUI at `size_px × size_px`.
#[allow(clippy::too_many_arguments)]
fn render_live_3d_bot_avatar(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
    reduced_motion: bool,
    time_secs: f32,
) -> AnyElement {
    match &avatar.kind {
        BotAvatarKind::Emoji { emoji } if !emoji.trim().is_empty() => {
            let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
            let font_px = (size_px * 0.62).max(10.0);
            div()
                .size(px(size_px))
                .flex_none()
                .rounded_full()
                .bg(avatar_rgba_to_hsla(palette.badge_bg))
                .border_1()
                .border_color(avatar_rgba_to_hsla(palette.badge_border))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .text_size(px(font_px))
                .line_height(px(size_px))
                .child(emoji.trim().to_string())
                .into_any_element()
        }
        BotAvatarKind::CustomImage { asset_path, .. }
            if !asset_path.trim().is_empty() && Path::new(asset_path.trim()).is_file() =>
        {
            img(PathBuf::from(asset_path.trim()))
                .size(px(size_px))
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .flex_none()
                .into_any_element()
        }
        _ => {
            let spec = resolve_bot_silhouette(avatar);
            let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
            let personality = resolve_idle_personality(&spec.id);
            let motion_state = AvatarMotionState::from(expression);
            let pose = compute_pose_with_personality(
                motion_state,
                time_secs,
                hash_seed(seed_key),
                AvatarMood::Neutral,
                None,
                personality,
                reduced_motion,
            );
            let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
            let frame = project_frame(&volume, &pose, palette);
            canvas(
                move |_, _, _| (),
                move |bounds, _, window, _| {
                    paint_avatar_frame_gpui(&frame, bounds, window);
                },
            )
            .size(px(size_px))
            .flex_none()
            .into_any_element()
        }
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
    avatar_anim_started: Instant,
    avatar_anim_secs: f32,
    avatar_anim_task: Option<Task<()>>,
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
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            snapshot,
            widgets,
            edit_mode: false,
            add_drawer_open: false,
            pinned: cfg!(target_os = "linux"),
            scroll: ScrollHandle::new(),
            avatar_anim_started: Instant::now(),
            avatar_anim_secs: 0.0,
            avatar_anim_task: None,
            dispatch: Box::new(dispatch),
        };
        this.sync_avatar_animation_loop(cx);
        this
    }

    fn has_animated_bot_avatars(&self) -> bool {
        let shows_sessions = self
            .widgets
            .iter()
            .any(|w| w.kind == TrayWidgetKind::ActiveSessions);
        let shows_bots = self
            .widgets
            .iter()
            .any(|w| w.kind == TrayWidgetKind::BotsOverview);

        let session_has_3d = shows_sessions
            && self.snapshot.active_sessions.iter().take(4).any(|s| {
                s.bot_avatar
                    .as_ref()
                    .is_some_and(|b| matches!(b.avatar.kind, BotAvatarKind::Silhouette { .. }))
            });
        let bots_has_3d = shows_bots
            && self
                .snapshot
                .bots
                .iter()
                .take(4)
                .any(|b| matches!(b.avatar.kind, BotAvatarKind::Silhouette { .. }));
        session_has_3d || bots_has_3d
    }

    fn sync_avatar_animation_loop(&mut self, cx: &mut Context<Self>) {
        let should_animate = self.has_animated_bot_avatars() && !crate::motion::reduced_motion(cx);
        if !should_animate {
            self.avatar_anim_task = None;
            return;
        }
        if self.avatar_anim_task.is_some() {
            return;
        }
        let weak = cx.weak_entity();
        self.avatar_anim_task = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(TRAY_AVATAR_ANIM_INTERVAL)
                    .await;
                let keep_going = weak.update(cx, |this, cx| {
                    if !this.has_animated_bot_avatars() || crate::motion::reduced_motion(cx) {
                        this.avatar_anim_task = None;
                        return false;
                    }
                    this.avatar_anim_secs = this.avatar_anim_started.elapsed().as_secs_f32();
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        }));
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
        self.sync_avatar_animation_loop(cx);
        cx.notify();
    }

    fn emit(&self, action: TrayPanelAction, cx: &mut Context<Self>) {
        (self.dispatch)(action, cx);
    }

    fn persist_widgets(&self, cx: &mut Context<Self>) {
        self.emit(TrayPanelAction::SaveWidgets(self.widgets.clone()), cx);
    }

    fn is_widget_enabled(&self, kind: TrayWidgetKind) -> bool {
        kind != TrayWidgetKind::WorkflowsStatus || self.snapshot.workflows_enabled
    }

    fn move_widget(&mut self, index: usize, delta: isize, cx: &mut Context<Self>) {
        if index >= self.widgets.len() || delta == 0 {
            return;
        }
        let target = if delta < 0 {
            self.widgets[..index]
                .iter()
                .rposition(|w| self.is_widget_enabled(w.kind))
        } else {
            self.widgets[index + 1..]
                .iter()
                .position(|w| self.is_widget_enabled(w.kind))
                .map(|offset| index + 1 + offset)
        };
        let Some(next) = target else {
            return;
        };
        self.widgets.swap(index, next);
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
        self.sync_avatar_animation_loop(cx);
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
                        this.sync_avatar_animation_loop(cx);
                        cx.notify();
                    }
                });
            },
            cx,
        );
        cx.notify();
    }

    fn add_widget(&mut self, kind: TrayWidgetKind, cx: &mut Context<Self>) {
        if !self.is_widget_enabled(kind) || self.widgets.iter().any(|w| w.kind == kind) {
            return;
        }
        self.widgets.push(TrayWidgetItem {
            kind,
            size: kind.default_size(),
        });
        self.persist_widgets(cx);
        self.sync_avatar_animation_loop(cx);
        cx.notify();
    }

    fn apply_preset(&mut self, preset: TrayPresetId, cx: &mut Context<Self>) {
        self.widgets = preset.widgets();
        self.persist_widgets(cx);
        self.sync_avatar_animation_loop(cx);
        cx.notify();
    }

    fn reset_widgets(&mut self, cx: &mut Context<Self>) {
        self.widgets = default_tray_widgets();
        self.persist_widgets(cx);
        self.sync_avatar_animation_loop(cx);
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
            .filter(|kind| {
                self.is_widget_enabled(*kind) && !self.widgets.iter().any(|w| w.kind == *kind)
            })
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
        visible_pos: usize,
        visible_total: usize,
        widget: &TrayWidgetItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_wide = widget.size.col_span() >= 4;
        let is_tall = widget.size.is_tall();
        let min_height = if is_tall { px(134.0) } else { px(76.0) };

        let body: AnyElement = match widget.kind {
            TrayWidgetKind::ActiveSessions => self.render_active_sessions_body(is_tall, cx),
            TrayWidgetKind::PendingApprovals => self.render_pending_approvals_body(cx),
            TrayWidgetKind::TodayUsage => self.render_today_usage_body(is_tall, cx),
            TrayWidgetKind::SubscriptionQuota => self.render_subscription_quota_body(cx),
            TrayWidgetKind::WorkflowsStatus => self.render_workflows_status_body(cx),
            TrayWidgetKind::QuickActions => self.render_quick_actions_body(cx),
            TrayWidgetKind::BotsOverview => self.render_bots_overview_body(is_wide, is_tall, cx),
            TrayWidgetKind::RuntimeHealth => self.render_runtime_health_body(is_wide, is_tall, cx),
            TrayWidgetKind::RepoHubStatus => self.render_repo_hub_status_body(is_wide, cx),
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
                                        .disabled(visible_pos == 0)
                                        .icon(IconName::ArrowUp)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_widget(index, -1, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("tray-w-down-{index}"))
                                        .xsmall()
                                        .ghost()
                                        .disabled(visible_pos + 1 >= visible_total)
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
        let dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);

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
            let right_badge: AnyElement = if let Some(bot) = session.bot_avatar.as_ref() {
                let tip = SharedString::from(bot.bot_name.clone());
                div()
                    .id(ElementId::Name(
                        format!("tray-session-bot-avatar:{}", sid.as_str()).into(),
                    ))
                    .flex_none()
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(render_live_3d_bot_avatar(
                        bot.bot_id.as_str(),
                        &bot.avatar,
                        bot.expression,
                        22.0,
                        dark,
                        reduced_motion,
                        self.avatar_anim_secs,
                    ))
                    .into_any_element()
            } else {
                let tip = SharedString::from(session.agent_label.clone());
                div()
                    .id(ElementId::Name(
                        format!("tray-session-agent-logo:{}", sid.as_str()).into(),
                    ))
                    .flex_none()
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(agent_brand_icon(&session.agent_id, px(16.0), None))
                    .into_any_element()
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
                    .child(right_badge),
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
            .unwrap_or(0);
        let chart_h = if is_tall { 56.0 } else { 26.0 };
        let mut bars = h_flex().w_full().h(px(chart_h)).items_end().gap(px(3.0));
        if self.snapshot.usage_buckets.is_empty() {
            for idx in 0..8 {
                bars = bars.child(
                    div()
                        .id(ElementId::Name(format!("tray-usage-empty-{idx}").into()))
                        .flex_1()
                        .h(px(3.0))
                        .rounded_sm()
                        .bg(cx.theme().border.opacity(0.55)),
                );
            }
        } else {
            for (idx, bucket) in self.snapshot.usage_buckets.iter().enumerate() {
                let (bar_h, bar_bg) = if bucket.is_future {
                    (px(3.0), cx.theme().border.opacity(0.42))
                } else if max_val == 0 || bucket.tokens == 0 {
                    (
                        px(3.5),
                        if bucket.is_current {
                            cx.theme().primary.opacity(0.65)
                        } else {
                            cx.theme().border.opacity(0.65)
                        },
                    )
                } else {
                    let ratio = (bucket.tokens as f32 / max_val as f32).clamp(0.14, 1.0);
                    let color = if bucket.is_current {
                        cx.theme().primary
                    } else {
                        cx.theme().primary.opacity(0.42)
                    };
                    (px((chart_h * ratio).max(4.0)), color)
                };
                let tip = SharedString::from(format!(
                    "{} · {}",
                    bucket.label,
                    format_compact_tokens(bucket.tokens)
                ));
                bars = bars.child(
                    div()
                        .id(ElementId::Name(format!("tray-usage-bar-{idx}").into()))
                        .flex_1()
                        .h(bar_h)
                        .rounded_t(px(3.0))
                        .bg(bar_bg)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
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

    fn render_bots_overview_body(
        &self,
        is_wide: bool,
        is_tall: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.snapshot.bots.is_empty() {
            return h_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "No Bots configured yet",
                            "暂未创建 Bot",
                            "尚未建立 Bot",
                        )),
                )
                .child(
                    Button::new("tray-bots-empty-open")
                        .xsmall()
                        .secondary()
                        .label(locale::text("Open", "打开", "開啟"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.emit(TrayPanelAction::OpenBots, cx);
                        })),
                )
                .into_any_element();
        }

        let dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let working_count = self
            .snapshot
            .bots
            .iter()
            .filter(|b| !b.paused && b.expression == BotExpressionState::Working)
            .count();
        let needs_you_total: usize = self.snapshot.bots.iter().map(|b| b.needs_you_count).sum();

        if !is_wide {
            let mut avatars = h_flex().items_center().gap_1();
            for bot in self.snapshot.bots.iter().take(3) {
                avatars = avatars.child(render_live_3d_bot_avatar(
                    bot.bot_id.as_str(),
                    &bot.avatar,
                    bot.expression,
                    20.0,
                    dark,
                    reduced_motion,
                    self.avatar_anim_secs,
                ));
            }
            let accent = if needs_you_total > 0 {
                cx.theme().warning
            } else if working_count > 0 {
                cx.theme().success
            } else {
                cx.theme().foreground
            };
            return v_flex()
                .id("tray-bots-compact-trigger")
                .w_full()
                .gap_1p5()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.emit(TrayPanelAction::OpenBots, cx);
                }))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xl()
                                .font_bold()
                                .text_color(accent)
                                .child(format!("{working_count}/{}", self.snapshot.bots.len())),
                        )
                        .child(avatars),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if needs_you_total > 0 {
                            format!(
                                "{needs_you_total} {}",
                                locale::text("needs attention", "条待关注", "則待關注")
                            )
                        } else if working_count > 0 {
                            format!(
                                "{working_count} {}",
                                locale::text("active now", "个正在运行", "個正在執行")
                            )
                        } else {
                            locale::text(
                                "All Bots standing by",
                                "全部 Bot 待命中",
                                "全部 Bot 待命中",
                            )
                            .to_string()
                        }),
                )
                .into_any_element();
        }

        let max_rows = if is_tall { 4 } else { 2 };
        let owner = cx.entity_id();
        let hover_wash = glide_fill::glide_surface_color(cx);
        let mut list = v_flex()
            .id("tray-bots-overview-list")
            .relative()
            .w_full()
            .gap_1()
            .on_hover(glide_fill::glide_container_listener(
                owner,
                TRAY_BOTS_HOVER_TRACK,
            ))
            .child(glide_fill::glide_backdrop(
                TRAY_BOTS_HOVER_TRACK,
                hover_wash,
                false,
            ));

        for bot in self.snapshot.bots.iter().take(max_rows) {
            let bot_id = bot.bot_id.clone();
            let row_key = bot_id.as_str().to_string();
            let status_color = if bot.paused || bot.expression == BotExpressionState::Paused {
                cx.theme().muted_foreground
            } else if bot.needs_you_count > 0 || bot.expression == BotExpressionState::NeedsYou {
                cx.theme().warning
            } else if bot.expression == BotExpressionState::Working {
                cx.theme().success
            } else {
                cx.theme().muted_foreground
            };
            let status_text = if bot.needs_you_count > 0 {
                format!(
                    "{} {}",
                    bot.needs_you_count,
                    locale::text("needs you", "待关注", "待關注")
                )
            } else if bot.active_workers > 0 {
                format!(
                    "{} {}",
                    bot.active_workers,
                    locale::text("workers", "个子任务", "個子任務")
                )
            } else {
                bot_expression_label(bot.expression, bot.paused).to_string()
            };

            list = list.child(
                h_flex()
                    .id(ElementId::Name(
                        format!("tray-bot-row:{}", bot.bot_id.as_str()).into(),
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
                        TRAY_BOTS_HOVER_TRACK,
                        row_key.clone(),
                        false,
                    ))
                    .on_prepaint(glide_fill::glide_row_prepaint(
                        TRAY_BOTS_HOVER_TRACK,
                        row_key,
                        7.0,
                        false,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.emit(TrayPanelAction::OpenBot(bot_id.clone()), cx);
                    }))
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .child(render_live_3d_bot_avatar(
                                bot.bot_id.as_str(),
                                &bot.avatar,
                                bot.expression,
                                20.0,
                                dark,
                                reduced_motion,
                                self.avatar_anim_secs,
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(bot.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(status_color.opacity(0.14))
                            .text_size(px(10.0))
                            .font_medium()
                            .text_color(status_color)
                            .child(status_text),
                    ),
            );
        }

        list.into_any_element()
    }

    fn render_runtime_health_body(
        &self,
        is_wide: bool,
        is_tall: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = self.snapshot.runtimes.len();
        let online = self
            .snapshot
            .runtimes
            .iter()
            .filter(|r| r.state == TrayRuntimeHealthState::Online)
            .count();
        let attention = self
            .snapshot
            .runtimes
            .iter()
            .filter(|r| {
                matches!(
                    r.state,
                    TrayRuntimeHealthState::Attention | TrayRuntimeHealthState::Connecting
                )
            })
            .count();
        let accent = if total == 0 {
            cx.theme().muted_foreground
        } else if online == total {
            cx.theme().success
        } else if attention > 0 || online > 0 {
            cx.theme().warning
        } else {
            cx.theme().danger
        };

        if !is_wide {
            let active_label = self
                .snapshot
                .runtimes
                .iter()
                .find(|r| r.is_active)
                .or_else(|| self.snapshot.runtimes.first())
                .map(|r| format!("{} · {}", r.name, r.route_label))
                .unwrap_or_else(|| locale::text("Local", "本地", "本機").to_string());
            return v_flex()
                .id("tray-runtime-health-compact")
                .w_full()
                .gap_1()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.emit(TrayPanelAction::OpenMain, cx);
                }))
                .child(
                    h_flex()
                        .items_baseline()
                        .justify_between()
                        .child(
                            div()
                                .text_xl()
                                .font_bold()
                                .text_color(accent)
                                .child(format!("{online}/{total}")),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(accent)
                                .child(locale::text("online", "在线", "在線")),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(active_label),
                )
                .into_any_element();
        }

        let max_rows = if is_tall { 4 } else { 3 };
        let mut list = v_flex().w_full().gap_1();
        for rt in self.snapshot.runtimes.iter().take(max_rows) {
            let dot = match rt.state {
                TrayRuntimeHealthState::Online => cx.theme().success,
                TrayRuntimeHealthState::Connecting | TrayRuntimeHealthState::Attention => {
                    cx.theme().warning
                }
                TrayRuntimeHealthState::Offline => cx.theme().danger,
                TrayRuntimeHealthState::Paused => cx.theme().muted_foreground.opacity(0.6),
            };
            list = list.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_1()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_1p5()
                            .child(div().flex_none().size(px(7.0)).rounded_full().bg(dot))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(rt.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(rt.route_label.clone()),
                    ),
            );
        }
        list.into_any_element()
    }

    fn render_repo_hub_status_body(&self, is_wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let repo = &self.snapshot.repo_hub;
        let (headline, accent) = if repo.ci_failing > 0 {
            (
                format!(
                    "{} {}",
                    repo.ci_failing,
                    locale::text("CI failed", "CI 失败", "CI 失敗")
                ),
                cx.theme().danger,
            )
        } else if repo.ci_running > 0 {
            (
                format!(
                    "{} {}",
                    repo.ci_running,
                    locale::text("CI running", "CI 运行中", "CI 執行中")
                ),
                cx.theme().warning,
            )
        } else if repo.open_prs > 0 {
            (
                format!(
                    "{} {}",
                    repo.open_prs,
                    locale::text("open PRs", "个 PR", "個 PR")
                ),
                cx.theme().primary,
            )
        } else if repo.git_pending_commits > 0 {
            (
                format!(
                    "{} {}",
                    repo.git_pending_commits,
                    locale::text("changes", "项变更", "項變更")
                ),
                cx.theme().warning,
            )
        } else if repo.ci_passing > 0 {
            (
                locale::text("CI passing", "CI 正常", "CI 正常").to_string(),
                cx.theme().success,
            )
        } else {
            (
                locale::text("Ready", "就绪", "就緒").to_string(),
                cx.theme().success,
            )
        };

        let subtitle = if let Some(name) = repo.repo_name.as_ref() {
            if repo.git_pending_commits > 0 {
                format!(
                    "{name} · {} {}",
                    repo.git_pending_commits,
                    locale::text("modified", "变更", "變更")
                )
            } else if repo.open_prs > 0 {
                format!("{name} · {} PR", repo.open_prs)
            } else {
                name.clone()
            }
        } else if repo.git_pending_commits > 0 {
            locale::text(
                "Uncommitted local Git changes",
                "工作区有未提交变更",
                "工作區有未提交變更",
            )
            .to_string()
        } else {
            locale::text(
                "Open Repo Hub for PR & CI",
                "打开仓库中心查看 PR 与 CI",
                "開啟倉庫中心檢視 PR 與 CI",
            )
            .to_string()
        };

        if is_wide {
            return h_flex()
                .id("tray-repo-hub-wide")
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap_0p5()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_bold()
                                .text_color(accent)
                                .child(headline),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(subtitle),
                        ),
                )
                .child(
                    Button::new("tray-open-repo-hub-monitor")
                        .xsmall()
                        .secondary()
                        .label(locale::text("Open", "打开", "開啟"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.emit(TrayPanelAction::OpenRepoHub, cx);
                        })),
                )
                .into_any_element();
        }

        v_flex()
            .id("tray-repo-hub-compact")
            .w_full()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.emit(TrayPanelAction::OpenRepoHub, cx);
            }))
            .child(
                div()
                    .truncate()
                    .text_base()
                    .font_bold()
                    .text_color(accent)
                    .child(headline),
            )
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(subtitle),
            )
            .into_any_element()
    }

    fn render_quick_actions_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut actions: Vec<(&str, &str, &str, TrayPanelAction)> = vec![(
            "tray-qa-new",
            "icons/vibex/message-square.svg",
            locale::text("New Chat", "新会话", "新會話"),
            TrayPanelAction::NewSession,
        )];
        if self.snapshot.workflows_enabled {
            actions.push((
                "tray-qa-workflows",
                "icons/vibex/workflow.svg",
                locale::text("Workflows", "工作流", "工作流"),
                TrayPanelAction::OpenWorkflows,
            ));
        }
        actions.push((
            "tray-qa-config",
            "icons/vibex/extensions.svg",
            locale::text("Config", "配置中心", "設定中心"),
            TrayPanelAction::OpenConfigCenter,
        ));
        actions.push((
            "tray-qa-repo-hub",
            "icons/vibex/git-branch.svg",
            locale::text("Repo Hub", "仓库中心", "倉庫中心"),
            TrayPanelAction::OpenRepoHub,
        ));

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
        let visible_entries: Vec<(usize, TrayWidgetItem)> = self
            .widgets
            .iter()
            .enumerate()
            .filter(|(_, widget)| self.is_widget_enabled(widget.kind))
            .map(|(orig_idx, widget)| (orig_idx, widget.clone()))
            .collect();
        let visible_total = visible_entries.len();
        let visible_items: Vec<TrayWidgetItem> = visible_entries
            .iter()
            .map(|(_, widget)| widget.clone())
            .collect();
        let rows = pack_bento_rows(&visible_items);
        let mut grid = v_flex().w_full().gap_2().p_3();

        for (row_idx, row) in rows.into_iter().enumerate() {
            let mut row_el = h_flex()
                .id(ElementId::Name(format!("tray-bento-row-{row_idx}").into()))
                .w_full()
                .items_stretch()
                .gap_2();
            for (vis_pos, widget) in row {
                let orig_idx = visible_entries[vis_pos].0;
                row_el = row_el.child(self.render_widget_card(
                    orig_idx,
                    vis_pos,
                    visible_total,
                    &widget,
                    cx,
                ));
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
    use vibex_core::{
        AgentUsageAggregate, AgentUsageCacheHitRate, AgentUsageCoverageSummary,
        AgentUsageMetricCoverage, AgentUsageMetricValue,
    };

    use super::*;

    fn trend_bucket(label: &str, tokens: u64) -> AgentUsageTrendBucket {
        let reqs = u64::from(tokens > 0);
        AgentUsageTrendBucket {
            id: label.to_string(),
            label: label.to_string(),
            start_at_ms: 0,
            end_at_ms: 0,
            aggregate: AgentUsageAggregate {
                requests: reqs,
                api_requests: None,
                api_requests_reported_turns: 0,
                total_tokens: AgentUsageMetricValue {
                    value: Some(tokens),
                    coverage: AgentUsageMetricCoverage::Complete,
                    known_requests: reqs,
                    derived_requests: 0,
                    total_requests: reqs,
                },
                input_tokens: AgentUsageMetricValue::unknown(reqs),
                output_tokens: AgentUsageMetricValue::unknown(reqs),
                cached_tokens: AgentUsageMetricValue::unknown(reqs),
                thought_tokens: AgentUsageMetricValue::unknown(reqs),
                cached_write_tokens: AgentUsageMetricValue::unknown(reqs),
                cache_hit_rate: AgentUsageCacheHitRate {
                    basis_points: None,
                    cached_read_tokens: 0,
                    denominator_tokens: 0,
                    eligible_requests: 0,
                    total_requests: reqs,
                    coverage: AgentUsageMetricCoverage::Unknown,
                },
                coverage: AgentUsageCoverageSummary::default(),
                last_activity_at_ms: None,
            },
        }
    }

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

        let monitor_rows = pack_bento_rows(&TrayPresetId::Monitor.widgets());
        // Monitor: [ActiveSessions(4)] | [PendingApprovals(2), TodayUsage(2)] | [BotsOverview(4)] |
        //          [RuntimeHealth(2), RepoHubStatus(2)] | [WorkflowsStatus(4)] | [SubscriptionQuota(4)]
        assert_eq!(monitor_rows.len(), 6);
        assert_eq!(monitor_rows[0].len(), 1);
        assert_eq!(monitor_rows[1].len(), 2);
        assert_eq!(monitor_rows[2].len(), 1);
        assert_eq!(monitor_rows[3].len(), 2);
        assert_eq!(monitor_rows[4].len(), 1);
        assert_eq!(monitor_rows[5].len(), 1);
    }

    #[test]
    fn aggregate_today_usage_buckets_groups_24_hours_into_8_three_hour_windows() {
        let hourly: Vec<AgentUsageTrendBucket> = (0..24)
            .map(|h| trend_bucket(&format!("{h:02}:00"), if h == 10 { 1_500 } else { 100 }))
            .collect();
        let aggregated = aggregate_today_usage_buckets(&hourly, 11);
        assert_eq!(aggregated.len(), 8);
        // Slot 3 covers 09:00..12:00 (hours 9, 10, 11 -> 100 + 1500 + 100 = 1700)
        assert_eq!(aggregated[3].label, "09:00-12:00");
        assert_eq!(aggregated[3].tokens, 1_700);
        assert!(aggregated[3].is_current);
        assert!(!aggregated[3].is_future);
        assert!(!aggregated[2].is_current);
        assert!(!aggregated[2].is_future);
        assert!(aggregated[4].is_future);
        assert!(aggregated[7].is_future);
    }

    #[test]
    fn format_compact_tokens_formats_scales_cleanly() {
        assert_eq!(format_compact_tokens(420), "420");
        assert_eq!(format_compact_tokens(12_500), "12.5k");
        assert_eq!(format_compact_tokens(2_340_000), "2.3M");
    }
}
