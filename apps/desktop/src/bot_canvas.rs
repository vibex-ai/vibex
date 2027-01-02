//! Dedicated Agent Canvas (`UiSurfaceMode::Html` / `UiSurfaceMode::McpApp`)
//! host for Vibex Bot sessions.
//!
//! Completely decoupled from [`crate::code_workbench::CodeWorkbench`] (the
//! Project Code Editor):
//! - Embeds live interactive [`BrowserSurface`] views directly inside Bot chat
//!   cards via `nsh_platform_gpui::NativeComponent` (`BOT_HTML_CANVAS_COMPONENT`);
//! - Hosts an optional, pure Bot Canvas Side Panel beside the Bot NSH stage
//!   with zero Project Editor chrome (no file tree, Git, Terminal, Side Chat,
//!   or "Open in editor" launcher);
//! - Reuses [`LocalPreviews`], [`LocalBrowserTransport`], [`BrowserSurface`],
//!   and the shared [`OrphanTextures`] queue for strict GPU texture reclamation.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, ElementExt as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use nsh_platform_gpui::{ComponentContext, ComponentFactory, NativeComponent};
use vibex_bot_ui::BotUiSurfaceInlineState;
use vibex_core::{
    BotId, BrowserCaptureQuality, BrowserTabId, ReadUiSurfaceHtmlRequest, UiSurfaceMode,
    UiSurfacePayload, VibexSessionId, WorkspaceId,
};

use super::VibexWorkbench;
use super::ui_surface_card::CanvasStudioTarget;
use crate::artifact_pins::{self, CanvasViewMode};
use crate::browser_surface::BrowserSurface;
use crate::browser_transport::{BrowserTransport as _, LocalBrowserTransport};
use crate::local_preview::LocalPreviews;
use crate::locale;

const MAX_BOT_LIVE_CANVASES: usize = 4;
const BOT_CANVAS_MIN_HEIGHT_PX: f32 = 240.0;
const BOT_CANVAS_MAX_HEIGHT_PX: f32 = 960.0;
const BOT_CANVAS_DEFAULT_HEIGHT_PX: f32 = 460.0;
const BOT_CANVAS_RESIZE_DEBOUNCE: Duration = Duration::from_millis(120);
const BOT_CANVAS_RESIZE_DEADBAND_PX: f32 = 12.0;
const BOT_CANVAS_RUNAWAY_GROW_WINDOW: Duration = Duration::from_secs(3);
const BOT_CANVAS_SIDE_MIN_WIDTH_PX: f32 = 340.0;
const BOT_CANVAS_SIDE_DEFAULT_WIDTH_PX: f32 = 520.0;

/// Stabilizes host-side `vibex:resize` updates for an embedded Bot Agent Canvas
/// so viewport-coupled layouts (`min-height: 100vh` + padding) cannot oscillate
/// height in a feedback loop.
#[derive(Debug, Default)]
struct BotCanvasResizeGuard {
    applied_height_px: Option<f32>,
    last_grow_at: Option<Instant>,
    grow_streak: u8,
    locked: bool,
}

impl BotCanvasResizeGuard {
    fn reset(&mut self) {
        self.applied_height_px = None;
        self.last_grow_at = None;
        self.grow_streak = 0;
        self.locked = false;
    }

    fn is_locked(&self) -> bool {
        self.locked
    }

    fn evaluate(&mut self, target_height: f32, now: Instant) -> Option<f32> {
        if self.locked {
            return None;
        }
        if let Some(prev) = self.applied_height_px {
            if (prev - target_height).abs() < BOT_CANVAS_RESIZE_DEADBAND_PX {
                return None;
            }
            if target_height > prev {
                let rapid_repeat = self.last_grow_at.is_some_and(|prev_at| {
                    now.saturating_duration_since(prev_at) <= BOT_CANVAS_RUNAWAY_GROW_WINDOW
                });
                if rapid_repeat {
                    self.grow_streak = self.grow_streak.saturating_add(1);
                    if self.grow_streak >= 2 {
                        self.locked = true;
                        return None;
                    }
                } else {
                    self.grow_streak = 1;
                }
                self.last_grow_at = Some(now);
            } else {
                self.grow_streak = 0;
                self.last_grow_at = None;
            }
        }
        self.applied_height_px = Some(target_height);
        Some(target_height)
    }
}

#[derive(Debug, Clone)]
pub(super) struct BotCanvasMeta {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub workspace_id: WorkspaceId,
    pub surface: UiSurfacePayload,
    pub origin_label: String,
}

pub(super) struct BotLiveCanvasSlot {
    pub surface: Entity<BrowserSurface>,
    pub transport: Arc<LocalBrowserTransport>,
    pub tab_id: BrowserTabId,
    pub browser_tab_id: String,
    pub revision: u32,
    pub is_dark: bool,
    pub preview_path: PathBuf,
    pub meta: BotCanvasMeta,
    pub measured_height_px: Option<f32>,
    pub last_used_seq: u64,
    resize_guard: BotCanvasResizeGuard,
    resize_debounce_task: Option<Task<()>>,
    _observer: Subscription,
}

#[derive(Debug, Clone)]
pub(super) struct BotCanvasSidePanelState {
    pub surface_id: String,
    pub meta: BotCanvasMeta,
    pub fullscreen: bool,
}

#[derive(Default)]
pub(super) struct BotCanvasNativeRegistry {
    surfaces: HashMap<String, Entity<BrowserSurface>>,
    side_panel_surface_id: Option<String>,
    next_listener_id: u64,
    listeners: HashMap<u64, (ComponentContext, Option<String>)>,
}

impl BotCanvasNativeRegistry {
    fn register_listener(&mut self, ctx: ComponentContext) -> u64 {
        self.next_listener_id = self.next_listener_id.saturating_add(1);
        let id = self.next_listener_id;
        self.listeners.insert(id, (ctx, None));
        id
    }

    fn set_listener_surface(&mut self, id: u64, surface_id: Option<String>) {
        if let Some((_, bound)) = self.listeners.get_mut(&id) {
            *bound = surface_id;
        }
    }

    fn unregister_listener(&mut self, id: u64) {
        self.listeners.remove(&id);
    }

    fn redraw_all(&self) {
        for (ctx, _) in self.listeners.values() {
            ctx.redraw();
        }
    }

    fn redraw_surface(&self, surface_id: &str) {
        if self.side_panel_surface_id.as_deref() == Some(surface_id) {
            return;
        }
        for (ctx, bound) in self.listeners.values() {
            if bound.as_deref() == Some(surface_id) {
                ctx.redraw();
            }
        }
    }
}

/// NSH native component hosting a live interactive GPUI [`BrowserSurface`]
/// directly inside a Bot chat card.
struct BotHtmlCanvasNativeComponent {
    cx: ComponentContext,
    listener_id: u64,
    registry: Arc<Mutex<BotCanvasNativeRegistry>>,
    surface_id: Option<String>,
    focus_handle: Option<FocusHandle>,
}

impl Drop for BotHtmlCanvasNativeComponent {
    fn drop(&mut self) {
        let mut reg = self
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reg.unregister_listener(self.listener_id);
    }
}

impl NativeComponent for BotHtmlCanvasNativeComponent {
    fn render(&mut self, _window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let sid = self.surface_id.as_deref()?;
        let browser = {
            let reg = self
                .registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if reg.side_panel_surface_id.as_deref() == Some(sid) {
                // Never double-mount the same `BrowserSurface` in both the inline
                // card and the side panel simultaneously.
                return None;
            }
            reg.surfaces.get(sid).cloned()
        }?;
        self.focus_handle = Some(browser.read(cx).focus_handle(cx));
        Some(
            div()
                .size_full()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(browser)
                .into_any_element(),
        )
    }

    fn takes_pointer(&self) -> bool {
        // Leave `takes_pointer` false so `BrowserSurface`'s own GPUI hitboxes
        // handle clicks/hovers/drags while unconsumed wheel events at scroll
        // edges bubble cleanly to NSH's chat timeline scroll container.
        false
    }

    fn focus_handle(&self) -> Option<FocusHandle> {
        self.focus_handle.clone()
    }

    fn set_prop(
        &mut self,
        name: &str,
        value: Option<&serde_json::Value>,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        if name == "surface_id" {
            let next = value.and_then(|v| v.as_str()).map(str::to_string);
            if self.surface_id == next {
                return;
            }
            self.surface_id = next.clone();
            let mut reg = self
                .registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            reg.set_listener_surface(self.listener_id, next);
            drop(reg);
            self.cx.redraw();
        }
    }
}

/// Owned by [`super::bot_wiring::BotShellState`]: manages all live Bot Agent
/// Canvases, local loopback HTML preview servers, bridge events, and the
/// dedicated pure Bot Canvas Side Panel.
pub(super) struct BotCanvasManager {
    pub native_registry: Arc<Mutex<BotCanvasNativeRegistry>>,
    local_previews: LocalPreviews,
    slots: HashMap<String, BotLiveCanvasSlot>,
    loading: HashMap<String, f32>,
    errors: HashMap<String, String>,
    pending_keys: HashSet<String>,
    pub side_panel: Option<BotCanvasSidePanelState>,
    pub side_panel_width_px: f32,
    seq: u64,
    cached_local_transport: Option<Arc<LocalBrowserTransport>>,
    cached_remote_transport: Option<Arc<LocalBrowserTransport>>,
    event_bridge_transport: Option<Arc<LocalBrowserTransport>>,
    event_bridge_task: Option<Task<()>>,
}

impl Default for BotCanvasManager {
    fn default() -> Self {
        Self {
            native_registry: Arc::new(Mutex::new(BotCanvasNativeRegistry::default())),
            local_previews: LocalPreviews::default(),
            slots: HashMap::new(),
            loading: HashMap::new(),
            errors: HashMap::new(),
            pending_keys: HashSet::new(),
            side_panel: None,
            side_panel_width_px: BOT_CANVAS_SIDE_DEFAULT_WIDTH_PX,
            seq: 0,
            cached_local_transport: None,
            cached_remote_transport: None,
            event_bridge_transport: None,
            event_bridge_task: None,
        }
    }
}

impl BotCanvasManager {
    pub(super) fn component_factory(&self) -> ComponentFactory {
        let registry = Arc::clone(&self.native_registry);
        Rc::new(move |cx: ComponentContext| {
            let listener_id = registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .register_listener(cx.clone());
            Box::new(BotHtmlCanvasNativeComponent {
                cx,
                listener_id,
                registry: Arc::clone(&registry),
                surface_id: None,
                focus_handle: None,
            })
        })
    }

    pub(super) fn preferred_height_for(&self, surface: &UiSurfacePayload) -> f32 {
        let sid = surface.surface_id.as_str();
        if let Some(slot) = self.slots.get(sid)
            && let Some(measured) = slot.measured_height_px
        {
            return measured.clamp(BOT_CANVAS_MIN_HEIGHT_PX, BOT_CANVAS_MAX_HEIGHT_PX);
        }
        surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.preferred_height_px)
            .map(|h| (h as f32).clamp(BOT_CANVAS_MIN_HEIGHT_PX, BOT_CANVAS_MAX_HEIGHT_PX))
            .unwrap_or(BOT_CANVAS_DEFAULT_HEIGHT_PX)
    }

    pub(super) fn has_live_or_loading(&self, surface_id: &str) -> bool {
        self.slots.contains_key(surface_id) || self.loading.contains_key(surface_id)
    }

    pub(super) fn needs_refresh(&self, surface_id: &str, revision: u32, is_dark: bool) -> bool {
        self.slots
            .get(surface_id)
            .is_some_and(|slot| slot.revision != revision || slot.is_dark != is_dark)
    }

    pub(super) fn hash_observation_state_for_session(
        &self,
        session_id: &VibexSessionId,
        hasher: &mut impl std::hash::Hasher,
    ) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash as _, Hasher as _};

        self.seq.hash(hasher);
        self.active_side_surface_id().hash(hasher);
        self.loading.len().hash(hasher);
        self.errors.len().hash(hasher);
        let mut slot_acc = 0u64;
        let mut slot_count = 0usize;
        for (sid, slot) in &self.slots {
            if slot.meta.session_id == *session_id {
                let mut sh = DefaultHasher::new();
                sid.hash(&mut sh);
                slot.revision.hash(&mut sh);
                slot.is_dark.hash(&mut sh);
                slot.measured_height_px.map(f32::to_bits).hash(&mut sh);
                slot_acc = slot_acc.wrapping_add(sh.finish());
                slot_count += 1;
            }
        }
        slot_count.hash(hasher);
        slot_acc.hash(hasher);
    }

    pub(super) fn inline_states_for_session(
        &self,
        session_id: &VibexSessionId,
    ) -> BTreeMap<String, BotUiSurfaceInlineState> {
        let mut states = BTreeMap::new();
        for (sid, slot) in &self.slots {
            if slot.meta.session_id == *session_id {
                let height_px = slot
                    .measured_height_px
                    .or_else(|| {
                        slot.meta
                            .surface
                            .html_meta
                            .as_ref()
                            .and_then(|m| m.preferred_height_px)
                            .map(|h| h as f32)
                    })
                    .unwrap_or(BOT_CANVAS_DEFAULT_HEIGHT_PX)
                    .clamp(BOT_CANVAS_MIN_HEIGHT_PX, BOT_CANVAS_MAX_HEIGHT_PX);
                states.insert(sid.clone(), BotUiSurfaceInlineState::Live { height_px });
            }
        }
        for (sid, height_px) in &self.loading {
            states
                .entry(sid.clone())
                .or_insert(BotUiSurfaceInlineState::Loading {
                    height_px: *height_px,
                });
        }
        for (sid, message) in &self.errors {
            states
                .entry(sid.clone())
                .or_insert_with(|| BotUiSurfaceInlineState::Failed {
                    message: message.clone(),
                });
        }
        states
    }

    pub(super) fn active_side_surface_id(&self) -> Option<String> {
        self.side_panel
            .as_ref()
            .map(|panel| panel.surface_id.clone())
    }

    pub(super) fn side_panel_is_fullscreen(&self) -> bool {
        self.side_panel
            .as_ref()
            .is_some_and(|panel| panel.fullscreen)
    }

    pub(super) fn owns_browser_tab(&self, tab_id: &BrowserTabId) -> bool {
        self.slots.values().any(|slot| &slot.tab_id == tab_id)
    }

    pub(super) fn reset_transport_cache(&mut self) {
        self.cached_local_transport = None;
        self.cached_remote_transport = None;
        self.event_bridge_transport = None;
        self.event_bridge_task = None;
    }

    pub(super) fn redraw_native_canvas(&self, surface_id: &str) {
        let reg = self
            .native_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reg.redraw_surface(surface_id);
    }

    fn sync_native_registry(&self) {
        let mut reg = self
            .native_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let next_side_panel = self.side_panel.as_ref().map(|p| p.surface_id.clone());
        let surfaces_changed = reg.surfaces.len() != self.slots.len()
            || self
                .slots
                .iter()
                .any(|(sid, slot)| reg.surfaces.get(sid) != Some(&slot.surface));
        let side_changed = reg.side_panel_surface_id != next_side_panel;
        if !surfaces_changed && !side_changed {
            return;
        }
        reg.surfaces.clear();
        for (sid, slot) in &self.slots {
            reg.surfaces.insert(sid.clone(), slot.surface.clone());
        }
        reg.side_panel_surface_id = next_side_panel;
        reg.redraw_all();
    }

    fn prune_local_previews(&mut self) {
        let live_dirs: BTreeSet<PathBuf> = self
            .slots
            .values()
            .filter_map(|slot| LocalPreviews::directory_of(&slot.preview_path))
            .collect();
        self.local_previews.retain(&live_dirs);
    }
}

fn bot_canvas_origin_label(surface: &UiSurfacePayload) -> String {
    if !surface.origin_label.trim().is_empty() {
        return surface.origin_label.trim().to_string();
    }
    match surface.mode {
        UiSurfaceMode::McpApp => locale::text("MCP App", "MCP 应用", "MCP 應用").to_string(),
        UiSurfaceMode::Html => locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string(),
        UiSurfaceMode::Spec => locale::text("Agent UI", "Agent 界面", "Agent 介面").to_string(),
    }
}

impl VibexWorkbench {
    /// Returns a local sandboxed [`LocalBrowserTransport`] dedicated to
    /// rendering Bot Agent Canvases — works identically on local and remote
    /// runtimes without touching [`CodeWorkbench`].
    pub(super) fn resolve_bot_canvas_browser_transport(
        &mut self,
        cx: &App,
    ) -> Option<Arc<LocalBrowserTransport>> {
        if !gpui_tokio::Tokio::initialized(cx) {
            return None;
        }
        let tokio_handle = gpui_tokio::Tokio::handle(cx);
        if self.remote_client.is_none()
            && let Some(runtime) = self.runtime.as_ref()
        {
            if let Some(cached) = self.bot_shell.canvas_manager.cached_local_transport.clone() {
                return Some(cached);
            }
            let transport = Arc::new(LocalBrowserTransport::new(
                runtime.browser().service().clone(),
                tokio_handle,
            ));
            self.bot_shell.canvas_manager.cached_local_transport = Some(Arc::clone(&transport));
            return Some(transport);
        }
        if let Some(cached) = self
            .bot_shell
            .canvas_manager
            .cached_remote_transport
            .clone()
        {
            return Some(cached);
        }
        let service = if let Some(service) = self.remote_ui_browser_service.clone() {
            service
        } else {
            let home_dir = self.config.as_ref()?.home_dir.join("remote-ui-browser");
            let service = {
                let _guard = tokio_handle.enter();
                vibex_browser::BrowserService::new(vibex_browser::BrowserServiceConfig::new(
                    home_dir,
                ))
            };
            let bg_service = service.clone();
            tokio_handle.spawn(async move {
                bg_service.start_background_tasks().await;
            });
            self.remote_ui_browser_service = Some(service.clone());
            service
        };
        let transport = Arc::new(LocalBrowserTransport::new(service, tokio_handle));
        self.bot_shell.canvas_manager.cached_remote_transport = Some(Arc::clone(&transport));
        Some(transport)
    }

    pub(super) fn can_host_bot_inline_canvas(&self, cx: &App) -> bool {
        if !gpui_tokio::Tokio::initialized(cx) {
            return false;
        }
        (self.remote_client.is_none() && self.runtime.is_some())
            || self.remote_ui_browser_service.is_some()
            || self.config.is_some()
    }

    fn ensure_bot_canvas_event_bridge(
        &mut self,
        transport: &Arc<LocalBrowserTransport>,
        cx: &mut Context<Self>,
    ) {
        let same_service = self
            .bot_shell
            .canvas_manager
            .event_bridge_transport
            .as_ref()
            .is_some_and(|existing| Arc::ptr_eq(existing, transport));
        if same_service && self.bot_shell.canvas_manager.event_bridge_task.is_some() {
            return;
        }
        let mut rx = transport.subscribe_events();
        self.bot_shell.canvas_manager.event_bridge_transport = Some(Arc::clone(transport));
        self.bot_shell.canvas_manager.event_bridge_task = Some(cx.spawn(async move |this, cx| {
            loop {
                match rx.recv().await {
                    Ok(vibex_browser::BrowserServiceEvent::UiBridgeMessage { tab_id, payload }) => {
                        let alive = this.update(cx, |wb, cx| {
                            wb.handle_bot_canvas_bridge_message(tab_id, payload, cx);
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn handle_bot_canvas_bridge_message(
        &mut self,
        tab_id: BrowserTabId,
        payload: String,
        cx: &mut Context<Self>,
    ) {
        let tab_str = tab_id.as_str();
        let Some(surface_id) = self
            .bot_shell
            .canvas_manager
            .slots
            .iter()
            .find(|(_, slot)| slot.browser_tab_id == tab_str)
            .map(|(sid, _)| sid.clone())
        else {
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) else {
            return;
        };
        let msg_type = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();

        match msg_type {
            "vibex:resize" => {
                let Some(raw_height) = value
                    .get("height")
                    .and_then(serde_json::Value::as_f64)
                    .filter(|h| h.is_finite() && *h >= 80.0)
                else {
                    return;
                };
                let bounded_raw = raw_height.min(20_000.0) as f32;
                let target_height = bounded_raw
                    .round()
                    .clamp(BOT_CANVAS_MIN_HEIGHT_PX, BOT_CANVAS_MAX_HEIGHT_PX);
                let Some(slot) = self.bot_shell.canvas_manager.slots.get_mut(&surface_id) else {
                    return;
                };
                slot.surface.update(cx, |surface, _| {
                    surface.set_reported_content_height(Some(bounded_raw));
                });
                if slot.resize_guard.is_locked() {
                    return;
                }
                let changed = slot.measured_height_px.is_none_or(|prev| {
                    (prev - target_height).abs() >= BOT_CANVAS_RESIZE_DEADBAND_PX
                });
                if !changed {
                    return;
                }
                let resize_sid = surface_id.clone();
                let debounce_task = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(BOT_CANVAS_RESIZE_DEBOUNCE)
                        .await;
                    let _ = this.update(cx, |wb, cx| {
                        let Some(slot) = wb.bot_shell.canvas_manager.slots.get_mut(&resize_sid)
                        else {
                            return;
                        };
                        slot.resize_debounce_task = None;
                        if let Some(applied) =
                            slot.resize_guard.evaluate(target_height, Instant::now())
                        {
                            slot.measured_height_px = Some(applied);
                            wb.bot_shell.canvas_manager.sync_native_registry();
                            cx.notify();
                        }
                    });
                });
                slot.resize_debounce_task = Some(debounce_task);
            }
            "vibex:mcp_request" => {
                let Some(backend) = self.backend.clone() else {
                    return;
                };
                let Some(slot) = self.bot_shell.canvas_manager.slots.get(&surface_id) else {
                    return;
                };
                let request_id = value
                    .get("requestId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if request_id.is_empty() {
                    return;
                }
                let method_str = value
                    .get("method")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let params = value
                    .get("params")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let user_gesture = value
                    .get("userGesture")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let browser_service = slot.transport.service().clone();
                let Some(method) = vibex_core::McpAppBridgeMethod::parse(method_str) else {
                    let resp = vibex_core::McpAppBridgeResponse::err(
                        "mcp_app_unsupported_method",
                        format!("unsupported MCP App bridge method `{method_str}`"),
                        false,
                        None,
                    );
                    let req_id_json = serde_json::to_string(&request_id).unwrap_or_default();
                    let resp_json = serde_json::to_string(&resp).unwrap_or_default();
                    let script = format!(
                        "window.__vibexResolveBridge && window.__vibexResolveBridge({req_id_json}, {resp_json});"
                    );
                    gpui_tokio::Tokio::spawn(cx, async move {
                        let _ = browser_service
                            .evaluate_ui_bridge_script(&tab_id, &script)
                            .await;
                    })
                    .detach();
                    return;
                };
                let request = vibex_core::McpAppBridgeRequest {
                    session_id: slot.meta.session_id.clone(),
                    surface_id: slot.meta.surface.surface_id.clone(),
                    revision: slot.meta.surface.revision,
                    method,
                    params,
                    user_gesture,
                    actor_device_id: None,
                };
                let task = gpui_tokio::Tokio::spawn(cx, async move {
                    let response = match backend.agent().proxy_mcp_app_bridge(request).await {
                        Ok(resp) => resp,
                        Err(err) => vibex_core::McpAppBridgeResponse::err(
                            err.code,
                            err.message,
                            false,
                            None,
                        ),
                    };
                    let req_id_json = serde_json::to_string(&request_id).unwrap_or_default();
                    let resp_json = serde_json::to_string(&response).unwrap_or_default();
                    let script = format!(
                        "window.__vibexResolveBridge && window.__vibexResolveBridge({req_id_json}, {resp_json});"
                    );
                    let _ = browser_service
                        .evaluate_ui_bridge_script(&tab_id, &script)
                        .await;
                    (method, response)
                });
                cx.spawn(
                    async move |_entity: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        if let Ok((vibex_core::McpAppBridgeMethod::UiOpenLink, response)) =
                            task.await
                            && response.ok
                            && let Some(url) = response
                                .result
                                .as_ref()
                                .and_then(|res| res.get("url"))
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_string)
                        {
                            cx.update(|cx| cx.open_url(&url));
                        }
                    },
                )
                .detach();
            }
            "vibex:action" => {
                let Some(backend) = self.backend.clone() else {
                    return;
                };
                let Some(slot) = self.bot_shell.canvas_manager.slots.get(&surface_id) else {
                    return;
                };
                let action_id = value
                    .get("actionId")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let label = value
                    .get("label")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let values = value
                    .get("values")
                    .or_else(|| value.get("payload"))
                    .and_then(serde_json::Value::as_object)
                    .map(|obj| {
                        obj.iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect::<BTreeMap<String, serde_json::Value>>()
                    })
                    .unwrap_or_default();
                let request = vibex_core::SubmitUiSurfaceRequest {
                    session_id: slot.meta.session_id.clone(),
                    surface_id: slot.meta.surface.surface_id.clone(),
                    revision: slot.meta.surface.revision,
                    action_id,
                    label,
                    values,
                    actor_device_id: None,
                };
                gpui_tokio::Tokio::spawn(cx, async move {
                    let _ = backend
                        .agent()
                        .submit_ui_surface(vibex_backend::MutationRequest::new(request))
                        .await;
                })
                .detach();
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_bot_canvas_html_override(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
        wrapped_html: String,
        is_dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace_id) = self.resolve_ui_surface_workspace_id(&session_id, Some(&bot_id))
        else {
            return;
        };
        let meta = BotCanvasMeta {
            bot_id,
            session_id,
            workspace_id,
            origin_label: bot_canvas_origin_label(&surface),
            surface,
        };
        self.mount_bot_canvas_from_html(meta, wrapped_html, is_dark, true, window, cx);
    }

    /// Ensures a live interactive `BrowserSurface` is created (or refreshed for
    /// updated revision/theme) for `surface`, rendering inline inside the Bot
    /// chat card unless `open_in_side_panel` is `true`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_bot_canvas_loaded(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
        open_in_side_panel: bool,
        force_reload: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(workspace_id) = self.resolve_ui_surface_workspace_id(&session_id, Some(&bot_id))
        else {
            self.bot_shell.canvas_manager.errors.insert(
                surface.surface_id.to_string(),
                locale::text(
                    "Unable to resolve Bot workspace for canvas rendering.",
                    "无法解析 Bot 工作区以渲染画布。",
                    "無法解析 Bot 工作區以渲染畫布。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };

        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let is_dark = self.effective_canvas_is_dark(&surface_id_str, cx);
        let meta = BotCanvasMeta {
            bot_id: bot_id.clone(),
            session_id: session_id.clone(),
            workspace_id: workspace_id.clone(),
            origin_label: bot_canvas_origin_label(&surface),
            surface: surface.clone(),
        };

        if open_in_side_panel {
            let preserve_fullscreen = self
                .bot_shell
                .canvas_manager
                .side_panel
                .as_ref()
                .is_some_and(|p| p.surface_id == surface_id_str && p.fullscreen);
            self.bot_shell
                .stage_manager
                .activate_canvas_for_bot(&bot_id);
            self.bot_shell.canvas_manager.side_panel = Some(BotCanvasSidePanelState {
                surface_id: surface_id_str.clone(),
                meta: meta.clone(),
                fullscreen: preserve_fullscreen,
            });
            self.bot_shell.canvas_manager.sync_native_registry();
        }

        // Fast path: slot already exists with matching revision & theme.
        if !force_reload
            && let Some(slot) = self.bot_shell.canvas_manager.slots.get_mut(&surface_id_str)
            && slot.revision == revision
            && slot.is_dark == is_dark
        {
            self.bot_shell.canvas_manager.seq = self.bot_shell.canvas_manager.seq.saturating_add(1);
            slot.last_used_seq = self.bot_shell.canvas_manager.seq;
            slot.meta = meta;
            let browser = slot.surface.clone();
            if !browser.read(cx).is_active() {
                browser.update(cx, |s, cx| s.set_active(true, cx));
            }
            self.bot_shell.canvas_manager.errors.remove(&surface_id_str);
            self.bot_shell
                .canvas_manager
                .loading
                .remove(&surface_id_str);
            self.bot_shell.canvas_manager.sync_native_registry();
            cx.notify();
            return;
        }

        let preferred_h = self.bot_shell.canvas_manager.preferred_height_for(&surface);
        let cache_key = format!(
            "{}:{}:{}",
            surface_id_str,
            revision,
            if is_dark { "dark" } else { "light" }
        );

        if !force_reload
            && self
                .bot_shell
                .canvas_manager
                .pending_keys
                .contains(&cache_key)
        {
            return;
        }

        self.bot_shell.canvas_manager.errors.remove(&surface_id_str);
        self.bot_shell
            .canvas_manager
            .loading
            .insert(surface_id_str.clone(), preferred_h);

        if let Some(edited_html) = self.canvas_sandboxed_override_html(&surface, is_dark) {
            self.mount_bot_canvas_from_html(meta, edited_html, is_dark, true, window, cx);
            return;
        }

        if !force_reload && let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            self.mount_bot_canvas_from_html(meta, html, is_dark, force_reload, window, cx);
            return;
        }

        self.bot_shell
            .canvas_manager
            .pending_keys
            .insert(cache_key.clone());
        let expected_session_id = session_id.clone();
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
            dark_mode: Some(is_dark),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        let sid_for_cb = surface_id_str.clone();
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.bot_shell
                    .canvas_manager
                    .pending_keys
                    .remove(&cache_key);
                let still_active = this.is_bot_stage_open()
                    && this.active_bot_direct_session_id().as_ref() == Some(&expected_session_id);
                if !still_active {
                    this.bot_shell.canvas_manager.loading.remove(&sid_for_cb);
                    return;
                }
                match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        this.mount_bot_canvas_from_html(
                            meta,
                            response.html,
                            is_dark,
                            force_reload,
                            window,
                            cx,
                        );
                    }
                    Ok(Err(error)) => {
                        this.bot_shell.canvas_manager.loading.remove(&sid_for_cb);
                        this.bot_shell
                            .canvas_manager
                            .errors
                            .insert(sid_for_cb, format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.bot_shell.canvas_manager.loading.remove(&sid_for_cb);
                        this.bot_shell
                            .canvas_manager
                            .errors
                            .insert(sid_for_cb, error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn mount_bot_canvas_from_html(
        &mut self,
        meta: BotCanvasMeta,
        html: String,
        is_dark: bool,
        force_reload: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = meta.surface.surface_id.to_string();
        let revision = meta.surface.revision;

        let path = match self.write_ui_surface_preview_html(&surface_id, &html) {
            Ok(path) => path,
            Err(error) => {
                self.bot_shell.canvas_manager.loading.remove(&surface_id);
                self.bot_shell
                    .canvas_manager
                    .errors
                    .insert(surface_id, error);
                cx.notify();
                return;
            }
        };

        let Some(transport) = self.resolve_bot_canvas_browser_transport(cx) else {
            self.bot_shell.canvas_manager.loading.remove(&surface_id);
            self.bot_shell.canvas_manager.errors.insert(
                surface_id,
                locale::text(
                    "Local browser runtime is unavailable for interactive canvas rendering.",
                    "本地浏览器运行时暂不可用，无法渲染交互画布。",
                    "本機瀏覽器執行階段暫不可用，無法渲染互動畫布。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };

        self.ensure_bot_canvas_event_bridge(&transport, cx);

        let tokio_handle = gpui_tokio::Tokio::handle(cx);
        let url = match self
            .bot_shell
            .canvas_manager
            .local_previews
            .url_for(&path, &tokio_handle)
        {
            Ok(url) => url,
            Err(error) => {
                self.bot_shell.canvas_manager.loading.remove(&surface_id);
                self.bot_shell
                    .canvas_manager
                    .errors
                    .insert(surface_id, error);
                cx.notify();
                return;
            }
        };

        // Existing slot: reload in place when revision, theme, or forced refresh changed.
        if let Some(slot) = self.bot_shell.canvas_manager.slots.get_mut(&surface_id) {
            let needs_reload = force_reload
                || slot.revision != revision
                || slot.is_dark != is_dark
                || slot.preview_path != path;
            slot.revision = revision;
            slot.is_dark = is_dark;
            slot.preview_path = path;
            slot.meta = meta;
            self.bot_shell.canvas_manager.seq = self.bot_shell.canvas_manager.seq.saturating_add(1);
            slot.last_used_seq = self.bot_shell.canvas_manager.seq;
            let browser = slot.surface.clone();
            let reload_transport = Arc::clone(&slot.transport);
            let reload_tab_id = slot.tab_id.clone();
            browser.update(cx, |s, cx| {
                s.set_active(true, cx);
                if needs_reload {
                    s.set_reported_content_height(None);
                }
            });
            if needs_reload {
                slot.resize_guard.reset();
                slot.resize_debounce_task = None;
                cx.spawn(async move |this, cx| {
                    let _ = reload_transport.reload(&reload_tab_id, true).await;
                    let _ = this.update(cx, |wb, cx| {
                        if let Some(slot) = wb.bot_shell.canvas_manager.slots.get(&surface_id) {
                            slot.surface.update(cx, |s, cx| s.refresh_tab(cx));
                        }
                        wb.bot_shell.canvas_manager.sync_native_registry();
                        cx.notify();
                    });
                })
                .detach();
            }
            self.bot_shell
                .canvas_manager
                .loading
                .remove(&slot.meta.surface.surface_id.to_string());
            self.bot_shell.canvas_manager.sync_native_registry();
            cx.notify();
            return;
        }

        let create_key = format!("create:{surface_id}:{revision}:{is_dark}");
        if !self
            .bot_shell
            .canvas_manager
            .pending_keys
            .insert(create_key.clone())
        {
            return;
        }

        let workspace_id = meta.workspace_id.clone();
        let expected_session_id = meta.session_id.clone();
        let orphans = self.code_workbench.read(cx).browser_texture_orphans();
        let capture_quality = BrowserCaptureQuality::default();
        let search_template = self.ui_state.browser.resolved_search_url().to_string();

        cx.spawn_in(window, async move |entity, cx| {
            let created = async {
                let browser_session_id = transport.ensure_workspace_session(&workspace_id).await?;
                let tab = transport
                    .create_tab(&browser_session_id, Some(url.as_str()))
                    .await?;
                Ok::<_, crate::browser_transport::BrowserTransportError>((browser_session_id, tab))
            }
            .await;

            let _ = entity.update_in(cx, |this, window, cx| {
                this.bot_shell
                    .canvas_manager
                    .pending_keys
                    .remove(&create_key);
                this.bot_shell.canvas_manager.loading.remove(&surface_id);

                match created {
                    Ok((browser_session_id, tab)) => {
                        let tab_id = tab.tab_id;
                        let tab_string = tab_id.as_str().to_string();
                        let still_active = this.is_bot_stage_open()
                            && this.active_bot_direct_session_id().as_ref()
                                == Some(&expected_session_id);
                        if !still_active {
                            let close_transport = Arc::clone(&transport);
                            cx.background_executor()
                                .spawn(async move {
                                    let _ = close_transport.close_tab(&tab_id).await;
                                })
                                .detach();
                            return;
                        }

                        let browser_entity =
                            cx.new(|cx| BrowserSurface::new(tab_string.clone(), window, cx));
                        let dyn_transport: Arc<dyn crate::browser_transport::BrowserTransport> =
                            transport.clone();
                        browser_entity.update(cx, |surface, cx| {
                            surface.set_embedded_chrome_hidden(true, cx);
                            surface.set_search_template(search_template, cx);
                            surface.set_orphan_textures(orphans);
                            surface.set_capture_quality(capture_quality, cx);
                            surface.attach(
                                dyn_transport,
                                browser_session_id.clone(),
                                tab_id.clone(),
                                cx,
                            );
                            surface.set_active(true, cx);
                            surface.refresh_tab(cx);
                        });

                        let observed_sid = surface_id.clone();
                        let observer = cx.observe(&browser_entity, move |this, _, _| {
                            this.bot_shell
                                .canvas_manager
                                .redraw_native_canvas(&observed_sid);
                        });

                        this.bot_shell.canvas_manager.seq =
                            this.bot_shell.canvas_manager.seq.saturating_add(1);
                        let seq = this.bot_shell.canvas_manager.seq;
                        this.bot_shell.canvas_manager.slots.insert(
                            surface_id.clone(),
                            BotLiveCanvasSlot {
                                surface: browser_entity,
                                transport: Arc::clone(&transport),
                                tab_id,
                                browser_tab_id: tab_string,
                                revision,
                                is_dark,
                                preview_path: path,
                                meta,
                                measured_height_px: None,
                                last_used_seq: seq,
                                resize_guard: BotCanvasResizeGuard::default(),
                                resize_debounce_task: None,
                                _observer: observer,
                            },
                        );

                        // Evict least-recently-used Bot canvas slots beyond cap.
                        while this.bot_shell.canvas_manager.slots.len() > MAX_BOT_LIVE_CANVASES {
                            let side_id = this
                                .bot_shell
                                .canvas_manager
                                .side_panel
                                .as_ref()
                                .map(|p| p.surface_id.as_str());
                            let evict_key = this
                                .bot_shell
                                .canvas_manager
                                .slots
                                .iter()
                                .filter(|(k, _)| {
                                    k.as_str() != surface_id.as_str() && side_id != Some(k.as_str())
                                })
                                .min_by_key(|(_, slot)| slot.last_used_seq)
                                .map(|(k, _)| k.clone());
                            let Some(evict_key) = evict_key else {
                                break;
                            };
                            if let Some(evicted) =
                                this.bot_shell.canvas_manager.slots.remove(&evict_key)
                            {
                                evicted.surface.update(cx, |s, cx| {
                                    s.set_active(false, cx);
                                    s.retire_textures();
                                });
                                let close_transport = evicted.transport;
                                let close_tab_id = evicted.tab_id;
                                cx.background_executor()
                                    .spawn(async move {
                                        let _ = close_transport.close_tab(&close_tab_id).await;
                                    })
                                    .detach();
                            }
                        }

                        this.bot_shell.canvas_manager.errors.remove(&surface_id);
                        this.bot_shell.canvas_manager.prune_local_previews();
                        this.bot_shell.canvas_manager.sync_native_registry();
                    }
                    Err(error) => {
                        this.bot_shell
                            .canvas_manager
                            .errors
                            .insert(surface_id, error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn activate_bot_inline_canvas_deferred(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        surface: UiSurfacePayload,
        open_in_side_panel: bool,
        force_reload: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.window_handle else {
            return;
        };
        let entity = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = cx.update_window(handle, move |_, window, cx| {
                let _ = entity.update(cx, |wb, cx| {
                    wb.ensure_bot_canvas_loaded(
                        bot_id,
                        session_id,
                        surface,
                        open_in_side_panel,
                        force_reload,
                        window,
                        cx,
                    );
                });
            });
        });
    }

    pub(super) fn close_bot_canvas_side_panel(&mut self, cx: &mut Context<Self>) {
        if self.bot_shell.canvas_manager.side_panel.take().is_none() {
            return;
        }
        if self.bot_shell.stage_manager.active_modality
            == Some(vibex_bot_ui::BotStageModality::Canvas)
        {
            self.bot_shell.stage_manager.open = false;
            self.bot_shell.stage_manager.fullscreen = false;
            self.bot_shell.stage_manager.active_modality = None;
        }
        self.bot_shell.canvas_manager.sync_native_registry();
        cx.notify();
    }

    pub(super) fn pause_bot_canvases(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.canvas_manager.side_panel = None;
        for slot in self.bot_shell.canvas_manager.slots.values() {
            slot.surface.update(cx, |s, cx| s.set_active(false, cx));
        }
        self.bot_shell.canvas_manager.sync_native_registry();
        self.pause_bot_live_stage_streams(cx);
    }

    pub(super) fn reclaim_bot_canvases_outside_session(
        &mut self,
        keep_session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        self.sync_bot_live_stage_for_session(keep_session_id, cx);
        let mut changed = false;
        if let Some(panel) = self.bot_shell.canvas_manager.side_panel.as_ref()
            && keep_session_id != Some(&panel.meta.session_id)
        {
            self.bot_shell.canvas_manager.side_panel = None;
            changed = true;
        }
        let stale_keys: Vec<String> = self
            .bot_shell
            .canvas_manager
            .slots
            .iter()
            .filter(|(_, slot)| keep_session_id != Some(&slot.meta.session_id))
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale_keys {
            if let Some(evicted) = self.bot_shell.canvas_manager.slots.remove(&key) {
                evicted.surface.update(cx, |s, cx| {
                    s.set_active(false, cx);
                    s.retire_textures();
                });
                let close_transport = evicted.transport;
                let close_tab_id = evicted.tab_id;
                cx.background_executor()
                    .spawn(async move {
                        let _ = close_transport.close_tab(&close_tab_id).await;
                    })
                    .detach();
                changed = true;
            }
            self.bot_shell.canvas_manager.loading.remove(&key);
            self.bot_shell.canvas_manager.errors.remove(&key);
        }
        // Resume remaining surfaces that belong to the active session.
        if let Some(active_sid) = keep_session_id {
            for slot in self.bot_shell.canvas_manager.slots.values() {
                if &slot.meta.session_id == active_sid && !slot.surface.read(cx).is_active() {
                    slot.surface.update(cx, |s, cx| s.set_active(true, cx));
                    changed = true;
                }
            }
        }
        if changed {
            self.bot_shell.canvas_manager.prune_local_previews();
            self.bot_shell.canvas_manager.sync_native_registry();
        }
    }

    /// Renders the dedicated, pure Bot Canvas Side Panel beside the Bot NSH
    /// stage — completely independent of [`crate::code_workbench::CodeWorkbench`].
    pub(super) fn render_bot_canvas_side_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_bot_canvas_side_panel_inner(false, cx)
    }

    /// Renders the Bot Canvas inside the unified multi-modality `Bot Live Stage`
    /// body, filling the stage shell without re-applying outer split width caps
    /// or duplicate window chrome.
    pub(super) fn render_bot_canvas_side_panel_embedded(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_bot_canvas_side_panel_inner(true, cx)
    }

    fn render_bot_canvas_side_panel_inner(
        &mut self,
        embedded: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.bot_shell.canvas_manager.side_panel.clone()?;
        let surface_id = panel.surface_id.clone();
        let meta = panel.meta.clone();
        let is_fullscreen = panel.fullscreen;
        let is_mcp_app = meta.surface.mode == UiSurfaceMode::McpApp;
        let origin_color = if is_mcp_app {
            cx.theme().primary
        } else {
            cx.theme().info
        };
        let revision = meta.surface.revision;

        self.artifact_pin_store.reconcile_revision(
            &surface_id,
            revision,
            artifact_pins::now_pin_timestamp_ms(),
        );
        let studio = self.artifact_pin_store.studio(&surface_id);
        let pin_mode = self.artifact_pin_mode.contains(&surface_id);
        let is_edit_mode = !is_mcp_app && studio.mode == CanvasViewMode::Edit;
        let surface_pins = self.artifact_pin_store.pins(&surface_id).to_vec();
        let active_pin_id = self
            .artifact_active_pin_id
            .as_ref()
            .filter(|(sid, _)| sid == &surface_id)
            .map(|(_, pid)| pid.clone());

        let slot_browser = self
            .bot_shell
            .canvas_manager
            .slots
            .get(&surface_id)
            .map(|slot| slot.surface.clone());
        let error_msg = self
            .bot_shell
            .canvas_manager
            .errors
            .get(&surface_id)
            .cloned();
        let can_export_png = meta
            .surface
            .html_meta
            .as_ref()
            .and_then(|m| m.snapshot_artifact_id.as_ref())
            .is_some();

        let retry_bot_id = meta.bot_id.clone();
        let retry_session_id = meta.session_id.clone();
        let retry_surface = meta.surface.clone();
        let err_ext_session_id = meta.session_id.clone();
        let err_ext_surface = meta.surface.clone();
        let dispatch_pins_surface = meta.surface.clone();

        let studio_target = CanvasStudioTarget {
            surface: meta.surface.clone(),
            session_id: Some(meta.session_id.clone()),
            bot_id: Some(meta.bot_id.clone()),
            for_bot: true,
            viewing_history: false,
            can_export_png,
            allow_height_controls: false,
            resolved_height_px: None,
        };

        let header = h_flex()
            .id("bot-canvas-side-header")
            .w_full()
            .h(px(38.0))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .bg(cx.theme().group_box)
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.75))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::default()
                            .path(if is_mcp_app {
                                "icons/vibex/puzzle.svg"
                            } else {
                                "icons/vibex/layers.svg"
                            })
                            .size(px(13.0))
                            .flex_none()
                            .text_color(origin_color.opacity(0.85)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(meta.surface.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} · v{revision}", meta.origin_label)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .when(!embedded, |bar| {
                        bar.child(
                            Button::new("bot-canvas-side-fullscreen")
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(if is_fullscreen {
                                    IconName::Minimize
                                } else {
                                    IconName::Maximize
                                })
                                .tooltip(if is_fullscreen {
                                    locale::text("Restore split view", "还原分栏", "還原分割檢視")
                                } else {
                                    locale::text("Expand canvas", "展开全屏", "展開全螢幕")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(panel) =
                                        this.bot_shell.canvas_manager.side_panel.as_mut()
                                    {
                                        panel.fullscreen = !panel.fullscreen;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("bot-canvas-side-close")
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Close)
                                .tooltip(locale::text(
                                    "Close side canvas",
                                    "关闭侧边画布",
                                    "關閉側邊畫布",
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_bot_canvas_side_panel(cx);
                                })),
                        )
                    }),
            );

        let studio_bar = div()
            .w_full()
            .flex_none()
            .px_2p5()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.65))
            .bg(cx.theme().group_box)
            .child(self.render_canvas_studio_toolbar(studio_target.clone(), cx));

        let pin_overlay = (!is_edit_mode)
            .then(|| {
                let sid_drop = surface_id.clone();
                let sid_select = surface_id.clone();
                artifact_pins::render_pin_overlay(
                    &surface_id,
                    &surface_pins,
                    pin_mode,
                    active_pin_id.as_deref(),
                    move |pos, this, window, cx| {
                        this.drop_artifact_pin_at(sid_drop.clone(), revision, pos, window, cx);
                    },
                    move |pid, this, window, cx| {
                        this.select_artifact_pin(sid_select.clone(), pid, window, cx);
                    },
                    cx,
                )
            })
            .flatten();

        let pin_tray = {
            let sid_select = surface_id.clone();
            let sid_save = surface_id.clone();
            let sid_resolve = surface_id.clone();
            let sid_delete = surface_id.clone();
            let pin_input = self.artifact_pin_input.clone();
            artifact_pins::render_pin_comments_tray(
                &meta.surface,
                &surface_pins,
                active_pin_id.as_deref(),
                &pin_input,
                move |pid, this, window, cx| {
                    this.select_artifact_pin(sid_select.clone(), pid, window, cx);
                },
                move |pid, this, window, cx| {
                    this.save_artifact_pin_comment(sid_save.clone(), pid, window, cx);
                },
                move |pid, this, cx| {
                    this.toggle_artifact_pin_resolved(sid_resolve.clone(), pid, cx);
                },
                move |pid, this, window, cx| {
                    this.delete_artifact_pin_with_undo(sid_delete.clone(), pid, window, cx);
                },
                move |this, window, cx| {
                    this.dispatch_artifact_pins_to_agent_for(
                        dispatch_pins_surface.clone(),
                        true,
                        window,
                        cx,
                    );
                },
                cx,
            )
        };

        let bounds_cell = self.artifact_pin_store.bounds_cell();
        let bounds_sid = surface_id.clone();

        let body: AnyElement = if is_edit_mode {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p_2()
                .child(self.render_canvas_html_editor(studio_target, cx))
                .into_any_element()
        } else if let Some(browser) = slot_browser {
            let stage = self.render_canvas_responsive_stage(
                &surface_id,
                studio.viewport,
                None,
                browser.into_any_element(),
                cx,
            );
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .p_2()
                .on_prepaint(move |bounds, _, _| {
                    bounds_cell.borrow_mut().insert(bounds_sid.clone(), bounds);
                })
                .child(stage)
                .when_some(pin_overlay, |this, overlay| this.child(overlay))
                .into_any_element()
        } else if let Some(message) = error_msg {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .px_6()
                .gap_3()
                .bg(cx.theme().background)
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(22.0))
                        .text_color(cx.theme().warning),
                )
                .child(
                    div()
                        .max_w(px(360.0))
                        .text_center()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "Could not render interactive canvas",
                            "无法加载交互画布",
                            "無法載入互動畫布",
                        )),
                )
                .child(
                    div()
                        .max_w(px(380.0))
                        .text_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(message),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("bot-canvas-side-retry")
                                .xsmall()
                                .primary()
                                .label(locale::text("Retry", "重试", "重試"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ensure_bot_canvas_loaded(
                                        retry_bot_id.clone(),
                                        retry_session_id.clone(),
                                        retry_surface.clone(),
                                        true,
                                        true,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new("bot-canvas-side-err-external")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Globe)
                                .label(locale::text("Open external", "外部打开", "外部開啟"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_ui_surface_external_for(
                                        err_ext_session_id.clone(),
                                        err_ext_surface.clone(),
                                        true,
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(cx.theme().background)
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "Loading interactive canvas",
                            "正在加载交互画布",
                            "正在載入互動畫布",
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Sandboxed HTML · Offline CSP",
                            "沙箱 HTML · 离线安全策略",
                            "沙箱 HTML · 離線安全策略",
                        )),
                )
                .into_any_element()
        };

        let pin_tray_panel = pin_tray.map(|tray| {
            div()
                .w_full()
                .flex_none()
                .px_3()
                .pb_2p5()
                .bg(cx.theme().group_box)
                .child(tray)
        });

        if embedded {
            return Some(
                v_flex()
                    .id("bot-canvas-side-panel")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .bg(cx.theme().background)
                    .child(header)
                    .child(studio_bar)
                    .child(body)
                    .when_some(pin_tray_panel, |el, tray| el.child(tray))
                    .into_any_element(),
            );
        }

        let mut container = v_flex()
            .id("bot-canvas-side-panel")
            .h_full()
            .min_h_0()
            .min_w(px(BOT_CANVAS_SIDE_MIN_WIDTH_PX))
            .overflow_hidden()
            .bg(cx.theme().background)
            .when(!is_fullscreen, |el| {
                el.border_l_1().border_color(cx.theme().border)
            })
            .child(header)
            .child(studio_bar)
            .child(body)
            .when_some(pin_tray_panel, |el, tray| el.child(tray));

        if is_fullscreen {
            container = container.flex_1().w_full();
        } else {
            let width = self
                .bot_shell
                .canvas_manager
                .side_panel_width_px
                .clamp(BOT_CANVAS_SIDE_MIN_WIDTH_PX, 1080.0);
            container = container
                .w(px(width))
                .max_w(gpui::relative(0.58))
                .flex_none();
        }

        Some(container.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_canvas_resize_guard_locks_on_runaway_growth_and_resets_on_reload() {
        let mut guard = BotCanvasResizeGuard::default();
        let t0 = Instant::now();

        assert_eq!(guard.evaluate(420.0, t0), Some(420.0));
        // Within deadband -> ignored.
        assert_eq!(guard.evaluate(426.0, t0 + Duration::from_millis(100)), None);
        // First genuine grow accepted.
        assert_eq!(
            guard.evaluate(520.0, t0 + Duration::from_millis(200)),
            Some(520.0)
        );
        // Second rapid consecutive grow locks automatic resizing.
        assert_eq!(guard.evaluate(640.0, t0 + Duration::from_millis(400)), None);
        assert!(guard.is_locked());
        assert_eq!(guard.evaluate(760.0, t0 + Duration::from_millis(600)), None);

        guard.reset();
        assert!(!guard.is_locked());
        assert_eq!(
            guard.evaluate(480.0, t0 + Duration::from_millis(800)),
            Some(480.0)
        );
    }

    #[test]
    fn bot_canvas_registry_recovers_from_poisoned_mutex() {
        let mut manager = BotCanvasManager::default();
        let registry = Arc::clone(&manager.native_registry);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = registry.lock().unwrap();
            panic!("intentional poison for bot canvas registry recovery test");
        }));
        assert!(manager.native_registry.is_poisoned());

        manager.side_panel = Some(BotCanvasSidePanelState {
            surface_id: "surf-1".to_string(),
            meta: BotCanvasMeta {
                bot_id: BotId::new(),
                session_id: VibexSessionId::new(),
                workspace_id: WorkspaceId::new(),
                surface: UiSurfacePayload {
                    surface_id: vibex_core::UiSurfaceId::new(),
                    revision: 1,
                    mode: UiSurfaceMode::Html,
                    interaction: vibex_core::UiInteractionMode::Passive,
                    status: vibex_core::UiSurfaceStatus::Active,
                    title: "Canvas".to_string(),
                    subtitle: None,
                    origin_label: String::new(),
                    spec: None,
                    html_meta: None,
                    fallback_markdown: String::new(),
                    pinned: false,
                },
                origin_label: "Agent Canvas".to_string(),
            },
            fullscreen: false,
        });

        manager.sync_native_registry();
        manager.redraw_native_canvas("surf-1");
        let reg = manager
            .native_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(reg.side_panel_surface_id.as_deref(), Some("surf-1"));
    }
}
