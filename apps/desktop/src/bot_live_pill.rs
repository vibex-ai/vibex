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
    Context, DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window,
    WindowControlArea, canvas, div, prelude::FluentBuilder as _, px, size,
};
use gpui_component::ActiveTheme as _;
use vibex_backend::BackendFacade;
use vibex_bot_ui::{
    BotLiveDockEdge, BotLivePillBridge, BotLivePillCommand, BotLivePillRoot, BotLivePillSnapshot,
    BotSpaceAppearance, BotSpaceLocale, BotSpaceThemePalette, PILL_COLLAPSED_HEIGHT_PX,
    PILL_COLLAPSED_WIDTH_PX, PILL_DRAG_THRESHOLD_PX, PILL_EDGE_SNAP_THRESHOLD_PX,
    PILL_EXPANDED_HEIGHT_PX, PILL_EXPANDED_WIDTH_PX, PILL_HOVER_HEIGHT_PX,
    PILL_MASCOT_DRAG_WIDTH_PX, PILL_MASCOT_TOP_PAD_PX, compute_mascot_drag_rect,
    compute_pill_active_region, is_in_pill_drag_zone, resolve_dock_edge_snap,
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

/// Events emitted by [`BotLivePillSurface`] back to [`crate::app::VibexWorkbench`].
#[derive(Debug, Clone)]
pub enum BotLivePillSurfaceEvent {
    SnapshotUpdated(Option<Box<BotLiveCoPilotSnapshot>>),
    OpenWorkerSession(VibexSessionId),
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
    applied_region_key: Option<(i32, i32, u8, u8, bool, u32)>,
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
        fixed_region_mode: bool,
        canvas_overlay_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::bot_live_overlay::configure_frameless_transparent_window(window);
        crate::bot_live_overlay::exclude_window_from_capture(window);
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
            docked_edge: BotLiveDockEdge::None,
            dragging: false,
            status_error: initial_error,
            pointer_gaze: None,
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
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<BotLiveCoPilotEvent>();
            let pump_handle = event_tokio.spawn(async move {
                let Ok(mut sub) = event_backend.bot().subscribe_bot_live_events() else {
                    return;
                };
                while let Ok(Some(ev)) = sub.next().await {
                    if tx.unbounded_send(ev).is_err() {
                        break;
                    }
                }
            });

            while let Some(ev) = rx.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.apply_live_event(ev, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
            pump_handle.abort();
        });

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
            hover_leave_task: None,
            _command_task: command_task,
            _event_task: event_task,
            action_task: None,
        };
        surface.sync_window_size(window);
        surface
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

        let (raw_x, raw_y) = *self
            .canvas_origin
            .get_or_insert_with(|| (((vp_w - PILL_EXPANDED_WIDTH_PX) * 0.5).max(0.0), 12.0));

        // When expanded near the bottom or edges of the display, keep the More
        // drawer comfortably inside the visible viewport.
        let eff_x = if self.snapshot.expanded {
            raw_x.clamp(0.0, (vp_w - PILL_EXPANDED_WIDTH_PX).max(0.0))
        } else {
            raw_x
        };
        let eff_y = if self.snapshot.expanded {
            raw_y.clamp(0.0, (vp_h - PILL_EXPANDED_HEIGHT_PX).max(0.0))
        } else if self.snapshot.hovered {
            raw_y.clamp(0.0, (vp_h - PILL_HOVER_HEIGHT_PX).max(0.0))
        } else {
            raw_y.clamp(0.0, (vp_h - PILL_COLLAPSED_HEIGHT_PX).max(0.0))
        };
        (eff_x, eff_y)
    }

    fn sync_window_size(&mut self, window: &mut Window) {
        if self.fixed_region_mode {
            // Keep the surface fixed (full-screen LayerShell canvas on Linux
            // Wayland, `352 × 486` popup on Windows) and shape only its active
            // input/clip region so hovering, dragging, docking, or expanding
            // never triggers surface resize / swapchain flashes.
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
            let (ox, oy) = if self.canvas_overlay_mode {
                self.effective_canvas_origin(window)
            } else {
                (0.0, 0.0)
            };
            let key = (
                ox.round() as i32,
                oy.round() as i32,
                stage,
                dock_tag,
                self.snapshot.dragging,
                window.scale_factor().to_bits(),
            );
            if self.applied_region_key == Some(key) {
                return;
            }
            self.applied_region_key = Some(key);

            let region = if self.canvas_overlay_mode && self.snapshot.dragging {
                // Capture the full display while dragging on Wayland so fast
                // cursor movement never leaves the surface input region.
                None
            } else {
                let local = compute_pill_active_region(
                    self.snapshot.docked_edge,
                    self.snapshot.hovered,
                    self.snapshot.expanded,
                    self.snapshot.dragging,
                );
                if self.canvas_overlay_mode {
                    let (lx, ly, lw, lh) = local.unwrap_or((
                        0.0,
                        0.0,
                        PILL_EXPANDED_WIDTH_PX,
                        PILL_EXPANDED_HEIGHT_PX,
                    ));
                    Some((ox + lx, oy + ly, lw, lh))
                } else {
                    local
                }
            };
            crate::bot_live_overlay::set_floating_window_active_region(window, region);
            return;
        }

        let (target_w, target_h) = if self.snapshot.expanded {
            (PILL_EXPANDED_WIDTH_PX, PILL_EXPANDED_HEIGHT_PX)
        } else if self.snapshot.hovered {
            (PILL_COLLAPSED_WIDTH_PX, PILL_HOVER_HEIGHT_PX)
        } else {
            (PILL_COLLAPSED_WIDTH_PX, PILL_COLLAPSED_HEIGHT_PX)
        };
        window.resize(size(px(target_w), px(target_h)));
    }

    fn companion_layout_metrics(&mut self, window: &Window) -> (f32, f32, f32) {
        if self.canvas_overlay_mode {
            let (ox, oy) = self.effective_canvas_origin(window);
            (ox, oy, PILL_EXPANDED_WIDTH_PX)
        } else {
            let viewport_w: f32 = window.viewport_size().width.into();
            let fallback_w = if self.fixed_region_mode || self.snapshot.expanded {
                PILL_EXPANDED_WIDTH_PX
            } else {
                PILL_COLLAPSED_WIDTH_PX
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
        if !self.custom_drag_enabled() {
            return false;
        }
        let (origin_x, origin_y, container_w) = self.companion_layout_metrics(window);
        let local_x = f32::from(event.position.x) - origin_x;
        let local_y = f32::from(event.position.y) - origin_y;
        if !is_in_pill_drag_zone(
            local_x,
            local_y,
            container_w,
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
                        cur_x - PILL_EXPANDED_WIDTH_PX * 0.5,
                        (cur_y - PILL_MASCOT_TOP_PAD_PX - 34.0).max(0.0),
                    );
                }
            }

            let mascot_half_pad = (PILL_EXPANDED_WIDTH_PX - PILL_MASCOT_DRAG_WIDTH_PX) * 0.5;
            let min_x = -mascot_half_pad;
            let max_x = (w - PILL_EXPANDED_WIDTH_PX + mascot_half_pad).max(min_x);
            let max_y = (h - PILL_COLLAPSED_HEIGHT_PX).max(0.0);
            let next_x = (drag.start_origin.0 + (cur_x - drag.start_cursor.0)).clamp(min_x, max_x);
            let next_y = (drag.start_origin.1 + (cur_y - drag.start_cursor.1)).clamp(0.0, max_y);

            self.canvas_origin = Some((next_x, next_y));
            self.drag_state = Some(drag);
            self.sync_window_size(window);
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
                                cur_x - PILL_EXPANDED_WIDTH_PX * 0.5 * scale,
                                cur_y - (PILL_MASCOT_TOP_PAD_PX + 34.0) * scale,
                            );
                        }
                        self.sync_window_size(window);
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

        if self.canvas_overlay_mode {
            let vp_w: f32 = window.viewport_size().width.into();
            let vp_h: f32 = window.viewport_size().height.into();
            let w = if vp_w > 1.0 { vp_w } else { 1920.0 };
            let h = if vp_h > 1.0 { vp_h } else { 1080.0 };
            let (ox, oy) = self.effective_canvas_origin(window);
            let mascot_left = ox + (PILL_EXPANDED_WIDTH_PX - PILL_MASCOT_DRAG_WIDTH_PX) * 0.5;
            let mascot_top = oy + PILL_MASCOT_TOP_PAD_PX;
            let snapped = resolve_dock_edge_snap(
                mascot_left,
                mascot_top,
                PILL_MASCOT_DRAG_WIDTH_PX,
                0.0,
                0.0,
                w,
                PILL_EDGE_SNAP_THRESHOLD_PX,
            );
            self.snapshot.docked_edge = snapped;
            let final_origin = match snapped {
                BotLiveDockEdge::Left => (0.0, oy.clamp(0.0, (h - 68.0).max(0.0))),
                BotLiveDockEdge::Right => (
                    (w - PILL_EXPANDED_WIDTH_PX).max(0.0),
                    oy.clamp(0.0, (h - 68.0).max(0.0)),
                ),
                BotLiveDockEdge::Top => (ox.clamp(0.0, (w - PILL_EXPANDED_WIDTH_PX).max(0.0)), 0.0),
                BotLiveDockEdge::None => (
                    ox.clamp(
                        -((PILL_EXPANDED_WIDTH_PX - PILL_COLLAPSED_WIDTH_PX) * 0.5),
                        (w - PILL_EXPANDED_WIDTH_PX
                            + (PILL_EXPANDED_WIDTH_PX - PILL_COLLAPSED_WIDTH_PX) * 0.5)
                            .max(0.0),
                    ),
                    oy.clamp(0.0, (h - PILL_COLLAPSED_HEIGHT_PX).max(0.0)),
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
                let win_w = PILL_EXPANDED_WIDTH_PX * scale;
                let mascot_w = PILL_MASCOT_DRAG_WIDTH_PX * scale;
                let mascot_left = wx as f32 + (win_w - mascot_w) * 0.5;
                let mascot_top = wy as f32 + PILL_MASCOT_TOP_PAD_PX * scale;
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
                let max_y_dock = ((work_b as f32) - 68.0 * scale).max(work_t as f32);
                let max_y_float =
                    ((work_b as f32) - PILL_COLLAPSED_HEIGHT_PX * scale).max(work_t as f32);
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
                        let wing = (PILL_EXPANDED_WIDTH_PX - PILL_COLLAPSED_WIDTH_PX) * 0.5 * scale;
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
        }
        self.sync_window_size(window);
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
        self.sync_window_size(window);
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
                self.sync_window_size(window);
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
                    this.sync_window_size(window);
                    this.push_snapshot(cx);
                }
            });
        }));
    }

    fn handle_mascot_hover(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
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
        self.sync_window_size(window);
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
            BotLiveCoPilotEventKind::SessionEnded { .. } => {
                self.snapshot.live = None;
                cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(None));
                cx.emit(BotLivePillSurfaceEvent::Closed);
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
                self.set_expanded(expanded, window, cx);
            }
            BotLivePillCommand::SetHovered(hovered) => {
                self.content_hovered = hovered;
                self.reconcile_hover(window, cx);
            }
            BotLivePillCommand::ToggleHoverBar => {
                self.toggle_hover_bar(window, cx);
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
                let tokio = self.tokio.clone();
                let join = tokio.spawn(async move {
                    backend
                        .bot()
                        .stop_bot_live_copilot(Some("owner_closed".to_string()))
                        .await
                });
                self.action_task = Some(cx.spawn(async move |this, cx| {
                    let _ = join.await;
                    let _ = this.update(cx, |this, cx| {
                        this.snapshot.live = None;
                        cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(None));
                        cx.emit(BotLivePillSurfaceEvent::Closed);
                    });
                }));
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
                self.sync_window_size(window);
                self.push_snapshot(cx);
            }
            return;
        }
        let primary_mod = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
        if primary_mod && event.keystroke.modifiers.shift {
            if event.keystroke.key.eq_ignore_ascii_case("m")
                && let Some(live) = self.snapshot.live.as_ref()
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
        if self.fixed_region_mode {
            self.sync_window_size(window);
        }

        let reduced_motion = crate::motion::reduced_motion(cx);
        if self.nsh_env.sync(&self.nsh_view, reduced_motion, cx) {
            self.snapshot.appearance.reduced_motion = reduced_motion;
            self.push_snapshot(cx);
        }

        let (origin_x, origin_y, container_w) = self.companion_layout_metrics(window);

        let (handle_x, handle_y, handle_w, handle_h) = compute_mascot_drag_rect(
            container_w,
            self.snapshot.docked_edge,
            self.snapshot.hovered,
            self.snapshot.expanded,
            self.snapshot.dragging,
        );
        let use_custom_drag = self.custom_drag_enabled();

        let content_layer = if self.canvas_overlay_mode {
            div()
                .absolute()
                .left(px(origin_x))
                .top(px(origin_y))
                .w(px(PILL_EXPANDED_WIDTH_PX))
                .h(px(PILL_EXPANDED_HEIGHT_PX))
                .child(self.nsh_view.clone())
        } else {
            div().size_full().child(self.nsh_view.clone())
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
