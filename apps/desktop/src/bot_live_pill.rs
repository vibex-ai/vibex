//! Frameless, always-on-top, non-focus-stealing GPUI floating window hosting
//! [`vibex_bot_ui::BotLivePillRoot`] for Vibex Bot Live Co-Pilot.
//!
//! All session mutations and event subscriptions flow strictly through
//! [`vibex_backend::BackendFacade::bot`]; this surface never touches runtime
//! internals directly.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use gpui::{
    Bounds, Context, DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Task, Window, WindowControlArea, canvas, div, fill, outline, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::ActiveTheme as _;
use vibex_backend::BackendFacade;
use vibex_bot_ui::{
    BotLiveDockEdge, BotLivePillBridge, BotLivePillCommand, BotLivePillRoot, BotLivePillSnapshot,
    BotSpaceAppearance, BotSpaceLocale, BotSpaceThemePalette, PILL_COLLAPSED_HEIGHT_PX,
    PILL_COLLAPSED_WIDTH_PX, PILL_DRAG_THRESHOLD_PX, PILL_EDGE_SNAP_THRESHOLD_PX,
    PILL_EXPANDED_HEIGHT_PX, PILL_EXPANDED_WIDTH_PX, PILL_HOVER_HEIGHT_PX, PILL_HOVER_WIDTH_PX,
    PILL_MASCOT_DRAG_WIDTH_PX, PILL_MASCOT_TOP_PAD_PX, PILL_SUBTITLE_COLLAPSED_HEIGHT_PX,
    PILL_SUBTITLE_HOVER_HEIGHT_PX, compute_mascot_drag_rect, compute_pill_active_region_in,
    is_in_pill_drag_zone, recent_floating_subtitles, resolve_dock_edge_snap,
};
use vibex_core::{
    BotAvatar, BotId, BotLiveCoPilotEvent, BotLiveCoPilotEventKind, BotLiveCoPilotPhase,
    BotLiveCoPilotSnapshot, BotLiveConfirmSource, BotLiveTranscriptRole, VibexSessionId,
};

use crate::nsh_host::{NshHostEnv, mount_nsh_view};

const DOUBLE_ESC_WINDOW_MS: u128 = 1_000;
/// Grace period (ms) after the cursor leaves the floating Bot mascot or action
/// bar before folding Stage 2 back to the compact mascot + status nameplate.
const HOVER_COLLAPSE_GRACE_MS: u64 = 240;
/// Duration (seconds) of the SayGo Companion Pill takeoff arc from the Bot
/// chat header up to the screen-top resting position.
const FLIGHT_TAKEOFF_DURATION_SECS: f32 = 0.38;
/// Duration (seconds) of the SayGo Companion Pill return arc back down into
/// the Bot chat header when stopping SayGo while that Bot's chat is open.
const FLIGHT_RETURN_DURATION_SECS: f32 = 0.36;
/// Maximum safety timeout (ms) for a return flight before forcing closure in
/// case the OS compositor pauses frame callbacks on an occluded window.
const FLIGHT_RETURN_SAFETY_TIMEOUT_MS: u64 = 750;
/// Local vertical travel (logical px) used on platforms whose floating window
/// does not translate across global screen coordinates.
const FLIGHT_LOCAL_TRAVEL_Y_PX: f32 = 34.0;

/// Screen/window geometry of a Bot direct chat's top-center avatar slot, used
/// to anchor the SayGo Companion Pill's takeoff & return flight animations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotLiveFlightAnchor {
    /// Horizontal center of the Bot chat stage (`main_view`) relative to the
    /// main workbench window's top-left corner (logical px).
    pub stage_center_x: f32,
    /// Top Y of the Bot chat avatar slot (`stage_top + 8.0`) relative to the
    /// main workbench window's top-left corner (logical px).
    pub stage_avatar_top_y: f32,
    /// Main workbench window's top-left origin in display logical coordinates
    /// when reported by the platform (`None` on Wayland `xdg_toplevel`).
    pub main_window_origin: Option<(f32, f32)>,
    /// Exact Hyprland compositor placement used on Wayland to translate the
    /// main window's coordinates into `vibex-bot-live-pill`'s LayerShell grid.
    pub hyprland_placement: Option<crate::bot_live_overlay::HyprlandWindowPlacement>,
    /// Main workbench window viewport size in logical px.
    pub main_window_size: (f32, f32),
}

impl BotLiveFlightAnchor {
    /// Resolves the Companion Pill container's top-left origin in
    /// display/surface logical coordinates at `ui_scale = 1.0` so its 68 px
    /// Bot mascot aligns directly over the Bot chat's top-center avatar slot.
    pub fn resolve_canvas_origin(&self, display_size: (f32, f32)) -> (f32, f32) {
        self.resolve_canvas_origin_scaled(display_size, 1.0)
    }

    /// Resolves the Companion Pill container's top-left origin scaled by
    /// `ui_scale` (`window_scale_percent / 100.0`).
    pub fn resolve_canvas_origin_scaled(
        &self,
        display_size: (f32, f32),
        ui_scale: f32,
    ) -> (f32, f32) {
        let ui_scale = ui_scale.clamp(0.5, 3.0);
        let box_w = PILL_EXPANDED_WIDTH_PX * ui_scale;
        let collapsed_h = PILL_COLLAPSED_HEIGHT_PX * ui_scale;
        let mascot_w = PILL_MASCOT_DRAG_WIDTH_PX * ui_scale;
        let mascot_top_pad = PILL_MASCOT_TOP_PAD_PX * ui_scale;
        let disp_w = display_size.0.max(box_w);
        let disp_h = display_size.1.max(collapsed_h);
        let (win_x, win_y) = self
            .hyprland_placement
            .map(|p| p.resolve_in_layer_surface((disp_w, disp_h)))
            .or(self.main_window_origin)
            .unwrap_or_else(|| {
                (
                    ((disp_w - self.main_window_size.0) * 0.5).max(0.0),
                    ((disp_h - self.main_window_size.1) * 0.5).max(0.0),
                )
            });
        let mascot_center_x = win_x + self.stage_center_x;
        let mascot_top_y = win_y + self.stage_avatar_top_y;
        let mascot_half_pad = (box_w - mascot_w) * 0.5;
        let min_x = -mascot_half_pad;
        let max_x = (disp_w - box_w + mascot_half_pad).max(min_x);
        let max_y = (disp_h - collapsed_h).max(0.0);
        (
            (mascot_center_x - box_w * 0.5).clamp(min_x, max_x),
            (mascot_top_y - mascot_top_pad).clamp(0.0, max_y),
        )
    }

    /// Default screen-top resting origin for the Companion Pill on a display of
    /// logical size `display_size` at `ui_scale = 1.0`.
    pub fn default_resting_origin(display_size: (f32, f32)) -> (f32, f32) {
        Self::default_resting_origin_scaled(display_size, 1.0)
    }

    /// Default screen-top resting origin for the Companion Pill scaled by
    /// `ui_scale`.
    pub fn default_resting_origin_scaled(display_size: (f32, f32), ui_scale: f32) -> (f32, f32) {
        let box_w = PILL_EXPANDED_WIDTH_PX * ui_scale.clamp(0.5, 3.0);
        let disp_w = display_size.0.max(box_w);
        (((disp_w - box_w) * 0.5).max(0.0), 12.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BotLiveFlightKind {
    Takeoff,
    Return,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BotLiveFlightSample {
    origin: (f32, f32),
    eased_u: f32,
    scale: f32,
    opacity: f32,
    local_offset_y: f32,
}

#[derive(Debug, Clone, Copy)]
struct BotLiveFlightState {
    kind: BotLiveFlightKind,
    start_origin: (f32, f32),
    end_origin: (f32, f32),
    translates_globally: bool,
    started_at: Instant,
    duration_secs: f32,
}

fn ease_out_quart(t: f32) -> f32 {
    let inv = 1.0 - t;
    1.0 - inv * inv * inv * inv
}

fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Computes the quadratic Bézier control point for a smooth curved flight arc
/// between the Bot chat header dock and the floating screen-top resting slot.
fn flight_bezier_control(
    kind: BotLiveFlightKind,
    start: (f32, f32),
    end: (f32, f32),
) -> (f32, f32) {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let dist = (dx * dx + dy * dy).sqrt();
    // Add a subtle lateral arc bow when the trajectory is almost purely
    // vertical so takeoff and return feel organic rather than mechanical.
    let vertical_bow = if dx.abs() < 48.0 && dist > 24.0 {
        let magnitude = (dist * 0.10).clamp(10.0, 26.0);
        match kind {
            BotLiveFlightKind::Takeoff => magnitude,
            BotLiveFlightKind::Return => -magnitude,
        }
    } else {
        0.0
    };
    match kind {
        BotLiveFlightKind::Takeoff => (
            lerp(start.0, end.0, 0.24) + vertical_bow,
            lerp(start.1, end.1, 0.74),
        ),
        BotLiveFlightKind::Return => (
            lerp(start.0, end.0, 0.76) + vertical_bow,
            lerp(start.1, end.1, 0.26),
        ),
    }
}

fn eval_quad_bezier(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), u: f32) -> (f32, f32) {
    let u = u.clamp(0.0, 1.0);
    let inv = 1.0 - u;
    let inv2 = inv * inv;
    let two_inv_u = 2.0 * inv * u;
    let u2 = u * u;
    (
        inv2 * p0.0 + two_inv_u * p1.0 + u2 * p2.0,
        inv2 * p0.1 + two_inv_u * p1.1 + u2 * p2.1,
    )
}

fn sample_flight(
    kind: BotLiveFlightKind,
    start: (f32, f32),
    end: (f32, f32),
    progress: f32,
    translates_globally: bool,
) -> BotLiveFlightSample {
    let t = progress.clamp(0.0, 1.0);
    let ctrl = flight_bezier_control(kind, start, end);
    match kind {
        BotLiveFlightKind::Takeoff => {
            let u = ease_out_quart(t);
            let origin = eval_quad_bezier(start, ctrl, end, u);
            let opacity = if translates_globally {
                1.0
            } else {
                (t / 0.18).clamp(0.0, 1.0)
            };
            let local_offset_y = if translates_globally {
                0.0
            } else {
                FLIGHT_LOCAL_TRAVEL_Y_PX * (1.0 - u)
            };
            BotLiveFlightSample {
                origin,
                eased_u: u,
                scale: 1.0,
                opacity,
                local_offset_y,
            }
        }
        BotLiveFlightKind::Return => {
            let u = ease_in_out_cubic(t);
            let origin = eval_quad_bezier(start, ctrl, end, u);
            // Keep the mascot solid all the way down to the exact chat avatar
            // slot when translating globally so there is never a mid-air vanish
            // before touchdown.
            let opacity = if translates_globally || t < 0.72 {
                1.0
            } else {
                ((1.0 - t) / 0.28).clamp(0.0, 1.0)
            };
            let local_offset_y = if translates_globally {
                0.0
            } else {
                FLIGHT_LOCAL_TRAVEL_Y_PX * u
            };
            BotLiveFlightSample {
                origin,
                eased_u: u,
                scale: 1.0,
                opacity,
                local_offset_y,
            }
        }
    }
}

/// Adjusts the starting companion-box origin when returning from a side-docked
/// edge tab so the full 68 px mascot emerges directly from that edge without
/// jumping horizontally first.
#[cfg_attr(not(test), allow(dead_code))]
fn undocked_return_start_origin(
    cur_origin: (f32, f32),
    docked_edge: BotLiveDockEdge,
) -> (f32, f32) {
    undocked_return_start_origin_scaled(cur_origin, docked_edge, 1.0)
}

fn undocked_return_start_origin_scaled(
    cur_origin: (f32, f32),
    docked_edge: BotLiveDockEdge,
    ui_scale: f32,
) -> (f32, f32) {
    let s = ui_scale.clamp(0.5, 3.0);
    let box_w = PILL_EXPANDED_WIDTH_PX * s;
    match docked_edge {
        BotLiveDockEdge::Left => (cur_origin.0 + 32.0 * s - box_w * 0.5, cur_origin.1),
        BotLiveDockEdge::Right => (cur_origin.0 + box_w - 32.0 * s - box_w * 0.5, cur_origin.1),
        BotLiveDockEdge::Top | BotLiveDockEdge::None => cur_origin,
    }
}

/// Computes the Windows `SetWindowRgn` active clip/input rectangle in GPUI
/// logical coordinates for a fixed-size frameless companion window of width
/// `container_w_logical` rendered at `ui_scale`.
#[allow(clippy::too_many_arguments)]
fn resolve_fixed_window_active_region(
    container_w_logical: f32,
    ui_scale: f32,
    docked_edge: BotLiveDockEdge,
    hovered: bool,
    expanded: bool,
    dragging: bool,
    in_flight: bool,
    subtitles_visible: bool,
) -> Option<(f32, f32, f32, f32)> {
    let ui_scale = ui_scale.clamp(0.5, 3.0);
    let container_w_logical = container_w_logical.max(1.0);
    if subtitles_visible && !expanded && !in_flight {
        // On Windows, `SetWindowRgn` clips painting as well as input, so expand
        // the region across the actual container width to keep floating
        // subtitles completely visible beneath the Bot companion.
        let sub_h = if hovered && !dragging {
            PILL_SUBTITLE_HOVER_HEIGHT_PX
        } else {
            PILL_SUBTITLE_COLLAPSED_HEIGHT_PX
        };
        return Some((0.0, 0.0, container_w_logical, sub_h * ui_scale));
    }
    compute_pill_active_region_in(
        container_w_logical / ui_scale,
        docked_edge,
        hovered && !in_flight,
        expanded && !in_flight,
        dragging,
    )
    .map(|(x, y, w, h)| (x * ui_scale, y * ui_scale, w * ui_scale, h * ui_scale))
}

/// Events emitted by [`BotLivePillSurface`] back to [`crate::app::VibexWorkbench`].
#[derive(Debug, Clone)]
pub enum BotLivePillSurfaceEvent {
    SnapshotUpdated(Option<Box<BotLiveCoPilotSnapshot>>),
    OpenWorkerSession(VibexSessionId),
    /// Emitted on the exact first configured frame when the Companion Pill
    /// launches out of the Bot chat header so the workbench hides the chat's
    /// top avatar atomically without a blank gap or duplicate avatar.
    TakeoffStarted(BotId),
    /// Requests the owning workbench to close this pill (animating a return
    /// flight back to the Bot chat header when that Bot's chat is open).
    CloseRequested(BotId),
    /// Emitted once a return flight back to the Bot chat header finishes.
    ReturnFlightFinished(BotId),
    /// Immediate hard close without return flight (e.g. error state).
    Closed,
}

/// Dragging state tracked across mouse down -> move -> release for smooth
/// free-floating movement and screen-edge snap/collapse on Wayland & Windows.
#[derive(Debug, Clone, Copy)]
struct PillDragState {
    /// Start pointer position in canvas logical px (Wayland) or physical screen px (Windows).
    start_cursor: (f32, f32),
    /// Start companion origin in canvas logical px (Wayland) or physical screen px (Windows).
    start_origin: (f32, f32),
    /// Whether pointer movement exceeded [`PILL_DRAG_THRESHOLD_PX`].
    moved: bool,
    /// Dock edge active when the drag began (used to undock once pulled away).
    started_from_edge: BotLiveDockEdge,
}

/// Deduplication key for OS-level active input/clip region updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PillRegionKey {
    origin_x: i32,
    origin_y: i32,
    viewport_w: i32,
    stage: u8,
    dock_tag: u8,
    dragging: bool,
    in_flight: bool,
    subtitles_visible: bool,
    scale_bits: u32,
    ui_scale_bits: u32,
}

/// GPUI floating window view hosting the embedded NSH [`BotLivePillRoot`].
pub struct BotLivePillSurface {
    backend: BackendFacade,
    tokio: tokio::runtime::Handle,
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    nsh_env: NshHostEnv,
    bridge: Arc<BotLivePillBridge>,
    snapshot: BotLivePillSnapshot,
    focus_handle: FocusHandle,
    last_escape_at: Option<Instant>,
    mascot_hovered: bool,
    content_hovered: bool,
    fixed_region_mode: bool,
    /// True on Linux Wayland full-screen `Layer::Overlay` canvas where the
    /// `352 × 486` companion box is positioned directly inside the display
    /// canvas via `canvas_origin` and `wl_surface::set_input_region`.
    canvas_overlay_mode: bool,
    canvas_origin: Option<(f32, f32)>,
    drag_state: Option<PillDragState>,
    applied_region_key: Option<PillRegionKey>,
    applied_window_size: Option<(u32, u32)>,
    pending_takeoff_anchor: Option<BotLiveFlightAnchor>,
    flight: Option<BotLiveFlightState>,
    return_fallback_task: Option<Task<()>>,
    close_requested: bool,
    return_finished_emitted: bool,
    stt_download_error_active: bool,
    hover_leave_task: Option<Task<()>>,
    _command_task: Task<()>,
    _event_task: Task<()>,
    action_task: Option<Task<()>>,
}

impl EventEmitter<BotLivePillSurfaceEvent> for BotLivePillSurface {}

impl Focusable for BotLivePillSurface {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BotLivePillSurface {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        backend: BackendFacade,
        tokio: tokio::runtime::Handle,
        bot_id: BotId,
        bot_name: String,
        avatar: BotAvatar,
        initial_live: Option<BotLiveCoPilotSnapshot>,
        initial_error: Option<String>,
        theme_palette: BotSpaceThemePalette,
        appearance: BotSpaceAppearance,
        initial_show_subtitles: bool,
        fixed_region_mode: bool,
        canvas_overlay_mode: bool,
        initial_takeoff_anchor: Option<BotLiveFlightAnchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::bot_live_overlay::configure_frameless_transparent_window(window);
        crate::bot_live_overlay::exclude_window_from_capture(window);
        let pending_takeoff_anchor = if initial_error.is_none() && !appearance.reduced_motion {
            initial_takeoff_anchor
        } else {
            None
        };
        let starting_takeoff = pending_takeoff_anchor.is_some();
        let translates_globally = canvas_overlay_mode || cfg!(target_os = "windows");
        let initial_snapshot = BotLivePillSnapshot {
            locale: BotSpaceLocale::from_shared(crate::locale::shared_locale()),
            dark_mode: cx.theme().is_dark(),
            theme_palette: Some(theme_palette),
            appearance: appearance.clone(),
            bot_id,
            bot_name,
            avatar,
            live: initial_live,
            transcript: Vec::new(),
            hovered: false,
            expanded: initial_error.is_some(),
            show_subtitles: initial_show_subtitles,
            docked_edge: BotLiveDockEdge::None,
            dragging: false,
            status_error: initial_error,
            pointer_gaze: None,
            in_flight: starting_takeoff,
            flight_scale: 1.0,
            flight_opacity: if starting_takeoff && !translates_globally {
                0.0
            } else {
                1.0
            },
            flight_offset_y: if starting_takeoff && !translates_globally {
                FLIGHT_LOCAL_TRAVEL_Y_PX
            } else {
                0.0
            },
        };

        let (bridge, mut command_rx) = BotLivePillBridge::new(initial_snapshot.clone());
        let (nsh_view, nsh_env) = mount_nsh_view::<BotLivePillRoot, BotLivePillBridge, Self>(
            "vibex-bot-live-pill",
            Arc::clone(&bridge),
            appearance.reduced_motion,
            true,
            window,
            cx,
        );

        let command_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(cmd) = command_rx.next().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.handle_pill_command(cmd, window, cx);
                });
            }
        });

        let event_backend = backend.clone();
        let event_tokio = tokio.clone();
        let event_task = cx.spawn(async move |this, cx| {
            enum PillLiveStreamItem {
                Snapshot(Box<BotLiveCoPilotSnapshot>),
                Event(Box<BotLiveCoPilotEvent>),
            }

            let (tx, mut rx) = futures_channel::mpsc::unbounded::<PillLiveStreamItem>();
            let pump_handle = event_tokio.spawn(async move {
                let Ok(mut sub) = event_backend.bot().subscribe_bot_live_events() else {
                    return;
                };
                // Reconcile the authoritative snapshot right after subscribing so
                // any fast transition (such as STT download finishing during window
                // creation) is never missed.
                if let Ok(Some(fresh)) = event_backend.bot().get_bot_live_snapshot().await
                    && tx
                        .unbounded_send(PillLiveStreamItem::Snapshot(Box::new(fresh)))
                        .is_err()
                {
                    return;
                }
                while let Ok(Some(ev)) = sub.next().await {
                    if tx
                        .unbounded_send(PillLiveStreamItem::Event(Box::new(ev)))
                        .is_err()
                    {
                        break;
                    }
                }
            });

            while let Some(item) = rx.next().await {
                let updated = this.update(cx, |this, cx| match item {
                    PillLiveStreamItem::Snapshot(fresh) => {
                        this.reconcile_live_snapshot(*fresh, cx);
                    }
                    PillLiveStreamItem::Event(ev) => {
                        this.apply_live_event(*ev, cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
            pump_handle.abort();
        });

        let initial_window_size = if fixed_region_mode && !canvas_overlay_mode {
            let ui_scale = nsh_env.last_ui_scale.clamp(0.5, 3.0);
            Some((
                (PILL_EXPANDED_WIDTH_PX * ui_scale).round() as u32,
                (PILL_EXPANDED_HEIGHT_PX * ui_scale).round() as u32,
            ))
        } else {
            None
        };

        let mut surface = Self {
            backend,
            tokio,
            nsh_view,
            nsh_env,
            bridge,
            snapshot: initial_snapshot,
            focus_handle: cx.focus_handle(),
            last_escape_at: None,
            mascot_hovered: false,
            content_hovered: false,
            fixed_region_mode,
            canvas_overlay_mode,
            canvas_origin: None,
            drag_state: None,
            applied_region_key: None,
            applied_window_size: initial_window_size,
            pending_takeoff_anchor,
            flight: None,
            return_fallback_task: None,
            close_requested: false,
            return_finished_emitted: false,
            stt_download_error_active: false,
            hover_leave_task: None,
            _command_task: command_task,
            _event_task: event_task,
            action_task: None,
        };
        surface.sync_window_size(window, cx);
        surface
    }

    fn ui_scale(&self) -> f32 {
        self.nsh_env.last_ui_scale.clamp(0.5, 3.0)
    }

    pub fn bot_id(&self) -> &BotId {
        &self.snapshot.bot_id
    }

    /// Toggles floating subtitles beneath the collapsed Bot mascot (used both
    /// for temporary per-session toggles on the pill and live syncing when the
    /// owner updates persistent Bot SayGo settings).
    pub fn set_show_subtitles(&mut self, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.show_subtitles == show {
            return;
        }
        self.snapshot.show_subtitles = show;
        self.sync_window_size(window, cx);
        self.push_snapshot(cx);
    }

    fn has_visible_subtitles(&self) -> bool {
        let show_quick_bar = (self.snapshot.hovered || self.snapshot.expanded)
            && !self.snapshot.dragging
            && !self.is_in_flight();
        let is_tucked = self.snapshot.docked_edge != BotLiveDockEdge::None
            && !show_quick_bar
            && !self.snapshot.dragging
            && !self.is_in_flight();
        self.snapshot.show_subtitles
            && !self.snapshot.expanded
            && !self.is_in_flight()
            && !is_tucked
            && !recent_floating_subtitles(&self.snapshot.transcript).is_empty()
    }

    fn is_in_flight(&self) -> bool {
        self.flight.is_some() || self.pending_takeoff_anchor.is_some()
    }

    fn emit_return_flight_finished(&mut self, cx: &mut Context<Self>) {
        if self.return_finished_emitted {
            return;
        }
        self.return_finished_emitted = true;
        self.flight = None;
        self.return_fallback_task = None;
        cx.emit(BotLivePillSurfaceEvent::ReturnFlightFinished(
            self.snapshot.bot_id.clone(),
        ));
    }

    /// Starts the smooth return flight from the Companion Pill's current screen
    /// position back down to the Bot chat header's avatar slot.
    pub fn start_return_flight(
        &mut self,
        anchor: BotLiveFlightAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.return_finished_emitted {
            return;
        }
        if crate::motion::reduced_motion(cx) {
            self.emit_return_flight_finished(cx);
            return;
        }

        let prev_dock = self.snapshot.docked_edge;
        self.pending_takeoff_anchor = None;
        self.drag_state = None;
        self.hover_leave_task = None;
        self.mascot_hovered = false;
        self.content_hovered = false;
        self.snapshot.hovered = false;
        self.snapshot.expanded = false;
        self.snapshot.dragging = false;
        self.snapshot.docked_edge = BotLiveDockEdge::None;
        self.snapshot.live = None;

        let flight = self.build_return_flight(anchor, prev_dock, window, cx);
        if self.canvas_overlay_mode {
            self.canvas_origin = Some(flight.start_origin);
        }
        self.flight = Some(flight);
        self.snapshot.in_flight = true;
        self.snapshot.flight_scale = 1.0;
        self.snapshot.flight_opacity = 1.0;
        self.snapshot.flight_offset_y = 0.0;
        self.sync_window_size(window, cx);
        self.push_snapshot(cx);

        // Defensive timeout in case the OS compositor pauses frame callbacks
        // while the surface is occluded so the window never sticks open.
        self.return_fallback_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(FLIGHT_RETURN_SAFETY_TIMEOUT_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.emit_return_flight_finished(cx);
            });
        }));

        cx.on_next_frame(window, |_this, _window, cx| {
            cx.notify();
        });
    }

    fn build_return_flight(
        &mut self,
        anchor: BotLiveFlightAnchor,
        prev_dock: BotLiveDockEdge,
        window: &Window,
        cx: &gpui::App,
    ) -> BotLiveFlightState {
        let ui_scale = self.ui_scale();
        if self.canvas_overlay_mode {
            let vp_w: f32 = window.viewport_size().width.into();
            let vp_h: f32 = window.viewport_size().height.into();
            let disp = (
                if vp_w > 1.0 { vp_w } else { 1920.0 },
                if vp_h > 1.0 { vp_h } else { 1080.0 },
            );
            let cur_origin = self.canvas_origin.unwrap_or_else(|| {
                BotLiveFlightAnchor::default_resting_origin_scaled(disp, ui_scale)
            });
            let start = undocked_return_start_origin_scaled(cur_origin, prev_dock, ui_scale);
            let end = anchor.resolve_canvas_origin_scaled(disp, ui_scale);
            return BotLiveFlightState {
                kind: BotLiveFlightKind::Return,
                start_origin: start,
                end_origin: end,
                translates_globally: true,
                started_at: Instant::now(),
                duration_secs: FLIGHT_RETURN_DURATION_SECS,
            };
        }

        #[cfg(target_os = "windows")]
        {
            let scale = window.scale_factor().max(1.0);
            let disp = cx
                .primary_display()
                .map(|d| {
                    (
                        f32::from(d.bounds().size.width),
                        f32::from(d.bounds().size.height),
                    )
                })
                .unwrap_or((1920.0, 1080.0));
            let cur_origin = crate::bot_live_overlay::windows_window_pos(window)
                .map(|(wx, wy)| (wx as f32 / scale, wy as f32 / scale))
                .unwrap_or_else(|| {
                    BotLiveFlightAnchor::default_resting_origin_scaled(disp, ui_scale)
                });
            let start = undocked_return_start_origin_scaled(cur_origin, prev_dock, ui_scale);
            let end = anchor.resolve_canvas_origin_scaled(disp, ui_scale);
            BotLiveFlightState {
                kind: BotLiveFlightKind::Return,
                start_origin: start,
                end_origin: end,
                translates_globally: true,
                started_at: Instant::now(),
                duration_secs: FLIGHT_RETURN_DURATION_SECS,
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = (anchor, prev_dock, window, cx, ui_scale);
            BotLiveFlightState {
                kind: BotLiveFlightKind::Return,
                start_origin: (0.0, 0.0),
                end_origin: (0.0, 0.0),
                translates_globally: false,
                started_at: Instant::now(),
                duration_secs: FLIGHT_RETURN_DURATION_SECS,
            }
        }
    }

    fn try_begin_pending_takeoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut anchor) = self.pending_takeoff_anchor else {
            return;
        };
        let ui_scale = self.ui_scale();

        if self.canvas_overlay_mode {
            let vp_w: f32 = window.viewport_size().width.into();
            let vp_h: f32 = window.viewport_size().height.into();
            if vp_w <= 1.0 || vp_h <= 1.0 {
                // Wait for Wayland LayerShell initial configure before launching
                // the takeoff arc so display dimensions are exact.
                cx.on_next_frame(window, |_this, _window, cx| {
                    cx.notify();
                });
                return;
            }
            self.pending_takeoff_anchor = None;
            // Re-query Hyprland placement now that `vibex-bot-live-pill` is
            // mapped so `layer_relative_origin` aligns pixel-for-pixel.
            if let Some(live_placement) =
                crate::bot_live_overlay::hyprland_process_window_placement()
            {
                anchor.hyprland_placement = Some(live_placement);
            }
            let disp = (vp_w, vp_h);
            let start = anchor.resolve_canvas_origin_scaled(disp, ui_scale);
            let end = BotLiveFlightAnchor::default_resting_origin_scaled(disp, ui_scale);
            self.canvas_origin = Some(start);
            self.flight = Some(BotLiveFlightState {
                kind: BotLiveFlightKind::Takeoff,
                start_origin: start,
                end_origin: end,
                translates_globally: true,
                started_at: Instant::now(),
                duration_secs: FLIGHT_TAKEOFF_DURATION_SECS,
            });
            cx.emit(BotLivePillSurfaceEvent::TakeoffStarted(
                self.snapshot.bot_id.clone(),
            ));
            return;
        }

        self.pending_takeoff_anchor = None;
        #[cfg(target_os = "windows")]
        {
            let scale = window.scale_factor().max(1.0);
            let disp = cx
                .primary_display()
                .map(|d| {
                    (
                        f32::from(d.bounds().size.width),
                        f32::from(d.bounds().size.height),
                    )
                })
                .unwrap_or((1920.0, 1080.0));
            let start = anchor.resolve_canvas_origin_scaled(disp, ui_scale);
            let end = crate::bot_live_overlay::windows_window_pos(window)
                .map(|(wx, wy)| (wx as f32 / scale, wy as f32 / scale))
                .unwrap_or_else(|| {
                    BotLiveFlightAnchor::default_resting_origin_scaled(disp, ui_scale)
                });
            crate::bot_live_overlay::windows_move_window(
                window,
                (start.0 * scale).round() as i32,
                (start.1 * scale).round() as i32,
            );
            self.flight = Some(BotLiveFlightState {
                kind: BotLiveFlightKind::Takeoff,
                start_origin: start,
                end_origin: end,
                translates_globally: true,
                started_at: Instant::now(),
                duration_secs: FLIGHT_TAKEOFF_DURATION_SECS,
            });
            cx.emit(BotLivePillSurfaceEvent::TakeoffStarted(
                self.snapshot.bot_id.clone(),
            ));
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = anchor;
            self.flight = Some(BotLiveFlightState {
                kind: BotLiveFlightKind::Takeoff,
                start_origin: (0.0, 0.0),
                end_origin: (0.0, 0.0),
                translates_globally: false,
                started_at: Instant::now(),
                duration_secs: FLIGHT_TAKEOFF_DURATION_SECS,
            });
            cx.emit(BotLivePillSurfaceEvent::TakeoffStarted(
                self.snapshot.bot_id.clone(),
            ));
        }
    }

    fn apply_flight_origin(&mut self, origin: (f32, f32), window: &mut Window) {
        if self.canvas_overlay_mode {
            self.canvas_origin = Some(origin);
        } else {
            #[cfg(target_os = "windows")]
            {
                let scale = window.scale_factor().max(1.0);
                crate::bot_live_overlay::windows_move_window(
                    window,
                    (origin.0 * scale).round() as i32,
                    (origin.1 * scale).round() as i32,
                );
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (origin, window);
            }
        }
    }

    fn step_flight(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(BotLiveFlightState, f32, BotLiveFlightSample)> {
        self.try_begin_pending_takeoff(window, cx);

        let flight = self.flight?;

        let reduced = crate::motion::reduced_motion(cx);
        let progress = if reduced || flight.duration_secs <= 0.0 {
            1.0
        } else {
            (flight.started_at.elapsed().as_secs_f32() / flight.duration_secs).clamp(0.0, 1.0)
        };

        let sample = sample_flight(
            flight.kind,
            flight.start_origin,
            flight.end_origin,
            progress,
            flight.translates_globally,
        );
        if flight.translates_globally {
            self.apply_flight_origin(sample.origin, window);
        }

        if progress >= 1.0 {
            match flight.kind {
                BotLiveFlightKind::Takeoff => {
                    self.flight = None;
                    if flight.translates_globally {
                        self.apply_flight_origin(flight.end_origin, window);
                    }
                    self.snapshot.in_flight = false;
                    self.snapshot.flight_scale = 1.0;
                    self.snapshot.flight_opacity = 1.0;
                    self.snapshot.flight_offset_y = 0.0;
                    self.bridge.push_snapshot(self.snapshot.clone());
                }
                BotLiveFlightKind::Return => {
                    if flight.translates_globally {
                        self.apply_flight_origin(flight.end_origin, window);
                    } else {
                        self.snapshot.in_flight = true;
                        self.snapshot.flight_scale = sample.scale;
                        self.snapshot.flight_opacity = 0.0;
                        self.snapshot.flight_offset_y = sample.local_offset_y;
                        self.bridge.push_snapshot(self.snapshot.clone());
                    }
                    self.emit_return_flight_finished(cx);
                }
            }
            return None;
        }

        // For global-coordinate flight (Wayland LayerShell & Windows), avoid
        // pushing NSH snapshots every frame so `BotLivePillRoot` never rebuilds
        // its DOM mid-arc; GPUI translates `content_layer` and paints the trail
        // at native vsync with zero async lag.
        if !flight.translates_globally {
            self.snapshot.in_flight = true;
            self.snapshot.flight_scale = sample.scale;
            self.snapshot.flight_opacity = sample.opacity;
            self.snapshot.flight_offset_y = sample.local_offset_y;
            self.bridge.push_snapshot(self.snapshot.clone());
        }

        cx.on_next_frame(window, |_this, _window, cx| {
            cx.notify();
        });
        Some((flight, progress, sample))
    }

    /// Updates the live session snapshot or inline error from the owning workbench
    /// (for example once the initial `start_bot_live_copilot` request settles).
    pub fn apply_external_start_result(
        &mut self,
        result: Result<BotLiveCoPilotSnapshot, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(live) => {
                self.snapshot.status_error = None;
                self.snapshot.live = Some(live.clone());
                cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                    live,
                ))));
            }
            Err(err) => {
                self.snapshot.status_error = Some(err);
                self.set_expanded(true, window, cx);
                return;
            }
        }
        self.push_snapshot(cx);
    }

    fn push_snapshot(&mut self, cx: &mut Context<Self>) {
        self.snapshot.dark_mode = cx.theme().is_dark();
        self.snapshot.locale = BotSpaceLocale::from_shared(crate::locale::shared_locale());
        self.bridge.push_snapshot(self.snapshot.clone());
        cx.notify();
    }

    fn custom_drag_enabled(&self) -> bool {
        self.canvas_overlay_mode || cfg!(target_os = "windows")
    }

    fn effective_canvas_origin(&mut self, window: &Window) -> (f32, f32) {
        let vp_w: f32 = window.viewport_size().width.into();
        let vp_h: f32 = window.viewport_size().height.into();
        if vp_w <= 1.0 || vp_h <= 1.0 {
            // Wait for the compositor's initial `configure` dimensions before
            // caching `canvas_origin` (critical for portrait/ultrawide monitors).
            return (0.0, 12.0);
        }

        let ui_scale = self.ui_scale();
        let box_w = PILL_EXPANDED_WIDTH_PX * ui_scale;
        let box_h = PILL_EXPANDED_HEIGHT_PX * ui_scale;
        let (raw_x, raw_y) = *self
            .canvas_origin
            .get_or_insert_with(|| (((vp_w - box_w) * 0.5).max(0.0), 12.0));

        if self.flight.is_some() {
            return (raw_x, raw_y);
        }

        // When expanded or showing floating subtitles near the bottom or edges
        // of the display, keep the companion content comfortably inside the viewport.
        let subtitles_visible = self.has_visible_subtitles();
        let eff_x = if self.snapshot.expanded {
            raw_x.clamp(0.0, (vp_w - box_w).max(0.0))
        } else {
            raw_x
        };
        let eff_y = if self.snapshot.expanded {
            raw_y.clamp(0.0, (vp_h - box_h).max(0.0))
        } else if self.snapshot.dragging {
            raw_y.clamp(0.0, (vp_h - PILL_COLLAPSED_HEIGHT_PX * ui_scale).max(0.0))
        } else if self.snapshot.hovered {
            let min_h = if subtitles_visible {
                PILL_SUBTITLE_HOVER_HEIGHT_PX * ui_scale
            } else {
                PILL_HOVER_HEIGHT_PX * ui_scale
            };
            raw_y.clamp(0.0, (vp_h - min_h).max(0.0))
        } else {
            let min_h = if subtitles_visible {
                PILL_SUBTITLE_COLLAPSED_HEIGHT_PX * ui_scale
            } else {
                PILL_COLLAPSED_HEIGHT_PX * ui_scale
            };
            raw_y.clamp(0.0, (vp_h - min_h).max(0.0))
        };
        (eff_x, eff_y)
    }

    fn sync_window_size(&mut self, window: &mut Window, cx: &gpui::App) {
        let subtitles_visible = self.has_visible_subtitles();
        let ui_scale = self.ui_scale();
        if self.fixed_region_mode {
            // Keep the surface fixed (full-screen LayerShell canvas on Linux
            // Wayland, scaled expanded popup on Windows) and shape only its
            // active input/clip region so hovering, dragging, docking, or
            // expanding never triggers surface resize / swapchain flashes.
            if !self.canvas_overlay_mode {
                let target_w = PILL_EXPANDED_WIDTH_PX * ui_scale;
                let target_h = PILL_EXPANDED_HEIGHT_PX * ui_scale;
                let size_key = (target_w.round() as u32, target_h.round() as u32);
                if self.applied_window_size != Some(size_key) {
                    self.applied_window_size = Some(size_key);
                    #[cfg(target_os = "windows")]
                    {
                        let scale = window.scale_factor().max(1.0);
                        crate::bot_live_overlay::windows_resize_frameless_window_async(
                            window,
                            (target_w * scale).round() as i32,
                            (target_h * scale).round() as i32,
                            cx,
                        );
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        let _ = cx;
                    }
                }
            }

            let stage: u8 = if self.snapshot.expanded {
                2
            } else if self.snapshot.hovered {
                1
            } else {
                0
            };
            let dock_tag: u8 = match self.snapshot.docked_edge {
                BotLiveDockEdge::None => 0,
                BotLiveDockEdge::Left => 1,
                BotLiveDockEdge::Right => 2,
                BotLiveDockEdge::Top => 3,
            };
            let in_flight = self.is_in_flight();
            let (ox, oy) = if self.canvas_overlay_mode && !in_flight {
                self.effective_canvas_origin(window)
            } else {
                (0.0, 0.0)
            };
            let container_w_logical = if self.canvas_overlay_mode {
                PILL_EXPANDED_WIDTH_PX * ui_scale
            } else {
                let vp_w: f32 = window.viewport_size().width.into();
                if vp_w > 1.0 {
                    vp_w
                } else {
                    PILL_EXPANDED_WIDTH_PX * ui_scale
                }
            };
            let key = if self.canvas_overlay_mode && in_flight {
                PillRegionKey {
                    origin_x: 0,
                    origin_y: 0,
                    viewport_w: 0,
                    stage: 0,
                    dock_tag: 0,
                    dragging: false,
                    in_flight: true,
                    subtitles_visible: false,
                    scale_bits: window.scale_factor().to_bits(),
                    ui_scale_bits: ui_scale.to_bits(),
                }
            } else {
                PillRegionKey {
                    origin_x: ox.round() as i32,
                    origin_y: oy.round() as i32,
                    viewport_w: container_w_logical.round() as i32,
                    stage,
                    dock_tag,
                    dragging: self.snapshot.dragging,
                    in_flight,
                    subtitles_visible,
                    scale_bits: window.scale_factor().to_bits(),
                    ui_scale_bits: ui_scale.to_bits(),
                }
            };
            if self.applied_region_key == Some(key) {
                return;
            }
            self.applied_region_key = Some(key);

            let region = if self.canvas_overlay_mode && in_flight {
                // Keep the full-screen LayerShell canvas completely click-through
                // during the ~300 ms takeoff/return flight and avoid updating
                // `wl_surface::set_input_region` every frame.
                Some((0.0, 0.0, 0.0, 0.0))
            } else if self.canvas_overlay_mode && self.snapshot.dragging {
                // Capture the full display while dragging on Wayland so fast
                // cursor movement never leaves the surface input region.
                None
            } else if self.canvas_overlay_mode {
                // On Wayland, `wl_surface::set_input_region` only gates pointer
                // input (never painting), so keeping the active region tightly
                // fitted to the mascot/quick-bar leaves the floating subtitles
                // fully visible and click-through.
                let local = compute_pill_active_region_in(
                    PILL_EXPANDED_WIDTH_PX,
                    self.snapshot.docked_edge,
                    self.snapshot.hovered && !in_flight,
                    self.snapshot.expanded && !in_flight,
                    self.snapshot.dragging,
                );
                let (lx, ly, lw, lh) =
                    local.unwrap_or((0.0, 0.0, PILL_EXPANDED_WIDTH_PX, PILL_EXPANDED_HEIGHT_PX));
                Some((
                    ox + lx * ui_scale,
                    oy + ly * ui_scale,
                    lw * ui_scale,
                    lh * ui_scale,
                ))
            } else {
                resolve_fixed_window_active_region(
                    container_w_logical,
                    ui_scale,
                    self.snapshot.docked_edge,
                    self.snapshot.hovered,
                    self.snapshot.expanded,
                    self.snapshot.dragging,
                    in_flight,
                    subtitles_visible,
                )
            };
            crate::bot_live_overlay::set_floating_window_active_region(window, region);
            return;
        }

        let (base_w, base_h) = if self.snapshot.expanded {
            (PILL_EXPANDED_WIDTH_PX, PILL_EXPANDED_HEIGHT_PX)
        } else if self.snapshot.hovered {
            if subtitles_visible {
                (PILL_EXPANDED_WIDTH_PX, PILL_SUBTITLE_HOVER_HEIGHT_PX)
            } else {
                (PILL_HOVER_WIDTH_PX, PILL_HOVER_HEIGHT_PX)
            }
        } else if subtitles_visible {
            (PILL_EXPANDED_WIDTH_PX, PILL_SUBTITLE_COLLAPSED_HEIGHT_PX)
        } else {
            (PILL_COLLAPSED_WIDTH_PX, PILL_COLLAPSED_HEIGHT_PX)
        };
        let target_w = base_w * ui_scale;
        let target_h = base_h * ui_scale;
        let size_key = (target_w.round() as u32, target_h.round() as u32);
        if self.applied_window_size == Some(size_key) {
            return;
        }
        self.applied_window_size = Some(size_key);
        window.resize(size(px(target_w), px(target_h)));
    }

    fn companion_layout_metrics(&mut self, window: &Window) -> (f32, f32, f32) {
        let ui_scale = self.ui_scale();
        if self.canvas_overlay_mode {
            let (ox, oy) = self.effective_canvas_origin(window);
            (ox, oy, PILL_EXPANDED_WIDTH_PX * ui_scale)
        } else {
            let viewport_w: f32 = window.viewport_size().width.into();
            let fallback_w = if self.fixed_region_mode || self.snapshot.expanded {
                PILL_EXPANDED_WIDTH_PX * ui_scale
            } else {
                PILL_COLLAPSED_WIDTH_PX * ui_scale
            };
            let w = if viewport_w > 1.0 {
                viewport_w
            } else {
                fallback_w
            };
            (0.0, 0.0, w)
        }
    }

    fn try_begin_drag_mouse_down(&mut self, event: &MouseDownEvent, window: &Window) -> bool {
        if !self.custom_drag_enabled() || self.is_in_flight() {
            return false;
        }
        let ui_scale = self.ui_scale();
        let (origin_x, origin_y, container_w) = self.companion_layout_metrics(window);
        let local_x = (f32::from(event.position.x) - origin_x) / ui_scale;
        let local_y = (f32::from(event.position.y) - origin_y) / ui_scale;
        if !is_in_pill_drag_zone(
            local_x,
            local_y,
            container_w / ui_scale,
            self.snapshot.docked_edge,
            self.snapshot.hovered,
            self.snapshot.expanded,
            self.snapshot.dragging,
        ) {
            return false;
        }

        if self.canvas_overlay_mode {
            let cursor = (f32::from(event.position.x), f32::from(event.position.y));
            self.drag_state = Some(PillDragState {
                start_cursor: cursor,
                start_origin: (origin_x, origin_y),
                moved: false,
                started_from_edge: self.snapshot.docked_edge,
            });
            true
        } else {
            #[cfg(target_os = "windows")]
            {
                if let Some((wx, wy)) = crate::bot_live_overlay::windows_window_pos(window) {
                    let scale = window.scale_factor().max(1.0);
                    let (cx_px, cy_px) = crate::bot_live_overlay::windows_cursor_screen_pos()
                        .unwrap_or_else(|| {
                            (
                                wx + (f32::from(event.position.x) * scale).round() as i32,
                                wy + (f32::from(event.position.y) * scale).round() as i32,
                            )
                        });
                    self.drag_state = Some(PillDragState {
                        start_cursor: (cx_px as f32, cy_px as f32),
                        start_origin: (wx as f32, wy as f32),
                        moved: false,
                        started_from_edge: self.snapshot.docked_edge,
                    });
                    true
                } else {
                    false
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                false
            }
        }
    }

    fn handle_drag_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag_state.is_none() {
            return;
        }
        // Recover cleanly if `MouseUp` was lost (e.g. remote desktop focus handoff
        // or OS capture interruption) so the companion never sticks in drag mode.
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_drag(window, cx);
            return;
        }
        let Some(mut drag) = self.drag_state else {
            return;
        };

        let ui_scale = self.ui_scale();
        if self.canvas_overlay_mode {
            let cur_x = f32::from(event.position.x);
            let cur_y = f32::from(event.position.y);
            let dx = cur_x - drag.start_cursor.0;
            let dy = cur_y - drag.start_cursor.1;
            let dist = (dx * dx + dy * dy).sqrt();
            if !drag.moved && dist < PILL_DRAG_THRESHOLD_PX {
                return;
            }

            let vp_w: f32 = window.viewport_size().width.into();
            let vp_h: f32 = window.viewport_size().height.into();
            let w = if vp_w > 1.0 { vp_w } else { 1920.0 };
            let h = if vp_h > 1.0 { vp_h } else { 1080.0 };
            let box_w = PILL_EXPANDED_WIDTH_PX * ui_scale;
            let mascot_w = PILL_MASCOT_DRAG_WIDTH_PX * ui_scale;
            let mascot_top_pad = PILL_MASCOT_TOP_PAD_PX * ui_scale;
            let collapsed_h = PILL_COLLAPSED_HEIGHT_PX * ui_scale;

            if !drag.moved {
                drag.moved = true;
                self.hover_leave_task = None;
                self.snapshot.dragging = true;
                self.snapshot.hovered = false;
                self.snapshot.expanded = false;
                if drag.started_from_edge != BotLiveDockEdge::None {
                    // Center the floating 68 px mascot directly under the cursor on undock.
                    self.snapshot.docked_edge = BotLiveDockEdge::None;
                    drag.start_cursor = (cur_x, cur_y);
                    drag.start_origin = (
                        cur_x - box_w * 0.5,
                        (cur_y - mascot_top_pad - 34.0 * ui_scale).max(0.0),
                    );
                }
            }

            let mascot_half_pad = (box_w - mascot_w) * 0.5;
            let min_x = -mascot_half_pad;
            let max_x = (w - box_w + mascot_half_pad).max(min_x);
            let max_y = (h - collapsed_h).max(0.0);
            let next_x = (drag.start_origin.0 + (cur_x - drag.start_cursor.0)).clamp(min_x, max_x);
            let next_y = (drag.start_origin.1 + (cur_y - drag.start_cursor.1)).clamp(0.0, max_y);

            self.canvas_origin = Some((next_x, next_y));
            self.drag_state = Some(drag);
            self.sync_window_size(window, cx);
            self.push_snapshot(cx);
        } else {
            #[cfg(target_os = "windows")]
            {
                let scale = window.scale_factor().max(1.0);
                let cursor_opt =
                    crate::bot_live_overlay::windows_cursor_screen_pos().or_else(|| {
                        crate::bot_live_overlay::windows_window_pos(window).map(|(wx, wy)| {
                            (
                                wx + (f32::from(event.position.x) * scale).round() as i32,
                                wy + (f32::from(event.position.y) * scale).round() as i32,
                            )
                        })
                    });
                if let Some((cx_px, cy_px)) = cursor_opt {
                    let cur_x = cx_px as f32;
                    let cur_y = cy_px as f32;
                    let dx = cur_x - drag.start_cursor.0;
                    let dy = cur_y - drag.start_cursor.1;
                    let dist_logical = (dx * dx + dy * dy).sqrt() / scale;
                    if !drag.moved && dist_logical < PILL_DRAG_THRESHOLD_PX {
                        return;
                    }

                    if !drag.moved {
                        drag.moved = true;
                        self.hover_leave_task = None;
                        self.snapshot.dragging = true;
                        self.snapshot.hovered = false;
                        self.snapshot.expanded = false;
                        if drag.started_from_edge != BotLiveDockEdge::None {
                            self.snapshot.docked_edge = BotLiveDockEdge::None;
                            drag.start_cursor = (cur_x, cur_y);
                            drag.start_origin = (
                                cur_x - PILL_EXPANDED_WIDTH_PX * ui_scale * 0.5 * scale,
                                cur_y - (PILL_MASCOT_TOP_PAD_PX + 34.0) * ui_scale * scale,
                            );
                        }
                        self.sync_window_size(window, cx);
                        self.push_snapshot(cx);
                    }

                    let next_x =
                        (drag.start_origin.0 + (cur_x - drag.start_cursor.0)).round() as i32;
                    let next_y =
                        (drag.start_origin.1 + (cur_y - drag.start_cursor.1)).round() as i32;
                    crate::bot_live_overlay::windows_move_window(window, next_x, next_y);
                    self.drag_state = Some(drag);
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = ui_scale;
            }
        }
    }

    fn handle_drag_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_drag(window, cx);
    }

    fn finish_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag_state.take() else {
            return;
        };

        if !drag.moved {
            // Short click without drag toggles Stage 2 quick bar (essential for
            // docked edge peeking tabs and touch/trackpad accessibility).
            self.toggle_hover_bar(window, cx);
            return;
        }

        self.snapshot.dragging = false;
        self.mascot_hovered = false;
        self.content_hovered = false;
        self.snapshot.hovered = false;
        self.snapshot.expanded = false;
        let ui_scale = self.ui_scale();

        if self.canvas_overlay_mode {
            let vp_w: f32 = window.viewport_size().width.into();
            let vp_h: f32 = window.viewport_size().height.into();
            let w = if vp_w > 1.0 { vp_w } else { 1920.0 };
            let h = if vp_h > 1.0 { vp_h } else { 1080.0 };
            let box_w = PILL_EXPANDED_WIDTH_PX * ui_scale;
            let collapsed_w = PILL_COLLAPSED_WIDTH_PX * ui_scale;
            let collapsed_h = PILL_COLLAPSED_HEIGHT_PX * ui_scale;
            let mascot_w = PILL_MASCOT_DRAG_WIDTH_PX * ui_scale;
            let mascot_top_pad = PILL_MASCOT_TOP_PAD_PX * ui_scale;
            let (ox, oy) = self.effective_canvas_origin(window);
            let mascot_left = ox + (box_w - mascot_w) * 0.5;
            let mascot_top = oy + mascot_top_pad;
            let snapped = resolve_dock_edge_snap(
                mascot_left,
                mascot_top,
                mascot_w,
                0.0,
                0.0,
                w,
                PILL_EDGE_SNAP_THRESHOLD_PX,
            );
            self.snapshot.docked_edge = snapped;
            let final_origin = match snapped {
                BotLiveDockEdge::Left => (0.0, oy.clamp(0.0, (h - 68.0 * ui_scale).max(0.0))),
                BotLiveDockEdge::Right => (
                    (w - box_w).max(0.0),
                    oy.clamp(0.0, (h - 68.0 * ui_scale).max(0.0)),
                ),
                BotLiveDockEdge::Top => (ox.clamp(0.0, (w - box_w).max(0.0)), 0.0),
                BotLiveDockEdge::None => (
                    ox.clamp(
                        -((box_w - collapsed_w) * 0.5),
                        (w - box_w + (box_w - collapsed_w) * 0.5).max(0.0),
                    ),
                    oy.clamp(0.0, (h - collapsed_h).max(0.0)),
                ),
            };
            self.canvas_origin = Some(final_origin);
        } else {
            #[cfg(target_os = "windows")]
            if let Some(area) = crate::bot_live_overlay::windows_window_pos_and_work_area(window) {
                let wx = area.win_left;
                let wy = area.win_top;
                let work_l = area.work_left;
                let work_t = area.work_top;
                let work_r = area.work_right;
                let work_b = area.work_bottom;
                let scale = window.scale_factor().max(1.0);
                let win_w = area.win_width as f32;
                let mascot_w = PILL_MASCOT_DRAG_WIDTH_PX * ui_scale * scale;
                let mascot_left = wx as f32 + (win_w - mascot_w) * 0.5;
                let mascot_top = wy as f32 + PILL_MASCOT_TOP_PAD_PX * ui_scale * scale;
                let snapped = resolve_dock_edge_snap(
                    mascot_left,
                    mascot_top,
                    mascot_w,
                    work_l as f32,
                    work_t as f32,
                    work_r as f32,
                    PILL_EDGE_SNAP_THRESHOLD_PX * scale,
                );
                self.snapshot.docked_edge = snapped;
                let max_y_dock = ((work_b as f32) - 68.0 * ui_scale * scale).max(work_t as f32);
                let max_y_float = ((work_b as f32) - PILL_COLLAPSED_HEIGHT_PX * ui_scale * scale)
                    .max(work_t as f32);
                let (final_x, final_y) = match snapped {
                    BotLiveDockEdge::Left => {
                        (work_l, (wy as f32).clamp(work_t as f32, max_y_dock) as i32)
                    }
                    BotLiveDockEdge::Right => (
                        (work_r as f32 - win_w).round() as i32,
                        (wy as f32).clamp(work_t as f32, max_y_dock) as i32,
                    ),
                    BotLiveDockEdge::Top => {
                        let clamped_x = (wx as f32)
                            .clamp(work_l as f32, ((work_r as f32) - win_w).max(work_l as f32))
                            .round() as i32;
                        (clamped_x, work_t)
                    }
                    BotLiveDockEdge::None => {
                        let wing =
                            (win_w - PILL_COLLAPSED_WIDTH_PX * ui_scale * scale).max(0.0) * 0.5;
                        let min_x = work_l as f32 - wing;
                        let max_x = ((work_r as f32) - win_w + wing).max(min_x);
                        (
                            (wx as f32).clamp(min_x, max_x).round() as i32,
                            (wy as f32).clamp(work_t as f32, max_y_float).round() as i32,
                        )
                    }
                };
                crate::bot_live_overlay::windows_move_window(window, final_x, final_y);
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = ui_scale;
            }
        }
        self.sync_window_size(window, cx);
        self.push_snapshot(cx);
    }

    fn set_expanded(&mut self, expanded: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.snapshot.expanded = expanded;
        if expanded {
            self.hover_leave_task = None;
            self.snapshot.hovered = true;
        } else if !self.mascot_hovered && !self.content_hovered {
            self.snapshot.hovered = false;
        }
        self.sync_window_size(window, cx);
        self.push_snapshot(cx);
    }

    fn reconcile_hover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.dragging {
            self.hover_leave_task = None;
            return;
        }
        if self.mascot_hovered || self.content_hovered {
            self.hover_leave_task = None;
            if !self.snapshot.hovered {
                self.snapshot.hovered = true;
                self.sync_window_size(window, cx);
                self.push_snapshot(cx);
            }
            return;
        }

        if self.snapshot.expanded || !self.snapshot.hovered {
            self.hover_leave_task = None;
            return;
        }

        let grace_ms = if self.snapshot.docked_edge != BotLiveDockEdge::None {
            320
        } else {
            HOVER_COLLAPSE_GRACE_MS
        };
        self.hover_leave_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(grace_ms))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.hover_leave_task = None;
                if !this.mascot_hovered
                    && !this.content_hovered
                    && !this.snapshot.expanded
                    && this.snapshot.hovered
                {
                    this.snapshot.hovered = false;
                    this.sync_window_size(window, cx);
                    this.push_snapshot(cx);
                }
            });
        }));
    }

    fn handle_mascot_hover(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_in_flight() {
            return;
        }
        self.mascot_hovered = *hovered;
        self.reconcile_hover(window, cx);
    }

    fn toggle_hover_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hover_leave_task = None;
        if self.snapshot.expanded {
            self.set_expanded(false, window, cx);
            return;
        }
        self.snapshot.hovered = !self.snapshot.hovered;
        self.sync_window_size(window, cx);
        self.push_snapshot(cx);
    }

    fn reconcile_live_snapshot(&mut self, fresh: BotLiveCoPilotSnapshot, cx: &mut Context<Self>) {
        if fresh.bot_id != self.snapshot.bot_id {
            return;
        }
        let is_newer = self
            .snapshot
            .live
            .as_ref()
            .is_none_or(|cur| cur.session_id != fresh.session_id || fresh.seq >= cur.seq);
        if !is_newer {
            return;
        }
        if !fresh.stt_model_downloading && self.stt_download_error_active {
            self.snapshot.status_error = None;
            self.stt_download_error_active = false;
        }
        self.snapshot.live = Some(fresh.clone());
        cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
            fresh,
        ))));
        self.push_snapshot(cx);
    }

    fn apply_live_event(&mut self, event: BotLiveCoPilotEvent, cx: &mut Context<Self>) {
        if event.bot_id != self.snapshot.bot_id {
            return;
        }
        match event.kind {
            BotLiveCoPilotEventKind::PhaseChanged {
                phase,
                expression_hint,
                scene_generation,
            } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.phase = phase;
                    live.expression_hint = expression_hint;
                    live.scene_generation = scene_generation;
                    if matches!(
                        phase,
                        BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
                    ) {
                        live.speaking = false;
                    }
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::TranscriptDelta {
                role,
                text,
                is_final,
            } => {
                self.snapshot.push_transcript(role, text, is_final);
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    if matches!(role, BotLiveTranscriptRole::Bot) {
                        live.speaking = !is_final;
                    }
                }
            }
            BotLiveCoPilotEventKind::PointerAnchorUpdated { context } => {
                let gaze =
                    vibex_bot_ui::live_pill::pointer_to_gaze(context.point, (1920.0, 1080.0));
                self.snapshot.pointer_gaze = Some((gaze.x, gaze.y));
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.latest_pointer = Some(context);
                }
            }
            BotLiveCoPilotEventKind::CircleModifierChanged { .. }
            | BotLiveCoPilotEventKind::CircleDragPreview { .. } => {}
            BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.overlay_shapes = shapes;
                }
            }
            BotLiveCoPilotEventKind::ConfirmRequested { request } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.pending_confirm = Some(request);
                    live.phase = BotLiveCoPilotPhase::AwaitingConfirm;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::ConfirmResolved { .. } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.pending_confirm = None;
                }
            }
            BotLiveCoPilotEventKind::WorkerStatusLinked {
                worker_session_id,
                summary,
            } => {
                if let Some(live) = self.snapshot.live.as_mut()
                    && !live.linked_worker_sessions.contains(&worker_session_id)
                {
                    live.linked_worker_sessions.push(worker_session_id);
                }
                self.snapshot
                    .push_transcript(BotLiveTranscriptRole::System, summary, true);
            }
            BotLiveCoPilotEventKind::CapabilitiesDegraded {
                reason,
                capabilities,
            } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.capabilities = capabilities;
                }
                self.snapshot
                    .push_transcript(BotLiveTranscriptRole::System, reason, true);
            }
            BotLiveCoPilotEventKind::CaptureScopeChanged { capture_scope } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.capture_scope = capture_scope;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::DemoRecordingUpdated { recording } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.demo_recording = recording;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::SttModelDownloadStateChanged {
                downloading,
                percent,
                error,
            } => {
                if let Some(live) = self.snapshot.live.as_ref()
                    && event.seq < live.seq
                {
                    return;
                }
                let mut emit_snap = None;
                if let Some(live) = self.snapshot.live.as_mut() {
                    let toggled = live.stt_model_downloading != downloading;
                    live.seq = event.seq;
                    live.stt_model_downloading = downloading;
                    live.stt_download_percent = percent;
                    if toggled {
                        emit_snap = Some(live.clone());
                    }
                }
                if downloading {
                    if self.stt_download_error_active {
                        self.snapshot.status_error = None;
                        self.stt_download_error_active = false;
                    }
                } else if let Some(err) = error {
                    self.snapshot.status_error = Some(err);
                    self.stt_download_error_active = true;
                } else if self.stt_download_error_active {
                    self.snapshot.status_error = None;
                    self.stt_download_error_active = false;
                }
                if let Some(live) = emit_snap {
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live,
                    ))));
                }
            }
            BotLiveCoPilotEventKind::SessionEnded { .. } => {
                if !self.close_requested {
                    self.close_requested = true;
                    self.snapshot.live = None;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(None));
                    cx.emit(BotLivePillSurfaceEvent::CloseRequested(
                        self.snapshot.bot_id.clone(),
                    ));
                }
            }
        }
        self.push_snapshot(cx);
    }

    fn handle_pill_command(
        &mut self,
        cmd: BotLivePillCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            BotLivePillCommand::SetExpanded(expanded) => {
                if !self.is_in_flight() {
                    self.set_expanded(expanded, window, cx);
                }
            }
            BotLivePillCommand::ToggleSubtitles(show) => {
                if !self.is_in_flight() {
                    self.set_show_subtitles(show, window, cx);
                }
            }
            BotLivePillCommand::SetHovered(hovered) => {
                if !self.is_in_flight() {
                    self.content_hovered = hovered;
                    self.reconcile_hover(window, cx);
                }
            }
            BotLivePillCommand::ToggleHoverBar => {
                if !self.is_in_flight() {
                    self.toggle_hover_bar(window, cx);
                }
            }
            BotLivePillCommand::CloseWindow => {
                cx.emit(BotLivePillSurfaceEvent::Closed);
            }
            BotLivePillCommand::OpenWorkerSession(sid) => {
                cx.emit(BotLivePillSurfaceEvent::OpenWorkerSession(sid));
            }
            BotLivePillCommand::ToggleMute(muted) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().set_bot_live_muted(muted).await }),
                );
            }
            BotLivePillCommand::SetMode(mode) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().set_bot_live_mode(mode).await }),
                );
            }
            BotLivePillCommand::SetCaptureScope(scope) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(
                        async move { backend.bot().set_bot_live_capture_scope(scope).await },
                    ),
                );
            }
            BotLivePillCommand::ReplayDemo => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().replay_bot_live_demo().await }),
                );
            }
            BotLivePillCommand::SaveDemoToMemory => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().save_bot_live_demo(None).await }),
                );
            }
            BotLivePillCommand::ClearDemo => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().clear_bot_live_demo().await }),
                );
            }
            BotLivePillCommand::Pause => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().pause_bot_live_copilot().await }),
                );
            }
            BotLivePillCommand::Resume => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().resume_bot_live_copilot().await }),
                );
            }
            BotLivePillCommand::HardStop => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move {
                        backend
                            .bot()
                            .hard_stop_bot_live_copilot(Some("pill_hard_stop".to_string()))
                            .await
                    }),
                );
            }
            BotLivePillCommand::EndCoPilot => {
                let backend = self.backend.clone();
                self.tokio.spawn(async move {
                    let _ = backend
                        .bot()
                        .stop_bot_live_copilot(Some("owner_closed".to_string()))
                        .await;
                });
                if !self.close_requested {
                    self.close_requested = true;
                    self.snapshot.live = None;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(None));
                    cx.emit(BotLivePillSurfaceEvent::CloseRequested(
                        self.snapshot.bot_id.clone(),
                    ));
                }
            }
            BotLivePillCommand::SendText(text) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                let join = tokio.spawn(async move { backend.bot().send_bot_live_text(text).await });
                self.action_task = Some(cx.spawn(async move |this, cx| {
                    if let Ok(Err(err)) = join.await {
                        let _ = this.update(cx, |this, cx| {
                            this.snapshot.status_error = Some(err.message);
                            this.push_snapshot(cx);
                        });
                    }
                }));
            }
            BotLivePillCommand::ResolveConfirm {
                request_id,
                approved,
            } => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                let join = tokio.spawn(async move {
                    backend
                        .bot()
                        .resolve_bot_live_confirm(
                            request_id,
                            approved,
                            BotLiveConfirmSource::PhysicalClick,
                        )
                        .await
                });
                self.action_task = Some(cx.spawn(async move |this, cx| {
                    if let Ok(Err(err)) = join.await {
                        let _ = this.update(cx, |this, cx| {
                            this.snapshot.status_error = Some(err.message);
                            this.push_snapshot(cx);
                        });
                    }
                }));
            }
        }
    }

    fn run_snapshot_command(
        &mut self,
        cx: &mut Context<Self>,
        join: tokio::task::JoinHandle<vibex_backend::BackendResult<BotLiveCoPilotSnapshot>>,
    ) {
        self.action_task = Some(cx.spawn(async move |this, cx| match join.await {
            Ok(Ok(live)) => {
                let _ = this.update(cx, |this, cx| {
                    this.snapshot.status_error = None;
                    this.snapshot.live = Some(live.clone());
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live,
                    ))));
                    this.push_snapshot(cx);
                });
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.snapshot.status_error = Some(err.message);
                    this.push_snapshot(cx);
                });
            }
            Err(_) => {}
        }));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key.eq_ignore_ascii_case("escape") {
            let now = Instant::now();
            if let Some(prev) = self.last_escape_at
                && now.duration_since(prev).as_millis() <= DOUBLE_ESC_WINDOW_MS
            {
                self.last_escape_at = None;
                self.handle_pill_command(BotLivePillCommand::HardStop, window, cx);
                return;
            }
            self.last_escape_at = Some(now);
            if self.snapshot.expanded {
                self.set_expanded(false, window, cx);
            } else if self.snapshot.hovered {
                self.hover_leave_task = None;
                self.snapshot.hovered = false;
                self.sync_window_size(window, cx);
                self.push_snapshot(cx);
            }
            return;
        }
        let primary_mod = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
        if primary_mod && event.keystroke.modifiers.shift {
            if event.keystroke.key.eq_ignore_ascii_case("m")
                && let Some(live) = self.snapshot.live.as_ref()
                && !live.stt_model_downloading
            {
                let next_muted = !live.muted;
                self.handle_pill_command(BotLivePillCommand::ToggleMute(next_muted), window, cx);
            } else if event.keystroke.key.eq_ignore_ascii_case("l") {
                self.handle_pill_command(BotLivePillCommand::EndCoPilot, window, cx);
            }
        }
    }
}

impl Render for BotLivePillSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reduced_motion = crate::motion::reduced_motion(cx);
        if self.nsh_env.sync(&self.nsh_view, reduced_motion, cx) {
            self.snapshot.appearance.reduced_motion = reduced_motion;
            self.push_snapshot(cx);
        }

        let active_flight = self.step_flight(window, cx);
        self.sync_window_size(window, cx);

        // Wait until LayerShell configure delivers real viewport dimensions
        // before showing the flying mascot so it never flashes at `(0, 12)`.
        if self.canvas_overlay_mode && self.pending_takeoff_anchor.is_some() {
            return div()
                .id("bot-live-pill-window")
                .relative()
                .size_full()
                .track_focus(&self.focus_handle);
        }

        let ui_scale = self.ui_scale();
        let (origin_x, origin_y, container_w) = self.companion_layout_metrics(window);

        let (handle_x_nsh, handle_y_nsh, handle_w_nsh, handle_h_nsh) = compute_mascot_drag_rect(
            container_w / ui_scale,
            self.snapshot.docked_edge,
            self.snapshot.hovered,
            self.snapshot.expanded,
            self.snapshot.dragging,
        );
        let handle_x = handle_x_nsh * ui_scale;
        let handle_y = handle_y_nsh * ui_scale;
        let handle_w = handle_w_nsh * ui_scale;
        let handle_h = handle_h_nsh * ui_scale;
        let use_custom_drag = self.custom_drag_enabled();

        let trail_accent = cx.theme().primary;
        let flight_trail_layer = if self.canvas_overlay_mode
            && !reduced_motion
            && let Some((flight, progress, sample)) = active_flight
        {
            Some(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _cx| {
                        let ctrl = flight_bezier_control(
                            flight.kind,
                            flight.start_origin,
                            flight.end_origin,
                        );
                        let env = (std::f32::consts::PI * progress).sin().clamp(0.0, 1.0);
                        let mascot_cx_offset = PILL_EXPANDED_WIDTH_PX * ui_scale * 0.5;
                        let mascot_cy_offset = (PILL_MASCOT_TOP_PAD_PX + 34.0) * ui_scale;

                        // 1. Subtle trailing glow halos along the Bézier wake.
                        const TRAIL_STEPS: [(f32, f32, f32); 3] = [
                            (0.055, 29.0, 0.16),
                            (0.115, 21.0, 0.10),
                            (0.180, 14.0, 0.055),
                        ];
                        for (lag, radius, base_alpha) in TRAIL_STEPS {
                            let u_trail = sample.eased_u - lag;
                            if u_trail <= 0.0 {
                                continue;
                            }
                            let pos = eval_quad_bezier(
                                flight.start_origin,
                                ctrl,
                                flight.end_origin,
                                u_trail,
                            );
                            let cx_pt = pos.0 + mascot_cx_offset;
                            let cy_pt = pos.1 + mascot_cy_offset;
                            let halo_bounds = Bounds::new(
                                point(px(cx_pt - radius), px(cy_pt - radius)),
                                size(px(radius * 2.0), px(radius * 2.0)),
                            );
                            window.paint_quad(
                                fill(
                                    halo_bounds,
                                    Hsla {
                                        a: base_alpha * env,
                                        ..trail_accent
                                    },
                                )
                                .corner_radii(px(radius)),
                            );
                        }

                        // 2. Gentle dock ring at the Bot chat header avatar slot
                        //    (expanding softly on takeoff, settling in on return).
                        let (dock_origin, ring_radius, ring_alpha) = match flight.kind {
                            BotLiveFlightKind::Takeoff if progress < 0.48 => {
                                let k = (progress / 0.48).clamp(0.0, 1.0);
                                (
                                    flight.start_origin,
                                    lerp(34.0, 50.0, ease_out_quart(k)),
                                    0.26 * (1.0 - k),
                                )
                            }
                            BotLiveFlightKind::Return if progress > 0.48 => {
                                let k = ((progress - 0.48) / 0.52).clamp(0.0, 1.0);
                                (
                                    flight.end_origin,
                                    lerp(50.0, 34.0, ease_out_quart(k)),
                                    0.26 * (std::f32::consts::PI * k).sin(),
                                )
                            }
                            _ => (flight.start_origin, 0.0, 0.0),
                        };
                        if ring_alpha > 0.005 && ring_radius > 1.0 {
                            let dock_cx = dock_origin.0 + mascot_cx_offset;
                            let dock_cy = dock_origin.1 + mascot_cy_offset;
                            let ring_bounds = Bounds::new(
                                point(px(dock_cx - ring_radius), px(dock_cy - ring_radius)),
                                size(px(ring_radius * 2.0), px(ring_radius * 2.0)),
                            );
                            window.paint_quad(
                                outline(
                                    ring_bounds,
                                    Hsla {
                                        a: ring_alpha,
                                        ..trail_accent
                                    },
                                    gpui::BorderStyle::Solid,
                                )
                                .corner_radii(px(ring_radius)),
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        } else {
            None
        };

        let cached_nsh_view = self
            .nsh_view
            .clone()
            .cached(gpui::StyleRefinement::default().size_full());
        let content_layer = if self.canvas_overlay_mode {
            div()
                .absolute()
                .left(px(origin_x))
                .top(px(origin_y))
                .w(px(PILL_EXPANDED_WIDTH_PX * ui_scale))
                .h(px(PILL_EXPANDED_HEIGHT_PX * ui_scale))
                .child(cached_nsh_view)
        } else {
            div().size_full().child(cached_nsh_view)
        };

        let handle_abs_x = origin_x + handle_x;
        let handle_abs_y = origin_y + handle_y;
        let dragging = self.snapshot.dragging;
        let surface_weak = cx.weak_entity();

        // Register window-level Capture mouse listeners for custom dragging so
        // presses on the Bot mascot, tucked nameplate pill, or docked tab run
        // BEFORE `nsh_view`'s own `window.on_mouse_event` bubble handler (which
        // calls `stop_propagation`), evaluate live surface state (never stale
        // retained closure values), and keep receiving Win32 `SetCapture` moves
        // even outside the window bounds.
        let drag_capture_layer = canvas(
            |_, _, _| (),
            move |_, _, window, _cx| {
                if !use_custom_drag {
                    return;
                }
                let entity_down = surface_weak.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                        return;
                    }
                    let handled = entity_down
                        .update(cx, |this, _cx| {
                            this.try_begin_drag_mouse_down(event, window)
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });

                let entity_move = surface_weak.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let handled = entity_move
                        .update(cx, |this, cx| {
                            if this.drag_state.is_some() {
                                this.handle_drag_mouse_move(event, window, cx);
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });

                let entity_up = surface_weak.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                        return;
                    }
                    let handled = entity_up
                        .update(cx, |this, cx| {
                            if this.drag_state.is_some() {
                                this.handle_drag_mouse_up(event, window, cx);
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        div()
            .id("bot-live-pill-window")
            .relative()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(drag_capture_layer)
            .when_some(flight_trail_layer, |el, trail| el.child(trail))
            .child(content_layer)
            .child(
                // Hover (and macOS/X11 native drag) hitbox aligned strictly to
                // the 3D Bot mascot or edge-docked peeking tab.
                div()
                    .id("bot-live-pill-drag-handle")
                    .absolute()
                    .top(px(handle_abs_y))
                    .left(px(handle_abs_x))
                    .w(px(handle_w))
                    .h(px(handle_h))
                    .when(dragging, |el| el.cursor_grabbing())
                    .when(!dragging, |el| el.cursor_grab())
                    .on_hover(cx.listener(Self::handle_mascot_hover))
                    .when(!use_custom_drag, |el| {
                        el.window_control_area(WindowControlArea::Drag)
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flight_anchor_aligns_mascot_over_chat_stage_center() {
        let anchor = BotLiveFlightAnchor {
            stage_center_x: 720.0,
            stage_avatar_top_y: 56.0,
            main_window_origin: Some((100.0, 40.0)),
            hyprland_placement: None,
            main_window_size: (1200.0, 800.0),
        };
        let (ox, oy) = anchor.resolve_canvas_origin((1920.0, 1080.0));
        // Mascot horizontal center inside the companion box is `ox + PILL_EXPANDED_WIDTH_PX / 2`.
        assert!(((ox + PILL_EXPANDED_WIDTH_PX * 0.5) - 820.0).abs() < 0.01);
        // Mascot top edge inside the companion box is `oy + PILL_MASCOT_TOP_PAD_PX`.
        assert!(((oy + PILL_MASCOT_TOP_PAD_PX) - 96.0).abs() < 0.01);
    }

    #[test]
    fn flight_anchor_prefers_exact_hyprland_layer_placement() {
        let placement = crate::bot_live_overlay::HyprlandWindowPlacement {
            monitor_local_origin: (2.0, 36.0),
            monitor_reserved: (0.0, 34.0, 0.0, 0.0),
            monitor_logical_size: (1920.0, 1080.0),
            layer_relative_origin: Some((2.0, 2.0)),
        };
        let anchor = BotLiveFlightAnchor {
            stage_center_x: 960.0,
            stage_avatar_top_y: 48.0,
            main_window_origin: None,
            hyprland_placement: Some(placement),
            main_window_size: (1916.0, 1042.0),
        };
        let (ox, oy) = anchor.resolve_canvas_origin((1920.0, 1046.0));
        assert!(((ox + PILL_EXPANDED_WIDTH_PX * 0.5) - 962.0).abs() < 0.01);
        assert!(((oy + PILL_MASCOT_TOP_PAD_PX) - 50.0).abs() < 0.01);
    }

    #[test]
    fn flight_anchor_estimates_centered_window_when_origin_unavailable() {
        let anchor = BotLiveFlightAnchor {
            stage_center_x: 600.0,
            stage_avatar_top_y: 48.0,
            main_window_origin: None,
            hyprland_placement: None,
            main_window_size: (1200.0, 800.0),
        };
        let (ox, oy) = anchor.resolve_canvas_origin((1920.0, 1080.0));
        // Centered window origin is ((1920 - 1200) / 2, (1080 - 800) / 2) = (360, 140).
        assert!(((ox + PILL_EXPANDED_WIDTH_PX * 0.5) - 960.0).abs() < 0.01);
        assert!(((oy + PILL_MASCOT_TOP_PAD_PX) - 188.0).abs() < 0.01);
    }

    #[test]
    fn takeoff_and_return_flight_samples_hit_exact_endpoints_and_stay_solid() {
        let start = (820.0, 180.0);
        let top_rest = (784.0, 12.0);

        let t0 = sample_flight(BotLiveFlightKind::Takeoff, start, top_rest, 0.0, true);
        assert_eq!(t0.origin, start);
        assert_eq!(t0.opacity, 1.0);
        assert_eq!(t0.local_offset_y, 0.0);

        let t_mid = sample_flight(BotLiveFlightKind::Takeoff, start, top_rest, 0.5, true);
        assert!(t_mid.origin.1 < (start.1 + top_rest.1) * 0.5);
        assert_eq!(t_mid.opacity, 1.0);

        let t1 = sample_flight(BotLiveFlightKind::Takeoff, start, top_rest, 1.0, true);
        assert_eq!(t1.origin, top_rest);
        assert!((t1.scale - 1.0).abs() < 1e-4);
        assert_eq!(t1.opacity, 1.0);

        let r0 = sample_flight(BotLiveFlightKind::Return, top_rest, start, 0.0, true);
        assert_eq!(r0.origin, top_rest);
        assert_eq!(r0.opacity, 1.0);

        let r_near = sample_flight(BotLiveFlightKind::Return, top_rest, start, 0.9, true);
        assert_eq!(r_near.opacity, 1.0);

        let r1 = sample_flight(BotLiveFlightKind::Return, top_rest, start, 1.0, true);
        assert_eq!(r1.origin, start);
        assert_eq!(r1.opacity, 1.0);

        // Non-global floating fallback smoothly animates vertical local offset.
        let local_takeoff_start = sample_flight(
            BotLiveFlightKind::Takeoff,
            (0.0, 0.0),
            (0.0, 0.0),
            0.0,
            false,
        );
        let local_takeoff_end = sample_flight(
            BotLiveFlightKind::Takeoff,
            (0.0, 0.0),
            (0.0, 0.0),
            1.0,
            false,
        );
        assert_eq!(local_takeoff_start.local_offset_y, FLIGHT_LOCAL_TRAVEL_Y_PX);
        assert_eq!(local_takeoff_start.opacity, 0.0);
        assert_eq!(local_takeoff_end.local_offset_y, 0.0);
        assert_eq!(local_takeoff_end.opacity, 1.0);
    }

    #[test]
    fn undocked_return_start_preserves_docked_edge_mascot_position() {
        let left = undocked_return_start_origin((0.0, 200.0), BotLiveDockEdge::Left);
        assert!(((left.0 + PILL_EXPANDED_WIDTH_PX * 0.5) - 32.0).abs() < 0.01);
        assert_eq!(left.1, 200.0);

        let right = undocked_return_start_origin((1568.0, 200.0), BotLiveDockEdge::Right);
        assert!(
            ((right.0 + PILL_EXPANDED_WIDTH_PX * 0.5) - (1568.0 + PILL_EXPANDED_WIDTH_PX - 32.0))
                .abs()
                < 0.01
        );
    }

    #[test]
    fn fixed_window_active_region_scales_with_ui_scale_and_never_clips_right_edge() {
        for ui_scale in [1.0_f32, 1.25, 1.5] {
            let expected_w = PILL_EXPANDED_WIDTH_PX * ui_scale;
            // Slightly wider container simulates fractional DPI rounding or frame delta.
            for container_w in [expected_w, expected_w + 6.0] {
                for edge in [
                    BotLiveDockEdge::None,
                    BotLiveDockEdge::Left,
                    BotLiveDockEdge::Right,
                    BotLiveDockEdge::Top,
                ] {
                    for hovered in [false, true] {
                        let region = resolve_fixed_window_active_region(
                            container_w,
                            ui_scale,
                            edge,
                            hovered,
                            false,
                            false,
                            false,
                            false,
                        )
                        .expect("non-expanded fixed region");
                        let (hx, hy, hw, hh) = compute_mascot_drag_rect(
                            container_w / ui_scale,
                            edge,
                            hovered,
                            false,
                            false,
                        );
                        assert!(hx * ui_scale >= region.0 - 0.01);
                        assert!((hx + hw) * ui_scale <= region.0 + region.2 + 0.01);
                        assert!(hy * ui_scale >= region.1 - 0.01);
                        assert!((hy + hh) * ui_scale <= region.1 + region.3 + 0.01);
                        if edge == BotLiveDockEdge::Right {
                            assert!(
                                ((region.0 + region.2) - container_w).abs() < 0.01,
                                "right-docked region must flush to container right edge"
                            );
                        }
                    }
                }

                // Floating subtitles expand to full actual container width & scaled height.
                let sub_region = resolve_fixed_window_active_region(
                    container_w,
                    ui_scale,
                    BotLiveDockEdge::None,
                    false,
                    false,
                    false,
                    false,
                    true,
                )
                .expect("subtitles region");
                assert_eq!(sub_region.0, 0.0);
                assert!((sub_region.2 - container_w).abs() < 0.01);
                assert!((sub_region.3 - PILL_SUBTITLE_COLLAPSED_HEIGHT_PX * ui_scale).abs() < 0.01);

                // Expanded drawer removes region clipping entirely.
                assert!(
                    resolve_fixed_window_active_region(
                        container_w,
                        ui_scale,
                        BotLiveDockEdge::None,
                        true,
                        true,
                        false,
                        false,
                        true,
                    )
                    .is_none()
                );
            }
        }
    }

    #[test]
    fn scaled_flight_anchor_aligns_scaled_mascot_over_chat_stage_center() {
        let anchor = BotLiveFlightAnchor {
            stage_center_x: 720.0,
            stage_avatar_top_y: 56.0,
            main_window_origin: Some((100.0, 40.0)),
            hyprland_placement: None,
            main_window_size: (1200.0, 800.0),
        };
        let ui_scale = 1.25;
        let (ox, oy) = anchor.resolve_canvas_origin_scaled((1920.0, 1080.0), ui_scale);
        assert!(((ox + PILL_EXPANDED_WIDTH_PX * ui_scale * 0.5) - 820.0).abs() < 0.01);
        assert!(((oy + PILL_MASCOT_TOP_PAD_PX * ui_scale) - 96.0).abs() < 0.01);
    }
}
