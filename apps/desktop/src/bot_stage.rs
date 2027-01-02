//! Unified `Bot Live Stage` companion host for Vibex Bot sessions.
//!
//! Generalizes the pure Bot side-panel pattern from [`super::super::bot_canvas`]
//! into a single zero-IDE companion stage beside `bot-nsh-main`, hosting all
//! four desktop Bot visual modalities on demand:
//! - **Embedded Browser** ([`BrowserSurface`]) — full CDP live panel, address
//!   bar, multi-tab strip, JS dialogs, file choosers, download prompts, and
//!   `browser_request_help` hand-back (`resume_agent_operations`), with
//!   `SourceLocated` explicitly suppressed so Bot sessions never jump to
//!   [`crate::code_workbench::CodeWorkbench`];
//! - **Computer Use** ([`ComputerSurface`]) — docked stage ↔ floating PiP /
//!   full window switching, pause/resume, and 1-click Emergency Stop;
//! - **Phone Control** ([`PhoneSurface`]) — portrait-adapted narrow stage ↔
//!   floating PiP switching, `phone_handoff` hand-back, release, and strict
//!   stop-stream-on-hide;
//! - **Agent Canvas** (`UiSurfaceMode::Html` / `UiSurfaceMode::McpApp`) —
//!   seamless delegation to [`super::super::bot_canvas::BotCanvasManager`].
//!
//! Strictly governed by `docs/specs/surfaces/bot-live-stage.md`.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{
    AccessibleAction, AnyElement, App, AppContext as _, Bounds, Context, DragMoveEvent, Entity,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, Orientation,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_bot_ui::{
    BotDeviceAttentionState, BotDeviceStageCapabilities, BotLiveDeviceControl, BotStageModality,
};
use vibex_browser::{BrowserDownloadState, BrowserServiceEvent, BrowserSessionKey};
use vibex_computer::ComputerServiceEvent;
use vibex_core::{
    BotId, BrowserActionKind, BrowserCaptureQuality, BrowserExecutionSource, BrowserSessionId,
    BrowserTab, BrowserTabId, BrowserTabOwner, ComputerSessionId, ComputerSessionState,
    VibexSessionId,
};
use vibex_desktop_model::{BrowserLinkOpenMode, ComputerPanelMode};
use vibex_phone::{PhoneControlState, PhoneHandoffDirection};

use super::super::VibexWorkbench;
use super::BotSpaceTarget;
use crate::browser_surface::{BrowserSurface, BrowserSurfaceEvent};
use crate::browser_transport::{BrowserTransport, RemoteBrowserTransport};
use crate::computer_surface::{ComputerSurface, ComputerSurfaceEvent};
use crate::gpui_ext::defer_window_removal;
use crate::locale;
use crate::motion::hover_listener;
use crate::phone_surface::{PhoneSurface, PhoneSurfaceEvent};
use crate::resize_seam;
use crate::theme;

pub(super) const BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX: f32 = 360.0;
pub(super) const BOT_STAGE_LANDSCAPE_DEFAULT_WIDTH_PX: f32 = 540.0;
pub(super) const BOT_STAGE_LANDSCAPE_MAX_WIDTH_PX: f32 = 1080.0;
pub(super) const BOT_STAGE_LANDSCAPE_MAX_SHARE: f32 = 0.62;

pub(super) const BOT_STAGE_PORTRAIT_MIN_WIDTH_PX: f32 = 320.0;
pub(super) const BOT_STAGE_PORTRAIT_DEFAULT_WIDTH_PX: f32 = 380.0;
pub(super) const BOT_STAGE_PORTRAIT_MAX_WIDTH_PX: f32 = 640.0;
pub(super) const BOT_STAGE_PORTRAIT_MAX_SHARE: f32 = 0.46;

/// Minimum width preserved for the Bot chat/inspector column when dragging the
/// right companion stage wider (see `docs/specs/surfaces/bot-live-stage.md`).
pub(super) const BOT_STAGE_CHAT_MIN_WIDTH_PX: f32 = 420.0;
const BOT_STAGE_RESIZE_KEYBOARD_STEP_PX: f32 = 24.0;

/// Desktop viewport width threshold below which landscape stages expand to
/// fullscreen instead of cramping the Bot chat stream below ~380 px.
pub(super) const BOT_STAGE_NARROW_WINDOW_THRESHOLD_PX: f32 = 1040.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in super::super) struct BotStageResizeDragState {
    pub modality: BotStageModality,
    pub start_window_x: f32,
    pub start_width: f32,
    pub min_width: f32,
    pub max_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BotStageResizeDrag;

impl Render for BotStageResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Per-Bot-session Embedded Browser state hosted inside [`BotStageManager`].
pub(in super::super) struct BotBrowserSessionState {
    pub browser_session_id: BrowserSessionId,
    pub tabs: Vec<BrowserTab>,
    pub active_tab_id: Option<BrowserTabId>,
    pub surfaces: HashMap<String, Entity<BrowserSurface>>,
    pub surface_subs: HashMap<String, Subscription>,
    pub execution_source: BrowserExecutionSource,
    pub agent_driving: bool,
    pub help_reason: Option<String>,
    pub pending_dialog_tabs: HashSet<String>,
    pub pending_file_chooser_tabs: HashSet<String>,
    pub blocked_download_tabs: HashSet<String>,
}

impl BotBrowserSessionState {
    fn new(browser_session_id: BrowserSessionId) -> Self {
        Self {
            browser_session_id,
            tabs: Vec::new(),
            active_tab_id: None,
            surfaces: HashMap::new(),
            surface_subs: HashMap::new(),
            execution_source: BrowserExecutionSource::User,
            agent_driving: false,
            help_reason: None,
            pending_dialog_tabs: HashSet::new(),
            pending_file_chooser_tabs: HashSet::new(),
            blocked_download_tabs: HashSet::new(),
        }
    }

    fn needs_human(&self) -> Option<String> {
        if let Some(reason) = self.help_reason.as_ref().filter(|r| !r.trim().is_empty()) {
            return Some(reason.clone());
        }
        if !self.pending_dialog_tabs.is_empty() {
            return Some(
                locale::text("Page dialog pending", "页面弹窗待处理", "頁面對話框待處理")
                    .to_string(),
            );
        }
        if !self.pending_file_chooser_tabs.is_empty() {
            return Some(
                locale::text(
                    "File selection required",
                    "页面请求选择文件",
                    "頁面請求選擇檔案",
                )
                .to_string(),
            );
        }
        if !self.blocked_download_tabs.is_empty() {
            return Some(locale::text("Download blocked", "下载已拦截", "下載已攔截").to_string());
        }
        None
    }

    fn active_tab(&self) -> Option<&BrowserTab> {
        self.active_tab_id
            .as_ref()
            .and_then(|id| self.tabs.iter().find(|t| &t.tab_id == id))
            .or_else(|| self.tabs.first())
    }
}

/// Drops an owned Tokio task handle cleanly whenever the owning GPUI task is
/// cancelled or dropped (e.g. during a backend switch).
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Rich file surface docked inside `Bot Live Stage` (`BotStageModality::Document`).
#[derive(Clone)]
pub(in super::super) enum BotDockedDocument {
    Office(Entity<crate::office_surface::OfficeSurface>),
    PdfPending(std::path::PathBuf),
    Pdf(Entity<crate::pdf_surface::PdfSurface>),
    Data(Entity<crate::data_surface::DataSurface>),
    Archive(Entity<crate::archive_surface::ArchiveSurface>),
    Media(Entity<crate::media_surface::MediaSurface>),
    Hex(Entity<crate::hex_surface::HexSurface>),
    LogStream(Entity<crate::log_stream_surface::LogStreamSurface>),
}

impl BotDockedDocument {
    pub(super) fn release_resources(&self, cx: &mut App) {
        match self {
            Self::Office(s) => s.update(cx, |s, cx| s.release_resources(cx)),
            Self::PdfPending(_) | Self::Pdf(_) => {}
            Self::Data(s) => s.update(cx, |s, cx| s.release_resources(cx)),
            Self::Archive(s) => s.update(cx, |s, cx| s.release_resources(cx)),
            Self::Media(s) => s.update(cx, |s, cx| s.release_resources(cx)),
            Self::Hex(s) => s.update(cx, |s, cx| s.release_resources(cx)),
            Self::LogStream(s) => s.update(cx, |s, cx| s.release_resources(cx)),
        }
    }

    pub(in crate::app) fn notify_locale_changed(&self, cx: &mut App) {
        match self {
            Self::Office(s) => s.update(cx, |_, cx| cx.notify()),
            Self::Pdf(s) => s.update(cx, |_, cx| cx.notify()),
            Self::PdfPending(_) => {}
            Self::Data(s) => s.update(cx, |_, cx| cx.notify()),
            Self::Archive(s) => s.update(cx, |_, cx| cx.notify()),
            Self::Media(s) => s.update(cx, |_, cx| cx.notify()),
            Self::Hex(s) => s.update(cx, |_, cx| cx.notify()),
            Self::LogStream(s) => s.update(cx, |_, cx| cx.notify()),
        }
    }

    pub(super) fn render_element(&self) -> AnyElement {
        match self {
            Self::Office(s) => s.clone().into_any_element(),
            Self::Pdf(s) => s.clone().into_any_element(),
            Self::PdfPending(_) => div().flex_1().into_any_element(),
            Self::Data(s) => s.clone().into_any_element(),
            Self::Archive(s) => s.clone().into_any_element(),
            Self::Media(s) => s.clone().into_any_element(),
            Self::Hex(s) => s.clone().into_any_element(),
            Self::LogStream(s) => s.clone().into_any_element(),
        }
    }
}

/// Unified state manager for the desktop `Bot Live Stage` companion pane.
pub(in super::super) struct BotStageManager {
    pub open: bool,
    pub fullscreen: bool,
    pub active_modality: Option<BotStageModality>,
    pub active_modality_by_bot: HashMap<BotId, BotStageModality>,
    pub landscape_width_px: f32,
    pub portrait_width_px: f32,
    pub container_width_px: Rc<Cell<f32>>,
    pub resize_drag: Option<BotStageResizeDragState>,
    pub auto_open_on_control: bool,

    // Embedded Browser state per Bot direct session.
    pub browser_sessions: HashMap<VibexSessionId, BotBrowserSessionState>,
    pub browser_session_to_agent: HashMap<BrowserSessionId, VibexSessionId>,
    pub browser_tab_to_agent: HashMap<BrowserTabId, VibexSessionId>,
    pub browser_opening_sessions: HashSet<VibexSessionId>,
    pub browser_file_picker_task: Option<Task<()>>,

    // Computer Use tracking & docked/floating surfaces owned by Bot stage.
    pub computer_active_sessions: HashSet<VibexSessionId>,
    pub computer_paused_sessions: HashSet<VibexSessionId>,
    pub computer_target_by_session: HashMap<VibexSessionId, String>,
    pub computer_session_by_agent: HashMap<VibexSessionId, ComputerSessionId>,
    pub docked_computer: Option<(Option<VibexSessionId>, Entity<ComputerSurface>)>,
    pub docked_computer_sub: Option<Subscription>,
    pub floating_computer_window: Option<gpui::AnyWindowHandle>,
    pub floating_computer_open_task: Option<Task<()>>,

    // Phone Control docked/floating surfaces owned by Bot stage.
    pub docked_phone: Option<(String, Entity<PhoneSurface>)>,
    pub docked_phone_sub: Option<Subscription>,
    pub floating_phone_window: Option<gpui::AnyWindowHandle>,
    pub floating_phone_device_id: Option<String>,
    pub floating_phone_open_task: Option<Task<()>>,
    /// Remote phone projections cached by the remote polling bridge when not
    /// attached to an in-process runtime.
    pub remote_phone_devices: Vec<vibex_core::PhoneDeviceInfo>,
    pub remote_phone_leases: Vec<vibex_core::PhoneActiveLeaseSnapshot>,

    // Generalized rich document & file surface docked per Bot inside Bot Live Stage
    // (Office, PDF, DataTable, Archive, Media, Hex Binary, Large Log Stream).
    pub docked_document: Option<(BotId, String, BotDockedDocument)>,
    pub docked_document_sub: Option<Subscription>,
    pub document_target_by_bot: HashMap<BotId, (String, usize)>,

    // Live runtime event bridge handles (idempotent per attached authority).
    pub attached_runtime_ptr: Option<usize>,
    pub attached_authority_generation: Option<u64>,
    pub browser_event_task: Option<Task<()>>,
    pub computer_event_task: Option<Task<()>>,
    pub phone_lease_task: Option<Task<()>>,
    pub office_event_task: Option<Task<()>>,
}

impl Default for BotStageManager {
    fn default() -> Self {
        Self {
            open: false,
            fullscreen: false,
            active_modality: None,
            active_modality_by_bot: HashMap::new(),
            landscape_width_px: BOT_STAGE_LANDSCAPE_DEFAULT_WIDTH_PX,
            portrait_width_px: BOT_STAGE_PORTRAIT_DEFAULT_WIDTH_PX,
            container_width_px: Rc::new(Cell::new(0.0)),
            resize_drag: None,
            auto_open_on_control: false,
            browser_sessions: HashMap::new(),
            browser_session_to_agent: HashMap::new(),
            browser_tab_to_agent: HashMap::new(),
            browser_opening_sessions: HashSet::new(),
            browser_file_picker_task: None,
            computer_active_sessions: HashSet::new(),
            computer_paused_sessions: HashSet::new(),
            computer_target_by_session: HashMap::new(),
            computer_session_by_agent: HashMap::new(),
            docked_computer: None,
            docked_computer_sub: None,
            floating_computer_window: None,
            floating_computer_open_task: None,
            docked_phone: None,
            docked_phone_sub: None,
            floating_phone_window: None,
            floating_phone_device_id: None,
            floating_phone_open_task: None,
            remote_phone_devices: Vec::new(),
            remote_phone_leases: Vec::new(),
            docked_document: None,
            docked_document_sub: None,
            document_target_by_bot: HashMap::new(),
            attached_runtime_ptr: None,
            attached_authority_generation: None,
            browser_event_task: None,
            computer_event_task: None,
            phone_lease_task: None,
            office_event_task: None,
        }
    }
}

impl BotStageManager {
    pub(in super::super) fn activate_canvas_for_bot(&mut self, bot_id: &BotId) {
        self.open = true;
        self.active_modality = Some(BotStageModality::Canvas);
        self.active_modality_by_bot
            .insert(bot_id.clone(), BotStageModality::Canvas);
    }

    pub(in super::super) fn is_fullscreen(&self) -> bool {
        self.open && self.fullscreen
    }

    pub(in super::super) fn reset_for_backend_switch(&mut self) {
        self.open = false;
        self.fullscreen = false;
        self.active_modality = None;
        self.active_modality_by_bot.clear();
        self.resize_drag = None;
        self.browser_sessions.clear();
        self.browser_session_to_agent.clear();
        self.browser_tab_to_agent.clear();
        self.browser_opening_sessions.clear();
        self.browser_file_picker_task = None;
        self.computer_active_sessions.clear();
        self.computer_paused_sessions.clear();
        self.computer_target_by_session.clear();
        self.computer_session_by_agent.clear();
        self.docked_computer = None;
        self.docked_computer_sub = None;
        self.floating_computer_open_task = None;
        self.docked_phone = None;
        self.docked_phone_sub = None;
        self.floating_phone_device_id = None;
        self.floating_phone_open_task = None;
        self.remote_phone_devices.clear();
        self.remote_phone_leases.clear();
        self.docked_document = None;
        self.docked_document_sub = None;
        self.document_target_by_bot.clear();
        self.attached_runtime_ptr = None;
        self.attached_authority_generation = None;
        self.browser_event_task = None;
        self.computer_event_task = None;
        self.phone_lease_task = None;
        self.office_event_task = None;
    }

    pub(super) fn resolve_width_px(&self, modality: BotStageModality) -> f32 {
        match modality {
            BotStageModality::Phone => self.portrait_width_px.clamp(
                BOT_STAGE_PORTRAIT_MIN_WIDTH_PX,
                BOT_STAGE_PORTRAIT_MAX_WIDTH_PX,
            ),
            BotStageModality::Browser
            | BotStageModality::Computer
            | BotStageModality::Canvas
            | BotStageModality::Document => self.landscape_width_px.clamp(
                BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX,
                BOT_STAGE_LANDSCAPE_MAX_WIDTH_PX,
            ),
        }
    }

    pub(super) fn set_width_px(&mut self, modality: BotStageModality, width_px: f32) {
        match modality {
            BotStageModality::Phone => {
                self.portrait_width_px = width_px.clamp(
                    BOT_STAGE_PORTRAIT_MIN_WIDTH_PX,
                    BOT_STAGE_PORTRAIT_MAX_WIDTH_PX,
                );
            }
            BotStageModality::Browser
            | BotStageModality::Computer
            | BotStageModality::Canvas
            | BotStageModality::Document => {
                self.landscape_width_px = width_px.clamp(
                    BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX,
                    BOT_STAGE_LANDSCAPE_MAX_WIDTH_PX,
                );
            }
        }
    }

    pub(super) fn reset_width_px(&mut self, modality: BotStageModality) {
        match modality {
            BotStageModality::Phone => {
                self.portrait_width_px = BOT_STAGE_PORTRAIT_DEFAULT_WIDTH_PX;
            }
            BotStageModality::Browser
            | BotStageModality::Computer
            | BotStageModality::Canvas
            | BotStageModality::Document => {
                self.landscape_width_px = BOT_STAGE_LANDSCAPE_DEFAULT_WIDTH_PX;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn adjust_width_px(&mut self, modality: BotStageModality, delta_px: f32) {
        let next = self.resolve_width_px(modality) + delta_px;
        self.set_width_px(modality, next);
    }

    fn apply_computer_service_event(
        &mut self,
        event: &ComputerServiceEvent,
        is_bot_session: impl Fn(&VibexSessionId) -> bool,
    ) -> BotComputerEventOutcome {
        match event {
            ComputerServiceEvent::AgentSessionStarted {
                session_id,
                agent_session_id,
            } => {
                if !is_bot_session(agent_session_id) {
                    return BotComputerEventOutcome::Ignored;
                }
                self.computer_session_by_agent
                    .insert(agent_session_id.clone(), session_id.clone());
                self.computer_active_sessions
                    .insert(agent_session_id.clone());
                self.computer_paused_sessions.remove(agent_session_id);
                BotComputerEventOutcome::AgentSessionStarted {
                    session_id: session_id.clone(),
                    agent_session_id: agent_session_id.clone(),
                }
            }
            ComputerServiceEvent::AgentControlChanged {
                agent_session_id,
                active,
            } => {
                if !is_bot_session(agent_session_id) {
                    return BotComputerEventOutcome::Ignored;
                }
                if *active {
                    self.computer_active_sessions
                        .insert(agent_session_id.clone());
                    self.computer_paused_sessions.remove(agent_session_id);
                } else {
                    // Only clear the active flag here: `pause()` and disconnect
                    // policy emit `Paused` -> `SessionChanged(Paused*)` ->
                    // `AgentControlChanged(false)`, so keeping
                    // `computer_paused_sessions` intact preserves the paused
                    // Resume bar until `Stopped` / `Ended` / `Resumed`.
                    self.computer_active_sessions.remove(agent_session_id);
                }
                BotComputerEventOutcome::Updated
            }
            ComputerServiceEvent::SessionChanged(session) => {
                let Some(agent_sid) = session.agent_session_id.as_ref() else {
                    return BotComputerEventOutcome::Ignored;
                };
                if !is_bot_session(agent_sid) {
                    return BotComputerEventOutcome::Ignored;
                }
                self.computer_session_by_agent
                    .insert(agent_sid.clone(), session.session_id.clone());
                if let Some(target) = session.target.as_ref() {
                    let label = if !target.display_name.trim().is_empty() {
                        target.display_name.clone()
                    } else {
                        target.app_id.clone()
                    };
                    self.computer_target_by_session
                        .insert(agent_sid.clone(), label);
                }
                // `ensure_session` / `adopt_session` emit `SessionChanged(Running)`
                // during MCP `tools/list` token resolution before the Agent ever
                // runs a computer-use tool (for example when a newly created Bot
                // starts up to send its initial greeting). Never promote an
                // unannounced session into active/paused computer control here;
                // genuine activation always arrives via `AgentSessionStarted`,
                // `AgentControlChanged { active: true }`, or `InitialActive`.
                let was_tracked = self.computer_active_sessions.contains(agent_sid)
                    || self.computer_paused_sessions.contains(agent_sid);
                match session.state {
                    ComputerSessionState::PausedByUser | ComputerSessionState::PausedOffline => {
                        if was_tracked {
                            self.computer_active_sessions.remove(agent_sid);
                            self.computer_paused_sessions.insert(agent_sid.clone());
                        }
                    }
                    ComputerSessionState::Running => {
                        if self.computer_paused_sessions.remove(agent_sid) {
                            self.computer_active_sessions.insert(agent_sid.clone());
                        }
                    }
                    ComputerSessionState::StoppedByUser | ComputerSessionState::Ended => {
                        self.computer_active_sessions.remove(agent_sid);
                        self.computer_paused_sessions.remove(agent_sid);
                    }
                }
                if was_tracked {
                    BotComputerEventOutcome::Updated
                } else {
                    BotComputerEventOutcome::Ignored
                }
            }
            ComputerServiceEvent::Paused { session_id, .. } => {
                let Some(agent_sid) = self
                    .computer_session_by_agent
                    .iter()
                    .find(|(_, cid)| *cid == session_id)
                    .map(|(aid, _)| aid.clone())
                else {
                    return BotComputerEventOutcome::Ignored;
                };
                if self.computer_active_sessions.remove(&agent_sid)
                    || self.computer_paused_sessions.contains(&agent_sid)
                {
                    self.computer_paused_sessions.insert(agent_sid);
                    BotComputerEventOutcome::Updated
                } else {
                    BotComputerEventOutcome::Ignored
                }
            }
            ComputerServiceEvent::Resumed { session_id } => {
                let Some(agent_sid) = self
                    .computer_session_by_agent
                    .iter()
                    .find(|(_, cid)| *cid == session_id)
                    .map(|(aid, _)| aid.clone())
                else {
                    return BotComputerEventOutcome::Ignored;
                };
                if self.computer_paused_sessions.remove(&agent_sid) {
                    self.computer_active_sessions.insert(agent_sid);
                    BotComputerEventOutcome::Updated
                } else {
                    BotComputerEventOutcome::Ignored
                }
            }
            ComputerServiceEvent::Stopped { session_id, .. } => {
                let Some(agent_sid) = self
                    .computer_session_by_agent
                    .iter()
                    .find(|(_, cid)| *cid == session_id)
                    .map(|(aid, _)| aid.clone())
                else {
                    return BotComputerEventOutcome::Ignored;
                };
                let changed = self.computer_active_sessions.remove(&agent_sid)
                    | self.computer_paused_sessions.remove(&agent_sid);
                if changed {
                    BotComputerEventOutcome::Updated
                } else {
                    BotComputerEventOutcome::Ignored
                }
            }
            ComputerServiceEvent::Action(_)
            | ComputerServiceEvent::Frame(_)
            | ComputerServiceEvent::Availability(_)
            | ComputerServiceEvent::ApprovalsInvalidated { .. }
            | ComputerServiceEvent::LoopWarning { .. } => BotComputerEventOutcome::Ignored,
        }
    }
}

enum BotComputerEventOutcome {
    Ignored,
    Updated,
    AgentSessionStarted {
        session_id: ComputerSessionId,
        agent_session_id: VibexSessionId,
    },
}

pub(super) fn bot_stage_min_width_px(modality: BotStageModality) -> f32 {
    match modality {
        BotStageModality::Phone => BOT_STAGE_PORTRAIT_MIN_WIDTH_PX,
        BotStageModality::Browser
        | BotStageModality::Computer
        | BotStageModality::Canvas
        | BotStageModality::Document => BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX,
    }
}

pub(super) fn bot_stage_max_share(modality: BotStageModality) -> f32 {
    match modality {
        BotStageModality::Phone => BOT_STAGE_PORTRAIT_MAX_SHARE,
        BotStageModality::Browser
        | BotStageModality::Computer
        | BotStageModality::Canvas
        | BotStageModality::Document => BOT_STAGE_LANDSCAPE_MAX_SHARE,
    }
}

/// Computes `(min_width, max_width)` for the right-side `Bot Live Stage` pane
/// inside `bot-nsh-main`, capping it by both the orientation max share and the
/// minimum readable Bot chat column width.
pub(super) fn bot_stage_width_limits(
    modality: BotStageModality,
    container_width_px: f32,
) -> (f32, f32) {
    let min_w = bot_stage_min_width_px(modality);
    let hard_max = match modality {
        BotStageModality::Phone => BOT_STAGE_PORTRAIT_MAX_WIDTH_PX,
        BotStageModality::Browser
        | BotStageModality::Computer
        | BotStageModality::Canvas
        | BotStageModality::Document => BOT_STAGE_LANDSCAPE_MAX_WIDTH_PX,
    };
    if !container_width_px.is_finite() || container_width_px <= 1.0 {
        return (min_w, hard_max);
    }
    let share_max = (container_width_px * bot_stage_max_share(modality)).floor();
    let chat_preserving_max = (container_width_px - BOT_STAGE_CHAT_MIN_WIDTH_PX).floor();
    let effective_max = hard_max.min(share_max).min(chat_preserving_max).max(min_w);
    (min_w, effective_max)
}

pub(super) fn resized_bot_stage_width(
    start_width: f32,
    start_window_x: f32,
    window_x: f32,
    min_width: f32,
    max_width: f32,
) -> f32 {
    (start_width - (window_x - start_window_x))
        .round()
        .clamp(min_width, max_width)
}

/// Returns `true` when the desktop viewport is narrow enough that a landscape
/// companion stage (Browser / Agent Canvas) should auto-expand to fullscreen so
/// the Bot chat stream is never crushed below ~380 px.
pub(super) fn should_force_narrow_fullscreen(
    viewport_width_px: f32,
    modality: BotStageModality,
) -> bool {
    viewport_width_px > 1.0
        && viewport_width_px < BOT_STAGE_NARROW_WINDOW_THRESHOLD_PX
        && matches!(
            modality,
            BotStageModality::Browser | BotStageModality::Canvas | BotStageModality::Document
        )
}

/// Whether a web link clicked inside Bot Space should open in `Bot Live Stage`'s
/// embedded browser rather than going directly to the local default application.
pub(super) fn should_open_bot_web_link_in_stage(
    link_open_mode: BrowserLinkOpenMode,
    has_direct_bot_session: bool,
    has_local_browser_runtime: bool,
    has_window_handle: bool,
) -> bool {
    link_open_mode.uses_embedded_browser()
        && has_direct_bot_session
        && has_local_browser_runtime
        && has_window_handle
}

/// Extracts a concise user-facing label from a [`BrowserTab`] (host or title).
pub(super) fn browser_tab_display_title(tab: &BrowserTab) -> String {
    let title = tab.title.trim();
    if !title.is_empty() && !title.eq_ignore_ascii_case("about:blank") {
        return title.to_string();
    }
    let url = tab.url.trim();
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        let host = rest.split('/').next().unwrap_or(rest).trim();
        if !host.is_empty() {
            return host.to_string();
        }
    }
    if !url.is_empty() && !url.eq_ignore_ascii_case("about:blank") {
        return url.to_string();
    }
    locale::text("New tab", "新标签页", "新分頁").to_string()
}

impl VibexWorkbench {
    pub(in super::super) fn bot_stage_is_fullscreen(&self) -> bool {
        self.bot_shell.stage_manager.is_fullscreen()
            || self.bot_shell.canvas_manager.side_panel_is_fullscreen()
    }

    pub(in super::super) fn bot_stage_is_effective_fullscreen(
        &self,
        viewport_width_px: f32,
    ) -> bool {
        if self.bot_stage_is_fullscreen() {
            return true;
        }
        if self.bot_shell.stage_manager.open
            && let Some(modality) = self.bot_shell.stage_manager.active_modality
        {
            return should_force_narrow_fullscreen(viewport_width_px, modality);
        }
        false
    }

    pub(in super::super) fn adjust_bot_stage_width(
        &mut self,
        modality: BotStageModality,
        delta_px: f32,
        cx: &mut Context<Self>,
    ) {
        let container_w = self.bot_shell.stage_manager.container_width_px.get();
        let (min_w, max_w) = bot_stage_width_limits(modality, container_w);
        let current = self
            .bot_shell
            .stage_manager
            .resolve_width_px(modality)
            .clamp(min_w, max_w);
        let next = (current + delta_px).round().clamp(min_w, max_w);
        if (next - current).abs() < f32::EPSILON {
            return;
        }
        self.bot_shell.stage_manager.set_width_px(modality, next);
        cx.notify();
    }

    pub(in super::super) fn update_bot_stage_resize(
        &mut self,
        window_x: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.bot_shell.stage_manager.resize_drag else {
            return;
        };
        let next = resized_bot_stage_width(
            drag.start_width,
            drag.start_window_x,
            window_x,
            drag.min_width,
            drag.max_width,
        );
        let current = self.bot_shell.stage_manager.resolve_width_px(drag.modality);
        if (next - current).abs() < f32::EPSILON {
            return;
        }
        self.bot_shell
            .stage_manager
            .set_width_px(drag.modality, next);
        cx.notify();
    }

    pub(in super::super) fn finish_bot_stage_resize(&mut self, cx: &mut Context<Self>) {
        if self.bot_shell.stage_manager.resize_drag.take().is_some() {
            cx.notify();
        }
    }

    fn current_direct_bot_and_session(&self) -> Option<(BotId, Option<VibexSessionId>)> {
        let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.as_ref() else {
            return None;
        };
        let sid = self.active_bot_direct_session_id();
        Some((bot_id.clone(), sid))
    }

    fn bot_stage_browser_available(&self) -> bool {
        self.local_authority().is_some()
            || self.backend.as_ref().is_some_and(|facade| {
                facade
                    .capabilities()
                    .browser
                    .supports(vibex_backend::BackendOperation::BrowserFrameSubscribe)
            })
    }

    fn bot_stage_computer_available(&self) -> bool {
        (self.computer_runtime.is_some() && self.computer_tokio.is_some())
            || self.backend.as_ref().is_some_and(|facade| {
                facade
                    .capabilities()
                    .computer
                    .supports(vibex_backend::BackendOperation::ComputerStream)
            })
    }

    fn bot_stage_phone_available(&self) -> bool {
        self.local_authority().is_some()
            || self.backend.as_ref().is_some_and(|facade| {
                facade
                    .capabilities()
                    .phone
                    .supports(vibex_backend::BackendOperation::PhoneStream)
            })
    }

    fn bot_phone_active_lease_for_session(
        &self,
        agent_session_id: &str,
    ) -> Option<vibex_core::PhoneActiveLeaseSnapshot> {
        if let Some(runtime) = self.local_authority() {
            return runtime.phone().active_lease_for_session(agent_session_id);
        }
        self.bot_shell
            .stage_manager
            .remote_phone_leases
            .iter()
            .find(|lease| lease.agent_session_id == agent_session_id)
            .cloned()
    }

    fn bot_phone_device_summaries(&self) -> Vec<vibex_core::PhoneDeviceInfo> {
        if let Some(runtime) = self.local_authority() {
            return runtime.phone().device_summaries();
        }
        self.bot_shell.stage_manager.remote_phone_devices.clone()
    }

    /// Idempotently attaches Browser, Computer, and Phone live event bridges
    /// for Bot mode on both local (in-process broadcast) and remote (Remote v2
    /// polling) authorities.
    pub(in super::super) fn ensure_bot_device_event_bridges(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.local_authority() else {
            self.ensure_remote_bot_device_event_bridges(window, cx);
            return;
        };
        let ptr = Arc::as_ptr(&runtime) as usize;
        if self.bot_shell.stage_manager.attached_runtime_ptr == Some(ptr)
            && self.bot_shell.stage_manager.browser_event_task.is_some()
        {
            return;
        }
        self.bot_shell.stage_manager.attached_runtime_ptr = Some(ptr);
        self.bot_shell.stage_manager.attached_authority_generation =
            Some(self.authority_generation);

        let tokio = gpui_tokio::Tokio::handle(cx);

        // 1. Embedded Browser live event bridge (tabs, dialogs, file choosers,
        //    downloads, request_help actions, and session execution source).
        //    All `BrowserService` calls run inside the Tokio runtime because
        //    `vibex-browser` uses Tokio processes (`pidfd_reaper`) and timers.
        {
            enum BrowserBridgeMsg {
                InitialActive(Vec<VibexSessionId>),
                Event(BrowserServiceEvent),
            }
            let service = runtime.browser().service().clone();
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<BrowserBridgeMsg>();
            let pump = AbortOnDrop(tokio.spawn(async move {
                let mut sub = service.subscribe();
                let initial_active = service.active_agent_control_sessions().await;
                if tx
                    .unbounded_send(BrowserBridgeMsg::InitialActive(initial_active))
                    .is_err()
                {
                    return;
                }
                loop {
                    match sub.recv().await {
                        Ok(event) => {
                            if tx.unbounded_send(BrowserBridgeMsg::Event(event)).is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }));
            self.bot_shell.stage_manager.browser_event_task =
                Some(cx.spawn_in(window, async move |this, cx| {
                    let _pump = pump;
                    while let Some(msg) = rx.next().await {
                        let alive = this.update_in(cx, |wb, window, cx| match msg {
                            BrowserBridgeMsg::InitialActive(initial_active) => {
                                for sid in initial_active {
                                    if wb.bot_shell.session_to_bot.contains_key(&sid) {
                                        wb.refresh_bot_browser_session_for_agent(sid, window, cx);
                                    }
                                }
                            }
                            BrowserBridgeMsg::Event(event) => {
                                wb.handle_bot_browser_service_event(event, window, cx);
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
        }

        // 2. Computer Use live event bridge for Bot sessions (pumped on Tokio).
        {
            enum ComputerBridgeMsg {
                InitialActive(Vec<VibexSessionId>),
                Event(ComputerServiceEvent),
            }
            let service = runtime.computer().service().clone();
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<ComputerBridgeMsg>();
            let pump = AbortOnDrop(tokio.spawn(async move {
                let mut sub = service.subscribe();
                let initial_ids = service.active_agent_control_sessions().await;
                if tx
                    .unbounded_send(ComputerBridgeMsg::InitialActive(initial_ids))
                    .is_err()
                {
                    return;
                }
                loop {
                    match sub.recv().await {
                        Ok(event) => {
                            if tx.unbounded_send(ComputerBridgeMsg::Event(event)).is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }));
            self.bot_shell.stage_manager.computer_event_task =
                Some(cx.spawn(async move |this, cx| {
                    let _pump = pump;
                    while let Some(msg) = rx.next().await {
                        let alive = this.update(cx, |wb, cx| match msg {
                            ComputerBridgeMsg::InitialActive(initial_ids) => {
                                for sid in initial_ids {
                                    if wb.bot_shell.session_to_bot.contains_key(&sid) {
                                        wb.bot_shell
                                            .stage_manager
                                            .computer_active_sessions
                                            .insert(sid);
                                    }
                                }
                                cx.notify();
                            }
                            ComputerBridgeMsg::Event(event) => {
                                wb.handle_bot_computer_service_event(event, cx);
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
        }

        // 3. Phone Control lease bridge for Bot sessions (pumped on Tokio).
        {
            let phone = runtime.phone();
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<()>();
            let pump = AbortOnDrop(tokio.spawn(async move {
                let mut revisions = phone.subscribe_leases();
                while revisions.changed().await.is_ok() {
                    if tx.unbounded_send(()).is_err() {
                        break;
                    }
                }
            }));
            self.bot_shell.stage_manager.phone_lease_task =
                Some(cx.spawn(async move |this, cx| {
                    let _pump = pump;
                    while rx.next().await.is_some() {
                        let alive = this.update(cx, |wb, cx| {
                            // Auto-open phone view if a Bot lease entered UserTakeover
                            // (`phone_handoff(to_user)`) and the user is viewing that Bot.
                            wb.maybe_surface_bot_phone_handoff(cx);
                            cx.notify();
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
        }

        // 4. Office proposal & deliverable session updates inside Bot home workspaces.
        if let Some(facade) = self.backend.clone() {
            self.start_bot_office_update_bridge(facade, cx);
        }
    }

    fn ensure_remote_bot_device_event_bridges(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let generation = self.authority_generation;
        if self.bot_shell.stage_manager.attached_authority_generation == Some(generation)
            && (self.bot_shell.stage_manager.browser_event_task.is_some()
                || self.bot_shell.stage_manager.computer_event_task.is_some()
                || self.bot_shell.stage_manager.phone_lease_task.is_some())
        {
            return;
        }
        self.bot_shell.stage_manager.attached_runtime_ptr = None;
        self.bot_shell.stage_manager.attached_authority_generation = Some(generation);
        let caps = facade.capabilities();
        let tokio = gpui_tokio::Tokio::handle(cx);

        if caps
            .browser
            .supports(vibex_backend::BackendOperation::BrowserSessionList)
        {
            let browser = facade.browser().clone();
            let tokio_b = tokio.clone();
            self.bot_shell.stage_manager.browser_event_task =
                Some(cx.spawn_in(window, async move |this, cx| {
                    loop {
                        let browser_call = browser.clone();
                        let active = tokio_b
                            .spawn(async move {
                                browser_call.active_browser_agent_control_sessions().await
                            })
                            .await;
                        if let Ok(Ok(active_sids)) = active {
                            let active_set: HashSet<VibexSessionId> =
                                active_sids.into_iter().collect();
                            let keep = this
                                .update_in(cx, |wb, window, cx| {
                                    if wb.authority_generation != generation {
                                        return false;
                                    }
                                    for sid in &active_set {
                                        if wb.bot_shell.session_to_bot.contains_key(sid) {
                                            wb.refresh_bot_browser_session_for_agent(
                                                sid.clone(),
                                                window,
                                                cx,
                                            );
                                        }
                                    }
                                    for (sid, state) in
                                        wb.bot_shell.stage_manager.browser_sessions.iter_mut()
                                    {
                                        state.agent_driving = active_set.contains(sid);
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !keep {
                                break;
                            }
                        }
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(3))
                            .await;
                    }
                }));
        }

        if caps
            .computer
            .supports(vibex_backend::BackendOperation::ComputerRead)
        {
            let computer = facade.computer().clone();
            let tokio_c = tokio.clone();
            self.bot_shell.stage_manager.computer_event_task =
                Some(cx.spawn(async move |this, cx| {
                    loop {
                        let computer_call = computer.clone();
                        let active = tokio_c
                            .spawn(async move {
                                computer_call.active_computer_agent_control_sessions().await
                            })
                            .await;
                        if let Ok(Ok(active_ids)) = active {
                            let keep = this
                                .update(cx, |wb, cx| {
                                    if wb.authority_generation != generation {
                                        return false;
                                    }
                                    let next: HashSet<VibexSessionId> = active_ids
                                        .into_iter()
                                        .filter(|sid| wb.bot_shell.session_to_bot.contains_key(sid))
                                        .collect();
                                    if wb.bot_shell.stage_manager.computer_active_sessions != next {
                                        wb.bot_shell.stage_manager.computer_active_sessions = next;
                                        cx.notify();
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !keep {
                                break;
                            }
                        }
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(3))
                            .await;
                    }
                }));
        }

        if caps
            .phone
            .supports(vibex_backend::BackendOperation::PhoneRead)
        {
            let phone = facade.phone().clone();
            let tokio_p = tokio.clone();
            self.bot_shell.stage_manager.phone_lease_task =
                Some(cx.spawn(async move |this, cx| {
                    loop {
                        let phone_call = phone.clone();
                        let snapshot = tokio_p
                            .spawn(async move {
                                let devices =
                                    phone_call.list_phone_devices().await.unwrap_or_default();
                                let leases = phone_call
                                    .list_phone_active_leases()
                                    .await
                                    .unwrap_or_default();
                                (devices, leases)
                            })
                            .await;
                        if let Ok((devices, leases)) = snapshot {
                            let keep = this
                                .update(cx, |wb, cx| {
                                    if wb.authority_generation != generation {
                                        return false;
                                    }
                                    let changed = wb.bot_shell.stage_manager.remote_phone_devices
                                        != devices
                                        || wb.bot_shell.stage_manager.remote_phone_leases != leases;
                                    if changed {
                                        wb.bot_shell.stage_manager.remote_phone_devices = devices;
                                        wb.bot_shell.stage_manager.remote_phone_leases = leases;
                                        wb.maybe_surface_bot_phone_handoff(cx);
                                        cx.notify();
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !keep {
                                break;
                            }
                        }
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(3))
                            .await;
                    }
                }));
        }

        self.start_bot_office_update_bridge(facade, cx);
    }

    fn start_bot_office_update_bridge(
        &mut self,
        facade: vibex_backend::BackendFacade,
        cx: &mut Context<Self>,
    ) {
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<vibex_core::OfficeDocumentSnapshot>();
        let pump = gpui_tokio::Tokio::spawn(cx, async move {
            let Ok(mut sub) = facade.office().subscribe_office_updates() else {
                return;
            };
            while let Ok(Some(snap)) = sub.next().await {
                if tx.unbounded_send(snap).is_err() {
                    break;
                }
            }
        });
        self.bot_shell.stage_manager.office_event_task = Some(cx.spawn(async move |this, cx| {
            let _pump = pump;
            while let Some(snap) = rx.next().await {
                let alive = this.update(cx, |wb, cx| {
                    wb.on_bot_office_session_snapshot(snap, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn on_bot_office_session_snapshot(
        &mut self,
        snap: vibex_core::OfficeDocumentSnapshot,
        cx: &mut Context<Self>,
    ) {
        let Some(doc_path) = snap.path.as_deref().filter(|p| !p.trim().is_empty()) else {
            return;
        };
        let Some(active_bot_id) = self.active_direct_bot_id() else {
            return;
        };
        let Some(home_dir) = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| m.bot_id == active_bot_id)
            .map(|m| m.home_dir.clone())
        else {
            return;
        };
        let home_norm = home_dir.trim_end_matches(['/', '\\']);
        if home_norm.is_empty() || !doc_path.starts_with(home_norm) {
            return;
        }
        let pending = snap
            .proposals
            .iter()
            .filter(|p| p.status == vibex_core::OfficeProposalStatus::Pending)
            .count();
        self.bot_shell
            .stage_manager
            .document_target_by_bot
            .insert(active_bot_id.clone(), (doc_path.to_owned(), pending));

        // Per `docs/specs/surfaces/office.md` §2.3: routine background `office_open`/`office_read`
        // stay quiet; auto-open `Bot Live Stage` when pending human-review proposals arrive!
        if pending > 0 {
            self.open_bot_document_in_stage(active_bot_id, doc_path.to_owned(), cx);
        } else {
            cx.notify();
        }
    }

    pub(in super::super) fn open_bot_document_in_stage(
        &mut self,
        bot_id: BotId,
        target_path: String,
        cx: &mut Context<Self>,
    ) {
        let already_docked = self
            .bot_shell
            .stage_manager
            .docked_document
            .as_ref()
            .is_some_and(|(bid, p, _)| bid == &bot_id && p == &target_path);

        if !already_docked {
            if let Some((_, _, old_doc)) = self.bot_shell.stage_manager.docked_document.take() {
                old_doc.release_resources(cx);
            }
            self.bot_shell.stage_manager.docked_document_sub = None;

            let local_file = {
                let candidate = std::path::PathBuf::from(&target_path);
                candidate.is_file().then_some(candidate)
            };
            let preview_kind = vibex_desktop_model::content_preview_kind_for_path(&target_path);
            let is_large_text = local_file
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .is_some_and(|m| m.len() > vibex_core::LARGE_TEXT_STREAM_THRESHOLD_BYTES);

            let (doc, sub) = match preview_kind {
                vibex_desktop_model::ContentPreviewKind::Office => {
                    let surface = if let Some(facade) = self.backend.clone() {
                        let req_path = target_path.clone();
                        cx.new(|cx| {
                            crate::office_surface::OfficeSurface::new_with_backend(
                                facade, None, req_path, local_file, cx,
                            )
                        })
                    } else {
                        cx.new(|cx| crate::office_surface::OfficeSurface::new(local_file, cx))
                    };
                    let sub = cx.subscribe(&surface, |this, _, event, cx| match event {
                        crate::office_surface::OfficeSurfaceEvent::QuoteToChat { text } => {
                            this.append_text_to_active_bot_composer(text, cx);
                        }
                        crate::office_surface::OfficeSurfaceEvent::AskAgentToEdit {
                            prompt,
                            ..
                        } => {
                            this.append_text_to_active_bot_composer(prompt, cx);
                        }
                        crate::office_surface::OfficeSurfaceEvent::DirtyChanged { .. }
                        | crate::office_surface::OfficeSurfaceEvent::Saved { .. } => {}
                    });
                    (BotDockedDocument::Office(surface), Some(sub))
                }
                vibex_desktop_model::ContentPreviewKind::Pdf => {
                    let pdf_path =
                        local_file.unwrap_or_else(|| std::path::PathBuf::from(&target_path));
                    (BotDockedDocument::PdfPending(pdf_path), None)
                }
                vibex_desktop_model::ContentPreviewKind::DataTable => {
                    let surface = if let Some(path) = local_file {
                        cx.new(|cx| crate::data_surface::DataSurface::new_local_external(path, cx))
                    } else if let Some(facade) = self.backend.clone() {
                        let req_path = target_path.clone();
                        cx.new(|cx| {
                            crate::data_surface::DataSurface::new_with_backend(
                                facade, None, req_path, None, cx,
                            )
                        })
                    } else {
                        cx.new(|cx| {
                            crate::data_surface::DataSurface::new_local_external(
                                std::path::PathBuf::from(&target_path),
                                cx,
                            )
                        })
                    };
                    let sub = cx.subscribe(&surface, |this, _, event, cx| match event {
                        crate::data_surface::DataSurfaceEvent::QuoteToChat { text } => {
                            this.append_text_to_active_bot_composer(text, cx);
                        }
                        crate::data_surface::DataSurfaceEvent::OpenInSystemApp { path } => {
                            let _ = crate::platform::open_path_with_default_app(
                                std::path::Path::new(path),
                            );
                        }
                        crate::data_surface::DataSurfaceEvent::SwitchToSource { .. }
                        | crate::data_surface::DataSurfaceEvent::DirtyChanged { .. }
                        | crate::data_surface::DataSurfaceEvent::Saved { .. } => {}
                    });
                    (BotDockedDocument::Data(surface), Some(sub))
                }
                vibex_desktop_model::ContentPreviewKind::Archive => {
                    let surface = if let Some(path) = local_file {
                        cx.new(|cx| {
                            crate::archive_surface::ArchiveSurface::new_local_external(path, cx)
                        })
                    } else if let Some(facade) = self.backend.clone() {
                        let req_path = target_path.clone();
                        cx.new(|cx| {
                            crate::archive_surface::ArchiveSurface::new_with_backend(
                                facade, None, req_path, None, cx,
                            )
                        })
                    } else {
                        cx.new(|cx| {
                            crate::archive_surface::ArchiveSurface::new_local_external(
                                std::path::PathBuf::from(&target_path),
                                cx,
                            )
                        })
                    };
                    let sub = cx.subscribe(&surface, |this, _, event, cx| match event {
                        crate::archive_surface::ArchiveSurfaceEvent::QuoteToChat { text } => {
                            this.append_text_to_active_bot_composer(text, cx);
                        }
                        crate::archive_surface::ArchiveSurfaceEvent::OpenInSystemApp { path } => {
                            let _ = crate::platform::open_path_with_default_app(
                                std::path::Path::new(path),
                            );
                        }
                        crate::archive_surface::ArchiveSurfaceEvent::Extracted { .. } => {}
                    });
                    (BotDockedDocument::Archive(surface), Some(sub))
                }
                vibex_desktop_model::ContentPreviewKind::MediaExternalOnly => {
                    let surface = if let Some(path) = local_file {
                        cx.new(|cx| {
                            crate::media_surface::MediaSurface::new_local_external(path, cx)
                        })
                    } else if let Some(facade) = self.backend.clone() {
                        let req_path = target_path.clone();
                        cx.new(|cx| {
                            crate::media_surface::MediaSurface::new_with_backend(
                                facade, None, req_path, None, cx,
                            )
                        })
                    } else {
                        cx.new(|cx| {
                            crate::media_surface::MediaSurface::new_local_external(
                                std::path::PathBuf::from(&target_path),
                                cx,
                            )
                        })
                    };
                    let sub = cx.subscribe(&surface, |this, _, event, cx| match event {
                        crate::media_surface::MediaSurfaceEvent::QuoteToChat { text } => {
                            this.append_text_to_active_bot_composer(text, cx);
                        }
                        crate::media_surface::MediaSurfaceEvent::OpenInSystemApp { path } => {
                            let _ = crate::platform::open_path_with_default_app(
                                std::path::Path::new(path),
                            );
                        }
                    });
                    (BotDockedDocument::Media(surface), Some(sub))
                }
                _ if is_large_text => {
                    let path = local_file.unwrap_or_else(|| std::path::PathBuf::from(&target_path));
                    let surface = cx.new(|cx| {
                        crate::log_stream_surface::LogStreamSurface::new_local_external(path, cx)
                    });
                    let sub = cx.subscribe(&surface, |this, _, event, cx| match event {
                        crate::log_stream_surface::LogStreamSurfaceEvent::QuoteToChat { text } => {
                            this.append_text_to_active_bot_composer(text, cx);
                        }
                        crate::log_stream_surface::LogStreamSurfaceEvent::OpenInSystemApp {
                            path,
                        } => {
                            let _ = crate::platform::open_path_with_default_app(
                                std::path::Path::new(path),
                            );
                        }
                    });
                    (BotDockedDocument::LogStream(surface), Some(sub))
                }
                _ => {
                    let path = local_file.unwrap_or_else(|| std::path::PathBuf::from(&target_path));
                    let surface =
                        cx.new(|cx| crate::hex_surface::HexSurface::new_local_external(path, cx));
                    let sub = cx.subscribe(&surface, |this, _, event, cx| match event {
                        crate::hex_surface::HexSurfaceEvent::QuoteToChat { text } => {
                            this.append_text_to_active_bot_composer(text, cx);
                        }
                        crate::hex_surface::HexSurfaceEvent::OpenInSystemApp { path } => {
                            let _ = crate::platform::open_path_with_default_app(
                                std::path::Path::new(path),
                            );
                        }
                    });
                    (BotDockedDocument::Hex(surface), Some(sub))
                }
            };

            self.bot_shell.stage_manager.docked_document_sub = sub;
            self.bot_shell.stage_manager.docked_document =
                Some((bot_id.clone(), target_path.clone(), doc));
        }

        self.bot_shell
            .stage_manager
            .document_target_by_bot
            .insert(bot_id.clone(), (target_path, 0));
        self.drop_bot_docked_phone(true);
        self.bot_shell.stage_manager.open = true;
        self.bot_shell.stage_manager.resize_drag = None;
        self.bot_shell.stage_manager.active_modality = Some(BotStageModality::Document);
        self.bot_shell
            .stage_manager
            .active_modality_by_bot
            .insert(bot_id, BotStageModality::Document);
        self.sync_bot_browser_surface_activity(cx);
        cx.notify();
    }

    fn resolve_bot_device_browser_transport(
        &mut self,
        cx: &App,
    ) -> Option<Arc<dyn BrowserTransport>> {
        if self.local_authority().is_some() {
            return self
                .resolve_bot_canvas_browser_transport(cx)
                .map(|transport| transport as Arc<dyn BrowserTransport>);
        }
        let facade = self.backend.as_ref()?;
        if !facade
            .capabilities()
            .browser
            .supports(vibex_backend::BackendOperation::BrowserFrameSubscribe)
        {
            return None;
        }
        if !gpui_tokio::Tokio::initialized(cx) {
            return None;
        }
        let tokio = gpui_tokio::Tokio::handle(cx);
        Some(Arc::new(
            RemoteBrowserTransport::new(facade.browser().clone(), tokio)
                .with_live_panel_supported(true),
        ))
    }

    fn handle_bot_browser_service_event(
        &mut self,
        event: BrowserServiceEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            BrowserServiceEvent::AgentControlChanged {
                agent_session_id,
                active,
            } => {
                if !self
                    .bot_shell
                    .session_to_bot
                    .contains_key(&agent_session_id)
                {
                    return;
                }
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_session_id)
                {
                    state.agent_driving = active;
                }
                if active {
                    self.refresh_bot_browser_session_for_agent(
                        agent_session_id.clone(),
                        window,
                        cx,
                    );
                    if self.bot_shell.stage_manager.auto_open_on_control
                        && self.is_bot_stage_open()
                        && self.active_bot_direct_session_id().as_ref() == Some(&agent_session_id)
                        && let Some(bot_id) = self
                            .bot_shell
                            .session_to_bot
                            .get(&agent_session_id)
                            .cloned()
                    {
                        self.bot_shell.stage_manager.open = true;
                        self.bot_shell.stage_manager.active_modality =
                            Some(BotStageModality::Browser);
                        self.bot_shell
                            .stage_manager
                            .active_modality_by_bot
                            .insert(bot_id, BotStageModality::Browser);
                    }
                }
                cx.notify();
            }
            BrowserServiceEvent::TabOpened { session_id, tab_id } => {
                if self.bot_shell.canvas_manager.owns_browser_tab(&tab_id) {
                    return;
                }
                if let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_session_to_agent
                    .get(&session_id)
                    .cloned()
                {
                    self.refresh_bot_browser_session_for_agent(agent_sid, window, cx);
                    return;
                }
                // Check if this BrowserSession belongs to a Bot session.
                let Some(runtime) = self.local_authority() else {
                    return;
                };
                let service = runtime.browser().service().clone();
                let lookup_sid = session_id.clone();
                let snap_task = gpui_tokio::Tokio::spawn(cx, async move {
                    service.session_snapshot(&lookup_sid).await
                });
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(snapshot)) = snap_task.await else {
                        return;
                    };
                    let owner_agent_sid = snapshot
                        .session
                        .tabs
                        .iter()
                        .find_map(|t| t.agent_session_id.clone());
                    let Some(agent_sid) = owner_agent_sid else {
                        return;
                    };
                    let _ = this.update_in(cx, |wb, window, cx| {
                        if wb.bot_shell.session_to_bot.contains_key(&agent_sid)
                            && !wb.bot_shell.canvas_manager.owns_browser_tab(&tab_id)
                        {
                            wb.apply_bot_browser_snapshot(agent_sid, snapshot, window, cx);
                        }
                    });
                })
                .detach();
            }
            BrowserServiceEvent::TabChanged(tab_id) => {
                if self.bot_shell.canvas_manager.owns_browser_tab(&tab_id) {
                    return;
                }
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .get(&tab_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(surface) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get(&agent_sid)
                    .and_then(|s| s.surfaces.get(tab_id.as_str()))
                    .cloned()
                {
                    surface.update(cx, |s, cx| s.refresh_tab(cx));
                }
                self.refresh_bot_browser_session_for_agent(agent_sid, window, cx);
            }
            BrowserServiceEvent::TabClosed(tab_id) => {
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .remove(&tab_id)
                else {
                    return;
                };
                let mut emptied = false;
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                {
                    let key = tab_id.as_str().to_string();
                    state.tabs.retain(|t| t.tab_id != tab_id);
                    state.pending_dialog_tabs.remove(&key);
                    state.pending_file_chooser_tabs.remove(&key);
                    state.blocked_download_tabs.remove(&key);
                    state.surface_subs.remove(&key);
                    if let Some(removed) = state.surfaces.remove(&key) {
                        removed.update(cx, |s, cx| {
                            s.set_active(false, cx);
                            s.retire_textures();
                        });
                    }
                    if state.active_tab_id.as_ref() == Some(&tab_id) {
                        state.active_tab_id = state.tabs.first().map(|t| t.tab_id.clone());
                    }
                    emptied = state.tabs.is_empty();
                }
                if emptied {
                    if let Some(removed) = self
                        .bot_shell
                        .stage_manager
                        .browser_sessions
                        .remove(&agent_sid)
                    {
                        self.bot_shell
                            .stage_manager
                            .browser_session_to_agent
                            .remove(&removed.browser_session_id);
                    }
                    if self.bot_shell.stage_manager.active_modality
                        == Some(BotStageModality::Browser)
                        && self.active_bot_direct_session_id().as_ref() == Some(&agent_sid)
                    {
                        self.bot_shell.stage_manager.open = false;
                        self.bot_shell.stage_manager.active_modality = None;
                    }
                } else {
                    self.sync_bot_browser_surface_activity(cx);
                }
                cx.notify();
            }
            BrowserServiceEvent::Action(record) => {
                let tab_id = record.tab_id.clone();
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .get(&tab_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                {
                    if let Some(surface) = state.surfaces.get(tab_id.as_str()).cloned() {
                        surface.update(cx, |s, cx| s.receive_ledger_record((*record).clone(), cx));
                    }
                    if record.kind == BrowserActionKind::RequestHelp {
                        let summary = record.summary.trim();
                        let reason = if !summary.is_empty() {
                            summary.to_string()
                        } else {
                            locale::text(
                                "Manual action required in browser",
                                "需要你在浏览器中手动操作",
                                "需要你在瀏覽器中手動操作",
                            )
                            .to_string()
                        };
                        state.help_reason = Some(reason);
                        state.execution_source = BrowserExecutionSource::User;
                        state.agent_driving = false;
                    }
                }
                if record.kind == BrowserActionKind::RequestHelp
                    && self.is_bot_stage_open()
                    && self.active_bot_direct_session_id().as_ref() == Some(&agent_sid)
                {
                    // Urgent human-in-the-loop request: bring Browser stage up so
                    // the user can solve login/2FA/CAPTCHA immediately.
                    if let Some(bot_id) = self.bot_shell.session_to_bot.get(&agent_sid).cloned() {
                        self.bot_shell.stage_manager.open = true;
                        self.bot_shell.stage_manager.active_modality =
                            Some(BotStageModality::Browser);
                        self.bot_shell
                            .stage_manager
                            .active_modality_by_bot
                            .insert(bot_id, BotStageModality::Browser);
                        self.sync_bot_browser_surface_activity(cx);
                    }
                }
                cx.notify();
            }
            BrowserServiceEvent::DialogOpened(request) => {
                let tab_id = request.tab_id.clone();
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .get(&tab_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                {
                    state
                        .pending_dialog_tabs
                        .insert(tab_id.as_str().to_string());
                    if let Some(surface) = state.surfaces.get(tab_id.as_str()).cloned() {
                        surface.update(cx, |s, cx| s.show_dialog(*request, cx));
                    }
                }
                cx.notify();
            }
            BrowserServiceEvent::DialogClosed(tab_id) => {
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .get(&tab_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                {
                    state.pending_dialog_tabs.remove(tab_id.as_str());
                    if let Some(surface) = state.surfaces.get(tab_id.as_str()).cloned() {
                        surface.update(cx, |s, cx| s.dismiss_dialog(&tab_id, cx));
                    }
                }
                cx.notify();
            }
            BrowserServiceEvent::FileChooserOpened(tab_id) => {
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .get(&tab_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                {
                    state
                        .pending_file_chooser_tabs
                        .insert(tab_id.as_str().to_string());
                    if let Some(surface) = state.surfaces.get(tab_id.as_str()).cloned() {
                        surface.update(cx, |s, cx| s.show_file_chooser(&tab_id, cx));
                    }
                }
                cx.notify();
            }
            BrowserServiceEvent::Download(download) => {
                let tab_id = download.tab_id.clone();
                let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_tab_to_agent
                    .get(&tab_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(state) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                {
                    if download.state == BrowserDownloadState::Blocked {
                        state
                            .blocked_download_tabs
                            .insert(tab_id.as_str().to_string());
                    } else {
                        state.blocked_download_tabs.remove(tab_id.as_str());
                    }
                    if let Some(surface) = state.surfaces.get(tab_id.as_str()).cloned() {
                        surface.update(cx, |s, cx| s.show_download(*download, cx));
                    }
                }
                cx.notify();
            }
            BrowserServiceEvent::SessionChanged(session_id) => {
                if let Some(agent_sid) = self
                    .bot_shell
                    .stage_manager
                    .browser_session_to_agent
                    .get(&session_id)
                    .cloned()
                {
                    self.refresh_bot_browser_session_for_agent(agent_sid, window, cx);
                }
            }
            BrowserServiceEvent::Availability(availability) => {
                let surfaces: Vec<Entity<BrowserSurface>> = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .values()
                    .flat_map(|s| s.surfaces.values().cloned())
                    .collect();
                for surface in surfaces {
                    surface.update(cx, |s, cx| s.set_availability(availability.clone(), cx));
                }
            }
            BrowserServiceEvent::DevServerDetected { .. }
            | BrowserServiceEvent::UiBridgeMessage { .. } => {}
        }
    }

    fn refresh_bot_browser_session_for_agent(
        &mut self,
        agent_session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let local_runtime = self.local_authority();
        let existing_bsid = self
            .bot_shell
            .stage_manager
            .browser_sessions
            .get(&agent_session_id)
            .map(|s| s.browser_session_id.clone());

        let query_sid = agent_session_id.clone();
        let snap_task = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(runtime) = local_runtime {
                let service = runtime.browser().service().clone();
                let bsid = match existing_bsid {
                    Some(id) => Some(id),
                    None => {
                        service
                            .session_for_key(&BrowserSessionKey::Agent(query_sid))
                            .await
                    }
                };
                let bsid = bsid?;
                return service.session_snapshot(&bsid).await.ok();
            }
            let browser = facade.browser().clone();
            let bsid = match existing_bsid {
                Some(id) => Some(id),
                None => browser
                    .list_browser_sessions()
                    .await
                    .ok()?
                    .into_iter()
                    .find(|session| {
                        session
                            .tabs
                            .iter()
                            .any(|tab| tab.agent_session_id.as_ref() == Some(&query_sid))
                    })
                    .map(|session| session.session_id),
            };
            let bsid = bsid?;
            browser.browser_session_snapshot(bsid).await.ok()
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(snapshot)) = snap_task.await else {
                return;
            };
            let _ = this.update_in(cx, |wb, window, cx| {
                wb.apply_bot_browser_snapshot(agent_session_id, snapshot, window, cx);
            });
        })
        .detach();
    }

    fn apply_bot_browser_snapshot(
        &mut self,
        agent_session_id: VibexSessionId,
        snapshot: vibex_core::BrowserSessionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(transport) = self.resolve_bot_device_browser_transport(cx) else {
            return;
        };
        let orphans = self.code_workbench.read(cx).browser_texture_orphans();
        let search_template = self.ui_state.browser.resolved_search_url().to_string();
        let capture_quality = BrowserCaptureQuality::default();
        let bsid = snapshot.session.session_id.clone();

        // Filter out internal Agent Canvas HTML tabs so they never leak into
        // the Bot Browser tab bar.
        let filtered_tabs: Vec<BrowserTab> = snapshot
            .session
            .tabs
            .into_iter()
            .filter(|tab| !self.bot_shell.canvas_manager.owns_browser_tab(&tab.tab_id))
            .collect();

        if filtered_tabs.is_empty() {
            return;
        }

        self.bot_shell
            .stage_manager
            .browser_session_to_agent
            .insert(bsid.clone(), agent_session_id.clone());

        for tab in &filtered_tabs {
            self.bot_shell
                .stage_manager
                .browser_tab_to_agent
                .insert(tab.tab_id.clone(), agent_session_id.clone());
        }

        let dyn_transport: Arc<dyn crate::browser_transport::BrowserTransport> = transport.clone();

        let state = self
            .bot_shell
            .stage_manager
            .browser_sessions
            .entry(agent_session_id.clone())
            .or_insert_with(|| BotBrowserSessionState::new(bsid.clone()));

        state.browser_session_id = bsid.clone();
        state.execution_source = snapshot.session.execution_source;
        if state.execution_source == BrowserExecutionSource::Agent {
            state.help_reason = None;
            state.agent_driving = true;
        }

        // Create `BrowserSurface` instances for any newly seen tabs.
        let mut newly_created_subs = Vec::new();
        for tab in &filtered_tabs {
            let tab_key = tab.tab_id.as_str().to_string();
            if !state.surfaces.contains_key(&tab_key) {
                let surface = cx.new(|cx| BrowserSurface::new(tab_key.clone(), window, cx));
                surface.update(cx, |s, cx| {
                    // Full interactive browser chrome (address bar, nav, find,
                    // dialogs, file chooser, downloads, collapsible ledger).
                    s.set_embedded_chrome_hidden(false, cx);
                    s.set_search_template(search_template.clone(), cx);
                    s.set_orphan_textures(orphans.clone());
                    s.set_capture_quality(capture_quality, cx);
                    s.set_availability(snapshot.availability.clone(), cx);
                    s.attach(dyn_transport.clone(), bsid.clone(), tab.tab_id.clone(), cx);
                    s.set_active(false, cx);
                    s.refresh_tab(cx);
                });
                let agent_for_sub = agent_session_id.clone();
                let sub = cx.subscribe_in(
                    &surface,
                    window,
                    move |wb, _, event: &BrowserSurfaceEvent, window, cx| match event {
                        BrowserSurfaceEvent::FileChooserPickRequested { tab_id } => {
                            wb.pick_bot_browser_upload_file(
                                agent_for_sub.clone(),
                                tab_id.clone(),
                                cx,
                            );
                        }
                        BrowserSurfaceEvent::TabChanged { .. } => {
                            wb.refresh_bot_browser_session_for_agent(
                                agent_for_sub.clone(),
                                window,
                                cx,
                            );
                        }
                        // Bot Live Stage never opens Project CodeWorkbench.
                        BrowserSurfaceEvent::SourceLocated { .. }
                        | BrowserSurfaceEvent::DialogOpened(_)
                        | BrowserSurfaceEvent::CaptureQualityChanged(_) => {}
                    },
                );
                state.surfaces.insert(tab_key.clone(), surface);
                newly_created_subs.push((tab_key, sub));
            }
        }
        for (k, sub) in newly_created_subs {
            state.surface_subs.insert(k, sub);
        }

        // Prune surfaces for tabs that no longer exist in the runtime snapshot.
        let live_keys: HashSet<String> = filtered_tabs
            .iter()
            .map(|t| t.tab_id.as_str().to_string())
            .collect();
        let stale_keys: Vec<String> = state
            .surfaces
            .keys()
            .filter(|k| !live_keys.contains(*k))
            .cloned()
            .collect();
        for key in stale_keys {
            state.surface_subs.remove(&key);
            if let Some(removed) = state.surfaces.remove(&key) {
                removed.update(cx, |s, cx| {
                    s.set_active(false, cx);
                    s.retire_textures();
                });
            }
        }

        let preferred_active = state
            .active_tab_id
            .as_ref()
            .filter(|id| filtered_tabs.iter().any(|t| &t.tab_id == *id))
            .cloned()
            .or_else(|| {
                snapshot
                    .session
                    .active_tab_id
                    .as_ref()
                    .filter(|id| filtered_tabs.iter().any(|t| &t.tab_id == *id))
                    .cloned()
            })
            .or_else(|| filtered_tabs.first().map(|t| t.tab_id.clone()));

        state.tabs = filtered_tabs;
        state.active_tab_id = preferred_active;

        self.sync_bot_browser_surface_activity(cx);
        cx.notify();
    }

    fn pick_bot_browser_upload_file(
        &mut self,
        agent_session_id: VibexSessionId,
        tab_id: BrowserTabId,
        cx: &mut Context<Self>,
    ) {
        if self
            .bot_shell
            .stage_manager
            .browser_file_picker_task
            .is_some()
        {
            return;
        }
        let dialog_title = locale::text(
            "Choose a file for the page",
            "为页面选择文件",
            "為頁面選擇檔案",
        )
        .to_string();
        let picker = gpui_tokio::Tokio::spawn(cx, async move {
            rfd::AsyncFileDialog::new()
                .set_title(&dialog_title)
                .pick_file()
                .await
        });
        self.bot_shell.stage_manager.browser_file_picker_task =
            Some(cx.spawn(async move |this, cx| {
                let picked = picker.await.ok().flatten();
                let _ = this.update(cx, |wb, cx| {
                    wb.bot_shell.stage_manager.browser_file_picker_task = None;
                    if let Some(file) = picked
                        && let Some(state) = wb
                            .bot_shell
                            .stage_manager
                            .browser_sessions
                            .get_mut(&agent_session_id)
                    {
                        state.pending_file_chooser_tabs.remove(tab_id.as_str());
                        if let Some(surface) = state.surfaces.get(tab_id.as_str()).cloned() {
                            let path: PathBuf = file.path().to_path_buf();
                            surface.update(cx, |s, cx| s.upload_file(path, cx));
                        }
                    }
                    cx.notify();
                });
            }));
    }

    /// Ensures only the single currently visible Bot Browser tab receives
    /// screencast ack credits; every hidden or inactive tab pauses Chrome's
    /// frame encoder at zero cost.
    pub(crate) fn sync_bot_browser_surface_activity(&mut self, cx: &mut Context<Self>) {
        let visible_browser = self.is_bot_stage_open()
            && self.bot_shell.stage_manager.open
            && self.bot_shell.stage_manager.active_modality == Some(BotStageModality::Browser);
        let active_agent_sid = self.active_bot_direct_session_id();

        for (agent_sid, state) in &self.bot_shell.stage_manager.browser_sessions {
            let session_visible = visible_browser && active_agent_sid.as_ref() == Some(agent_sid);
            let active_tab_key = state.active_tab_id.as_ref().map(|t| t.as_str());
            for (tab_key, surface) in &state.surfaces {
                let should_be_active = session_visible && active_tab_key == Some(tab_key.as_str());
                if surface.read(cx).is_active() != should_be_active {
                    surface.update(cx, |s, cx| s.set_active(should_be_active, cx));
                }
            }
        }
    }

    fn handle_bot_computer_service_event(
        &mut self,
        event: ComputerServiceEvent,
        cx: &mut Context<Self>,
    ) {
        let session_to_bot = &self.bot_shell.session_to_bot;
        match self
            .bot_shell
            .stage_manager
            .apply_computer_service_event(&event, |sid| session_to_bot.contains_key(sid))
        {
            BotComputerEventOutcome::Ignored => {}
            BotComputerEventOutcome::Updated => {
                cx.notify();
            }
            BotComputerEventOutcome::AgentSessionStarted {
                session_id,
                agent_session_id,
            } => {
                let suppress_for_saygo = self
                    .should_suppress_computer_panel_for_saygo(Some(&session_id), &agent_session_id);
                if self.bot_shell.stage_manager.auto_open_on_control
                    && !suppress_for_saygo
                    && self.is_bot_stage_open()
                    && self.active_bot_direct_session_id().as_ref() == Some(&agent_session_id)
                    && let Some(bot_id) = self
                        .bot_shell
                        .session_to_bot
                        .get(&agent_session_id)
                        .cloned()
                {
                    self.open_bot_stage_from_ui(bot_id, BotStageModality::Computer, None, cx);
                } else {
                    cx.notify();
                }
            }
        }
    }

    fn maybe_surface_bot_phone_handoff(&mut self, cx: &mut Context<Self>) {
        if !self.is_bot_stage_open() {
            return;
        }
        let Some((bot_id, Some(agent_sid))) = self.current_direct_bot_and_session() else {
            return;
        };
        let Some(lease) = self.bot_phone_active_lease_for_session(agent_sid.as_str()) else {
            return;
        };
        if lease.control_state == PhoneControlState::UserTakeover
            || self.bot_shell.stage_manager.auto_open_on_control
        {
            self.open_bot_stage_from_ui(bot_id, BotStageModality::Phone, Some(lease.device_id), cx);
        }
    }

    /// Builds the active device control pills and host stage capabilities
    /// projected into [`vibex_bot_ui::BotSpaceSnapshot`].
    pub(in super::super) fn build_bot_stage_snapshot_state(
        &self,
        active_direct_session_id: Option<&VibexSessionId>,
    ) -> (
        Vec<BotLiveDeviceControl>,
        Option<BotStageModality>,
        BotDeviceStageCapabilities,
    ) {
        let stage_open = self.bot_shell.stage_manager.open;
        let active_modality = if stage_open {
            self.bot_shell.stage_manager.active_modality
        } else {
            None
        };

        let mut controls = Vec::new();

        if let Some(sid) = active_direct_session_id {
            // 1. Embedded Browser control.
            if let Some(browser) = self.bot_shell.stage_manager.browser_sessions.get(sid)
                && !browser.tabs.is_empty()
            {
                let urgent_reason = browser.needs_human();
                let is_user_paused = browser.execution_source == BrowserExecutionSource::User
                    && (browser.help_reason.is_some()
                        || browser
                            .tabs
                            .iter()
                            .any(|t| t.owner == BrowserTabOwner::Agent));
                let attention = if urgent_reason.is_some() {
                    BotDeviceAttentionState::NeedsHuman
                } else if is_user_paused && !browser.agent_driving {
                    BotDeviceAttentionState::Paused
                } else {
                    BotDeviceAttentionState::Active
                };
                let active_tab = browser.active_tab();
                let title = active_tab
                    .map(browser_tab_display_title)
                    .unwrap_or_else(|| locale::text("Browser", "浏览器", "瀏覽器").to_string());
                let target_id = active_tab
                    .map(|t| t.tab_id.as_str().to_string())
                    .unwrap_or_default();
                controls.push(BotLiveDeviceControl {
                    modality: BotStageModality::Browser,
                    target_id,
                    title,
                    attention_reason: urgent_reason,
                    attention,
                    can_hand_back: is_user_paused,
                    stage_open: stage_open && active_modality == Some(BotStageModality::Browser),
                });
            }

            // 2. Computer Use control.
            let computer_active = self
                .bot_shell
                .stage_manager
                .computer_active_sessions
                .contains(sid);
            let computer_paused = self
                .bot_shell
                .stage_manager
                .computer_paused_sessions
                .contains(sid);
            if computer_active || computer_paused {
                let target_title = self
                    .bot_shell
                    .stage_manager
                    .computer_target_by_session
                    .get(sid)
                    .cloned()
                    .unwrap_or_else(|| locale::text("Desktop", "桌面", "桌面").to_string());
                let target_id = self
                    .bot_shell
                    .stage_manager
                    .computer_session_by_agent
                    .get(sid)
                    .map(|id| id.as_str().to_string())
                    .unwrap_or_else(|| sid.as_str().to_string());
                controls.push(BotLiveDeviceControl {
                    modality: BotStageModality::Computer,
                    target_id,
                    title: target_title,
                    attention_reason: None,
                    attention: if computer_paused {
                        BotDeviceAttentionState::Paused
                    } else {
                        BotDeviceAttentionState::Active
                    },
                    can_hand_back: false,
                    stage_open: stage_open && active_modality == Some(BotStageModality::Computer),
                });
            }

            // 3. Phone Control lease.
            if let Some(lease) = self.bot_phone_active_lease_for_session(sid.as_str()) {
                let display = lease
                    .foreground_app_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|app| format!("{} · {app}", lease.device_name))
                    .unwrap_or_else(|| lease.device_name.clone());
                let (attention, reason, can_hand_back) = match lease.control_state {
                    PhoneControlState::UserTakeover => (
                        BotDeviceAttentionState::NeedsHuman,
                        Some(
                            locale::text("Handed off to you", "等待你操作", "等待你操作")
                                .to_string(),
                        ),
                        true,
                    ),
                    PhoneControlState::UserStopped => (
                        BotDeviceAttentionState::Paused,
                        Some(locale::text("Stopped", "已急停", "已急停").to_string()),
                        false,
                    ),
                    _ => (BotDeviceAttentionState::Active, None, false),
                };
                controls.push(BotLiveDeviceControl {
                    modality: BotStageModality::Phone,
                    target_id: lease.device_id,
                    title: display,
                    attention_reason: reason,
                    attention,
                    can_hand_back,
                    stage_open: stage_open && active_modality == Some(BotStageModality::Phone),
                });
            }
        }

        if let Some(bot_id) = self.active_direct_bot_id()
            && let Some((doc_path, pending)) = self
                .bot_shell
                .stage_manager
                .document_target_by_bot
                .get(&bot_id)
        {
            let title = std::path::Path::new(doc_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| doc_path.clone());
            let reason = (*pending > 0).then(|| {
                locale::text_filled(
                    "{n} pending proposals",
                    "{n} 项修改待审阅",
                    "{n} 項修改待審閱",
                    &[("n", pending.to_string())],
                )
            });
            controls.push(BotLiveDeviceControl {
                modality: BotStageModality::Document,
                target_id: doc_path.clone(),
                title,
                attention_reason: reason,
                attention: if *pending > 0 {
                    BotDeviceAttentionState::NeedsHuman
                } else {
                    BotDeviceAttentionState::Active
                },
                can_hand_back: false,
                stage_open: stage_open && active_modality == Some(BotStageModality::Document),
            });
        }

        // Capabilities for proactive launch (`+` menu & Inspector `This computer`).
        let mut connected_phones = Vec::new();
        for info in self.bot_phone_device_summaries() {
            if info.online {
                connected_phones.push((info.device_id, info.display_name));
            }
        }
        let caps = BotDeviceStageCapabilities {
            browser_available: self.bot_stage_browser_available(),
            computer_available: self.bot_stage_computer_available(),
            connected_phones,
            auto_open_stage_on_control: self.bot_shell.stage_manager.auto_open_on_control,
        };

        (controls, active_modality, caps)
    }

    /// Opens or focuses a modality inside the unified `Bot Live Stage` pane.
    pub(in super::super) fn open_bot_stage_from_ui(
        &mut self,
        bot_id: BotId,
        modality: BotStageModality,
        target_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // Never open an empty right-side pane when the requested modality has
        // nothing ready or available to display.
        match modality {
            BotStageModality::Canvas => {
                if self.bot_shell.canvas_manager.side_panel.is_none() {
                    return;
                }
            }
            BotStageModality::Browser => {
                if self.active_bot_direct_session_id().is_none()
                    || !self.bot_stage_browser_available()
                {
                    return;
                }
            }
            BotStageModality::Computer => {
                if !self.bot_stage_computer_available() {
                    return;
                }
            }
            BotStageModality::Phone => {
                let resolved_device = target_id
                    .as_ref()
                    .cloned()
                    .or_else(|| self.resolve_bot_phone_device_id());
                if resolved_device.is_none() || !self.bot_stage_phone_available() {
                    return;
                }
            }
            BotStageModality::Document => {
                let resolved_doc = target_id.clone().or_else(|| {
                    self.bot_shell
                        .stage_manager
                        .document_target_by_bot
                        .get(&bot_id)
                        .map(|(p, _)| p.clone())
                });
                if let Some(doc_path) = resolved_doc {
                    self.open_bot_document_in_stage(bot_id, doc_path, cx);
                }
                return;
            }
        }

        // Switching away from Phone stops phone video streaming immediately.
        if modality != BotStageModality::Phone {
            self.drop_bot_docked_phone(true);
        }

        self.bot_shell.stage_manager.open = true;
        self.bot_shell.stage_manager.resize_drag = None;
        self.bot_shell.stage_manager.active_modality = Some(modality);
        self.bot_shell
            .stage_manager
            .active_modality_by_bot
            .insert(bot_id.clone(), modality);

        match modality {
            BotStageModality::Canvas | BotStageModality::Document => {
                self.sync_bot_browser_surface_activity(cx);
                cx.notify();
            }
            BotStageModality::Browser => {
                self.ensure_bot_browser_stage_ready(bot_id, target_id, cx);
            }
            BotStageModality::Computer => {
                self.sync_bot_browser_surface_activity(cx);
                let agent_sid = self.active_bot_direct_session_id();
                self.dock_bot_computer_in_stage(agent_sid, cx);
            }
            BotStageModality::Phone => {
                self.sync_bot_browser_surface_activity(cx);
                if let Some(device_id) = target_id.or_else(|| self.resolve_bot_phone_device_id()) {
                    let agent_sid = self
                        .active_bot_direct_session_id()
                        .map(|s| s.as_str().to_string());
                    self.dock_bot_phone_in_stage(device_id, agent_sid, cx);
                } else {
                    cx.notify();
                }
            }
        }
    }

    /// Collapses `Bot Live Stage` without interrupting any running Bot device
    /// control sessions, while immediately stopping hidden live streams.
    pub(in super::super) fn close_bot_stage_from_ui(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.stage_manager.open = false;
        self.bot_shell.stage_manager.fullscreen = false;
        self.bot_shell.stage_manager.active_modality = None;
        self.bot_shell.stage_manager.resize_drag = None;
        self.drop_bot_docked_phone(true);
        self.sync_bot_browser_surface_activity(cx);
        if self.bot_shell.canvas_manager.side_panel.is_some() {
            self.close_bot_canvas_side_panel(cx);
            return;
        }
        cx.notify();
    }

    /// Pauses live stage frame streams when leaving Bot mode.
    pub(in super::super) fn pause_bot_live_stage_streams(&mut self, cx: &mut Context<Self>) {
        self.drop_bot_docked_phone(true);
        self.sync_bot_browser_surface_activity(cx);
    }

    /// Reconciles live stage visibility and streams when switching Bots/topics.
    pub(in super::super) fn sync_bot_live_stage_for_session(
        &mut self,
        keep_session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        self.drop_bot_docked_phone(true);
        self.bot_shell.stage_manager.resize_drag = None;
        if keep_session_id.is_none() {
            self.bot_shell.stage_manager.open = false;
            self.bot_shell.stage_manager.fullscreen = false;
            self.bot_shell.stage_manager.active_modality = None;
        } else if let Some((bot_id, _)) = self.current_direct_bot_and_session()
            && let Some(&remembered) = self
                .bot_shell
                .stage_manager
                .active_modality_by_bot
                .get(&bot_id)
        {
            if self.bot_shell.stage_manager.open {
                self.bot_shell.stage_manager.active_modality = Some(remembered);
            }
        } else if self.bot_shell.stage_manager.active_modality == Some(BotStageModality::Canvas)
            && self.bot_shell.canvas_manager.side_panel.is_none()
        {
            self.bot_shell.stage_manager.open = false;
            self.bot_shell.stage_manager.active_modality = None;
        }
        self.sync_bot_browser_surface_activity(cx);
    }

    fn ensure_bot_browser_stage_ready(
        &mut self,
        bot_id: BotId,
        target_tab_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(agent_sid) = self.active_bot_direct_session_id() else {
            cx.notify();
            return;
        };

        // If tabs already exist for this Bot session, focus the requested tab.
        if let Some(state) = self
            .bot_shell
            .stage_manager
            .browser_sessions
            .get_mut(&agent_sid)
            && !state.tabs.is_empty()
        {
            if let Some(tid_str) = target_tab_id
                && let Some(tab) = state.tabs.iter().find(|t| t.tab_id.as_str() == tid_str)
            {
                state.active_tab_id = Some(tab.tab_id.clone());
            }
            self.sync_bot_browser_surface_activity(cx);
            cx.notify();
            return;
        }

        // Proactive launch: ensure the Bot session's BrowserSession and open a
        // clean user-owned tab inside `Bot Live Stage` so the user can sign in
        // or navigate before handing off to the Bot.
        let Some(facade) = self.backend.clone().filter(|facade| {
            facade
                .capabilities()
                .browser
                .supports(vibex_backend::BackendOperation::BrowserFrameSubscribe)
        }) else {
            cx.notify();
            return;
        };
        let Some(handle) = self.window_handle else {
            cx.notify();
            return;
        };
        let workspace_id = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .map(|b| b.home_workspace_id.clone());
        if !self
            .bot_shell
            .stage_manager
            .browser_opening_sessions
            .insert(agent_sid.clone())
        {
            cx.notify();
            return;
        }
        let browser = facade.browser().clone();
        let entity = cx.weak_entity();
        let spawn_sid = agent_sid.clone();
        let browser_launch = gpui_tokio::Tokio::spawn(cx, async move {
            let bsid = browser
                .ensure_browser_session(vibex_backend::MutationRequest::new(
                    vibex_backend::BrowserSessionOpenRequest {
                        workspace_id,
                        agent_session_id: Some(spawn_sid),
                    },
                ))
                .await
                .map_err(|err| format!("failed to start browser session: {}", err.message))?;
            let existing = browser.browser_session_snapshot(bsid.clone()).await.ok();
            let has_non_canvas_tab = existing
                .as_ref()
                .is_some_and(|snap| !snap.session.tabs.is_empty());
            if !has_non_canvas_tab {
                browser
                    .create_browser_tab(vibex_backend::MutationRequest::new(
                        vibex_backend::BrowserTabOpenRequest {
                            session_id: bsid.clone(),
                            url: None,
                        },
                    ))
                    .await
                    .map_err(|err| {
                        format!("failed to create initial browser tab: {}", err.message)
                    })?;
            }
            browser
                .browser_session_snapshot(bsid)
                .await
                .map_err(|err| format!("failed to snapshot browser session: {}", err.message))
        });

        cx.spawn(async move |_, cx| {
            let outcome = match browser_launch.await {
                Ok(res) => res,
                Err(err) => Err(format!("browser launch task aborted: {err}")),
            };
            match outcome {
                Ok(snapshot) => {
                    let _ = cx.update_window(handle, move |_, window, cx| {
                        let _ = entity.update(cx, |wb, cx| {
                            wb.bot_shell
                                .stage_manager
                                .browser_opening_sessions
                                .remove(&agent_sid);
                            wb.apply_bot_browser_snapshot(agent_sid, snapshot, window, cx);
                        });
                    });
                }
                Err(err) => {
                    tracing::warn!("bot browser stage launch failed: {err}");
                    let _ = cx.update_window(handle, move |_, _, cx| {
                        let _ = entity.update(cx, |wb, cx| {
                            wb.bot_shell
                                .stage_manager
                                .browser_opening_sessions
                                .remove(&agent_sid);
                            let still_empty_browser = wb.bot_shell.stage_manager.active_modality
                                == Some(BotStageModality::Browser)
                                && wb.active_bot_direct_session_id().as_ref() == Some(&agent_sid)
                                && wb
                                    .bot_shell
                                    .stage_manager
                                    .browser_sessions
                                    .get(&agent_sid)
                                    .is_none_or(|s| s.tabs.is_empty());
                            if still_empty_browser {
                                wb.bot_shell.stage_manager.open = false;
                                wb.bot_shell.stage_manager.fullscreen = false;
                                wb.bot_shell.stage_manager.active_modality = None;
                            }
                            cx.notify();
                        });
                    });
                }
            }
        })
        .detach();
    }

    /// Opens a web address clicked inside Bot Space according to the configured
    /// Browser preference.
    ///
    /// In embedded-browser mode, direct Bot sessions open the link in `Bot Live
    /// Stage`'s embedded browser and fall back to the local default application
    /// when no stage browser can host it (such as Room chats or remote
    /// runtimes). In system-default mode, links go straight to the local
    /// default application.
    pub(in super::super) fn open_bot_web_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let validated = match vibex_desktop_runtime::validate_external_open_url(url) {
            Ok(validated) => validated.url,
            Err(error) => {
                tracing::warn!(
                    "rejected unsafe Bot Space web link ({}): {}",
                    error.code,
                    error.message
                );
                return;
            }
        };
        if self.try_open_bot_web_link_in_stage(validated.clone(), cx) {
            return;
        }
        if let Err(error) = crate::platform::open_external_url(&validated) {
            tracing::warn!(
                "failed to open Bot Space web link in local default app ({}): {}",
                error.code,
                error.message
            );
        }
    }

    fn try_open_bot_web_link_in_stage(&mut self, url: String, cx: &mut Context<Self>) -> bool {
        let direct = self
            .current_direct_bot_and_session()
            .and_then(|(bot_id, sid)| sid.map(|sid| (bot_id, sid)));
        let facade = self.backend.clone().filter(|facade| {
            facade
                .capabilities()
                .browser
                .supports(vibex_backend::BackendOperation::BrowserFrameSubscribe)
        });
        let handle = self.window_handle;
        if !should_open_bot_web_link_in_stage(
            self.ui_state.browser.link_open_mode,
            direct.is_some(),
            facade.is_some(),
            handle.is_some(),
        ) {
            return false;
        }
        let (Some((bot_id, agent_sid)), Some(facade), Some(handle)) = (direct, facade, handle)
        else {
            return false;
        };

        // Switching away from Phone stops phone video streaming immediately.
        self.drop_bot_docked_phone(true);
        self.bot_shell.stage_manager.open = true;
        self.bot_shell.stage_manager.resize_drag = None;
        self.bot_shell.stage_manager.active_modality = Some(BotStageModality::Browser);
        self.bot_shell
            .stage_manager
            .active_modality_by_bot
            .insert(bot_id.clone(), BotStageModality::Browser);

        if self
            .bot_shell
            .stage_manager
            .browser_sessions
            .get(&agent_sid)
            .is_none_or(|state| state.tabs.is_empty())
        {
            self.bot_shell
                .stage_manager
                .browser_opening_sessions
                .insert(agent_sid.clone());
        }
        cx.notify();

        let workspace_id = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .map(|b| b.home_workspace_id.clone());
        let browser = facade.browser().clone();
        let entity = cx.weak_entity();
        let spawn_sid = agent_sid.clone();
        let target_url = url.clone();
        let open_task = gpui_tokio::Tokio::spawn(cx, async move {
            let bsid = browser
                .ensure_browser_session(vibex_backend::MutationRequest::new(
                    vibex_backend::BrowserSessionOpenRequest {
                        workspace_id,
                        agent_session_id: Some(spawn_sid),
                    },
                ))
                .await
                .map_err(|err| format!("failed to start browser session: {}", err.message))?;
            let tab = browser
                .create_browser_tab(vibex_backend::MutationRequest::new(
                    vibex_backend::BrowserTabOpenRequest {
                        session_id: bsid.clone(),
                        url: Some(target_url),
                    },
                ))
                .await
                .map_err(|err| {
                    format!("failed to open web link in browser tab: {}", err.message)
                })?;
            let snapshot = browser
                .browser_session_snapshot(bsid)
                .await
                .map_err(|err| format!("failed to snapshot browser session: {}", err.message))?;
            Ok::<_, String>((tab.tab_id, snapshot))
        });

        cx.spawn(async move |_, cx| {
            let outcome = match open_task.await {
                Ok(res) => res,
                Err(err) => Err(format!("browser link task aborted: {err}")),
            };
            match outcome {
                Ok((tab_id, snapshot)) => {
                    let _ = cx.update_window(handle, move |_, window, cx| {
                        let _ = entity.update(cx, |wb, cx| {
                            wb.bot_shell
                                .stage_manager
                                .browser_opening_sessions
                                .remove(&agent_sid);
                            wb.apply_bot_browser_snapshot(agent_sid.clone(), snapshot, window, cx);
                            if let Some(state) = wb
                                .bot_shell
                                .stage_manager
                                .browser_sessions
                                .get_mut(&agent_sid)
                            {
                                state.active_tab_id = Some(tab_id);
                            }
                            wb.sync_bot_browser_surface_activity(cx);
                            cx.notify();
                        });
                    });
                }
                Err(err) => {
                    tracing::warn!("bot browser stage link open failed: {err}");
                    let _ = cx.update_window(handle, move |_, _, cx| {
                        let _ = entity.update(cx, |wb, cx| {
                            wb.bot_shell
                                .stage_manager
                                .browser_opening_sessions
                                .remove(&agent_sid);
                            let still_empty_browser = wb.bot_shell.stage_manager.active_modality
                                == Some(BotStageModality::Browser)
                                && wb.active_bot_direct_session_id().as_ref() == Some(&agent_sid)
                                && wb
                                    .bot_shell
                                    .stage_manager
                                    .browser_sessions
                                    .get(&agent_sid)
                                    .is_none_or(|s| s.tabs.is_empty());
                            if still_empty_browser {
                                wb.bot_shell.stage_manager.open = false;
                                wb.bot_shell.stage_manager.fullscreen = false;
                                wb.bot_shell.stage_manager.active_modality = None;
                            }
                            let _ = crate::platform::open_external_url(&url);
                            cx.notify();
                        });
                    });
                }
            }
        })
        .detach();
        true
    }

    pub(super) fn create_bot_browser_tab_from_stage(&mut self, cx: &mut Context<Self>) {
        let Some(agent_sid) = self.active_bot_direct_session_id() else {
            return;
        };
        let Some(bsid) = self
            .bot_shell
            .stage_manager
            .browser_sessions
            .get(&agent_sid)
            .map(|s| s.browser_session_id.clone())
        else {
            if let Some((bot_id, _)) = self.current_direct_bot_and_session() {
                self.ensure_bot_browser_stage_ready(bot_id, None, cx);
            }
            return;
        };
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let Some(handle) = self.window_handle else {
            return;
        };
        let browser = facade.browser().clone();
        let entity = cx.weak_entity();
        let create_task = gpui_tokio::Tokio::spawn(cx, async move {
            let tab = browser
                .create_browser_tab(vibex_backend::MutationRequest::new(
                    vibex_backend::BrowserTabOpenRequest {
                        session_id: bsid.clone(),
                        url: None,
                    },
                ))
                .await?;
            let snapshot = browser.browser_session_snapshot(bsid).await?;
            Ok::<_, vibex_backend::BackendError>((tab.tab_id, snapshot))
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Ok((tab, snapshot))) = create_task.await {
                let _ = cx.update_window(handle, move |_, window, cx| {
                    let _ = entity.update(cx, |wb, cx| {
                        wb.apply_bot_browser_snapshot(agent_sid.clone(), snapshot, window, cx);
                        if let Some(state) = wb
                            .bot_shell
                            .stage_manager
                            .browser_sessions
                            .get_mut(&agent_sid)
                        {
                            state.active_tab_id = Some(tab);
                        }
                        wb.sync_bot_browser_surface_activity(cx);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    pub(in super::super) fn close_bot_browser_tab_from_ui(
        &mut self,
        tab_id_str: String,
        cx: &mut Context<Self>,
    ) {
        let Ok(tab_id) = BrowserTabId::parse(tab_id_str) else {
            return;
        };
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let browser = facade.browser().clone();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = browser
                .close_browser_tab(vibex_backend::MutationRequest::new(tab_id))
                .await;
        });
    }

    pub(in super::super) fn hand_back_bot_device_control_from_ui(
        &mut self,
        modality: BotStageModality,
        target_id: String,
        cx: &mut Context<Self>,
    ) {
        match modality {
            BotStageModality::Browser => {
                let Some(agent_sid) = self.active_bot_direct_session_id() else {
                    return;
                };
                let Some(bsid) = self
                    .bot_shell
                    .stage_manager
                    .browser_sessions
                    .get_mut(&agent_sid)
                    .map(|state| {
                        state.help_reason = None;
                        state.browser_session_id.clone()
                    })
                else {
                    return;
                };
                let Some(facade) = self.backend.clone() else {
                    return;
                };
                let browser = facade.browser().clone();
                let tokio = gpui_tokio::Tokio::handle(cx);
                tokio.spawn(async move {
                    let _ = browser
                        .resume_browser_agent_operations(vibex_backend::MutationRequest::new(bsid))
                        .await;
                });
                cx.notify();
            }
            BotStageModality::Phone => {
                let Some(facade) = self.backend.clone() else {
                    return;
                };
                let phone = facade.phone().clone();
                let tokio = gpui_tokio::Tokio::handle(cx);
                tokio.spawn(async move {
                    let _ = phone
                        .phone_handoff_device(vibex_backend::MutationRequest::new((
                            target_id,
                            PhoneHandoffDirection::FromUser,
                            "Returned to Bot from Bot Live Stage".to_string(),
                        )))
                        .await;
                });
                cx.notify();
            }
            BotStageModality::Computer | BotStageModality::Canvas | BotStageModality::Document => {}
        }
    }

    pub(in super::super) fn pause_bot_computer_from_ui(
        &mut self,
        paused: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(agent_sid) = self.active_bot_direct_session_id() else {
            return;
        };
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let computer = facade.computer().clone();
        let existing_csid = self
            .bot_shell
            .stage_manager
            .computer_session_by_agent
            .get(&agent_sid)
            .cloned();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let csid = match existing_csid {
                Some(id) => Some(id),
                None => computer
                    .computer_session_for_agent(agent_sid)
                    .await
                    .ok()
                    .flatten(),
            };
            let Some(csid) = csid else {
                return;
            };
            if paused {
                let _ = computer
                    .pause_computer(vibex_backend::MutationRequest::new((
                        csid,
                        "Paused from Bot Live Stage".to_string(),
                    )))
                    .await;
            } else {
                let _ = computer
                    .resume_computer(vibex_backend::MutationRequest::new(csid))
                    .await;
            }
        });
    }

    pub(in super::super) fn emergency_stop_bot_computer_from_ui(&mut self, cx: &mut Context<Self>) {
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let computer = facade.computer().clone();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = computer
                .stop_computer(vibex_backend::MutationRequest::new(
                    "Emergency stop from Bot Live Stage".to_string(),
                ))
                .await;
        });
    }

    pub(in super::super) fn release_bot_phone_from_ui(
        &mut self,
        device_id: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .bot_shell
            .stage_manager
            .docked_phone
            .as_ref()
            .is_some_and(|(id, _)| id == &device_id)
        {
            self.drop_bot_docked_phone(true);
        }
        let Some(facade) = self.backend.clone() else {
            return;
        };
        let phone = facade.phone().clone();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = phone
                .phone_release_device(vibex_backend::MutationRequest::new((device_id, false)))
                .await;
        });
        cx.notify();
    }

    fn dock_bot_computer_in_stage(
        &mut self,
        agent_session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let Some((computer, tokio)) = self.computer_backend_for_panel(cx) else {
            cx.notify();
            return;
        };

        // Close any Bot-owned floating computer window before docking in stage.
        self.bot_shell.stage_manager.floating_computer_open_task = None;
        if let Some(handle) = self.bot_shell.stage_manager.floating_computer_window.take() {
            defer_window_removal(handle, cx);
        }

        let reuse = self
            .bot_shell
            .stage_manager
            .docked_computer
            .as_ref()
            .is_some_and(|(sid, _)| sid == &agent_session_id);
        if !reuse {
            let backend = self.backend.clone();
            let surface = cx.new(|cx| {
                let mut s = ComputerSurface::new_in(
                    computer,
                    tokio,
                    ComputerPanelMode::Window,
                    agent_session_id.clone(),
                    backend,
                    cx,
                );
                s.set_docked(true, cx);
                s
            });
            let sid_for_sub = agent_session_id.clone();
            let sub =
                cx.subscribe(
                    &surface,
                    move |wb, _, event: &ComputerSurfaceEvent, cx| match event {
                        ComputerSurfaceEvent::DockRequested(false) => {
                            wb.detach_bot_computer_to_window(
                                ComputerPanelMode::Floating,
                                sid_for_sub.clone(),
                                cx,
                            );
                        }
                        ComputerSurfaceEvent::DockRequested(true) => {}
                        ComputerSurfaceEvent::ModeRequested(mode) => {
                            wb.detach_bot_computer_to_window(*mode, sid_for_sub.clone(), cx);
                        }
                        ComputerSurfaceEvent::Closed => {
                            wb.bot_shell.stage_manager.docked_computer = None;
                            wb.bot_shell.stage_manager.docked_computer_sub = None;
                            if wb.bot_shell.stage_manager.active_modality
                                == Some(BotStageModality::Computer)
                            {
                                wb.bot_shell.stage_manager.open = false;
                                wb.bot_shell.stage_manager.active_modality = None;
                            }
                            cx.notify();
                        }
                    },
                );
            self.bot_shell.stage_manager.docked_computer = Some((agent_session_id, surface));
            self.bot_shell.stage_manager.docked_computer_sub = Some(sub);
        }
        cx.notify();
    }

    fn detach_bot_computer_to_window(
        &mut self,
        mode: ComputerPanelMode,
        agent_session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let Some((computer, tokio)) = self.computer_backend_for_panel(cx) else {
            return;
        };

        self.bot_shell.stage_manager.docked_computer = None;
        self.bot_shell.stage_manager.docked_computer_sub = None;
        if self.bot_shell.stage_manager.active_modality == Some(BotStageModality::Computer) {
            self.bot_shell.stage_manager.open = false;
            self.bot_shell.stage_manager.active_modality = None;
        }
        if let Some(prev) = self.bot_shell.stage_manager.floating_computer_window.take() {
            defer_window_removal(prev, cx);
        }

        let options = if mode.is_floating() {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(360.0), px(225.0)),
                    cx,
                ))),
                kind: WindowKind::Floating,
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                #[cfg(target_os = "linux")]
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(240.0), px(150.0))),
                app_id: super::super::release_application_id()
                    .ok()
                    .map(str::to_string),
                icon: super::super::window_icon().ok(),
                ..Default::default()
            }
        } else {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(960.0), px(640.0)),
                    cx,
                ))),
                titlebar: Some(crate::titled_titlebar(locale::text(
                    "Computer control",
                    "电脑控制预览",
                    "電腦控制預覽",
                ))),
                window_min_size: Some(size(px(560.0), px(400.0))),
                app_id: super::super::release_application_id()
                    .ok()
                    .map(str::to_string),
                icon: super::super::window_icon().ok(),
                ..Default::default()
            }
        };

        let appearance = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let backend = self.backend.clone();
        let workbench = cx.weak_entity();
        let dock_sid = agent_session_id.clone();

        let open_window = cx.open_window(options, move |window, cx| {
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            let surface = cx.new(|cx| {
                ComputerSurface::new_in(
                    computer,
                    tokio,
                    mode,
                    agent_session_id.clone(),
                    backend.clone(),
                    cx,
                )
            });
            let surface_events = surface.clone();
            cx.subscribe(
                &surface_events,
                move |_, event: &ComputerSurfaceEvent, cx| {
                    let workbench = workbench.clone();
                    match event {
                        ComputerSurfaceEvent::ModeRequested(next_mode) => {
                            let next_mode = *next_mode;
                            let sid = dock_sid.clone();
                            let _ = workbench.update(cx, |wb, cx| {
                                wb.detach_bot_computer_to_window(next_mode, sid, cx);
                            });
                        }
                        ComputerSurfaceEvent::DockRequested(true) => {
                            let sid = dock_sid.clone();
                            let _ = workbench.update(cx, |wb, cx| {
                                wb.bot_shell.stage_manager.open = true;
                                wb.bot_shell.stage_manager.active_modality =
                                    Some(BotStageModality::Computer);
                                wb.dock_bot_computer_in_stage(sid, cx);
                            });
                        }
                        ComputerSurfaceEvent::DockRequested(false) => {}
                        ComputerSurfaceEvent::Closed => {
                            let _ = workbench.update(cx, |wb, cx| {
                                wb.bot_shell.stage_manager.floating_computer_open_task = None;
                                if let Some(h) =
                                    wb.bot_shell.stage_manager.floating_computer_window.take()
                                {
                                    defer_window_removal(h, cx);
                                }
                                cx.notify();
                            });
                        }
                    }
                },
            )
            .detach();
            surface
        });

        self.bot_shell.stage_manager.floating_computer_open_task =
            Some(cx.spawn(async move |this, cx| {
                let opened = open_window.await;
                let _ = this.update(cx, |wb, cx| {
                    wb.bot_shell.stage_manager.floating_computer_open_task = None;
                    if let Ok(handle) = opened {
                        wb.bot_shell.stage_manager.floating_computer_window = Some(handle.into());
                    }
                    cx.notify();
                });
            }));
        cx.notify();
    }

    fn resolve_bot_phone_device_id(&self) -> Option<String> {
        if let Some(sid) = self.active_bot_direct_session_id()
            && let Some(lease) = self.bot_phone_active_lease_for_session(sid.as_str())
        {
            return Some(lease.device_id);
        }
        self.bot_phone_device_summaries()
            .into_iter()
            .find(|d| d.online)
            .map(|d| d.device_id)
    }

    fn stop_bot_phone_stream_background(&self, device_id: String) {
        if let Some(backend) = self.backend.clone()
            && backend
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneControl)
            && let Some(tokio) = self.computer_tokio.clone()
        {
            let phone = backend.phone().clone();
            tokio.spawn(async move {
                let _ = phone
                    .phone_stream_stop(vibex_backend::MutationRequest::new(device_id))
                    .await;
            });
        }
    }

    pub(super) fn drop_bot_docked_phone(&mut self, stop_stream: bool) {
        self.bot_shell.stage_manager.docked_phone_sub = None;
        if let Some((device_id, _)) = self.bot_shell.stage_manager.docked_phone.take()
            && stop_stream
        {
            self.stop_bot_phone_stream_background(device_id);
        }
    }

    fn dock_bot_phone_in_stage(
        &mut self,
        device_id: String,
        agent_session_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone().filter(|facade| {
            facade
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneStream)
        }) else {
            cx.notify();
            return;
        };
        let tokio = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));

        // Close any Bot-owned floating phone window while keeping stream alive
        // if handing over the exact same device.
        self.bot_shell.stage_manager.floating_phone_open_task = None;
        let prev_window = self.bot_shell.stage_manager.floating_phone_window.take();
        let prev_device = self.bot_shell.stage_manager.floating_phone_device_id.take();
        if let Some(prev_id) = prev_device
            && prev_id != device_id
        {
            self.stop_bot_phone_stream_background(prev_id);
        }
        if let Some(prev_handle) = prev_window {
            defer_window_removal(prev_handle, cx);
        }

        let reuse = self
            .bot_shell
            .stage_manager
            .docked_phone
            .as_ref()
            .is_some_and(|(existing, _)| existing == &device_id);
        if !reuse {
            let stop_old = self
                .bot_shell
                .stage_manager
                .docked_phone
                .as_ref()
                .is_some_and(|(existing, _)| existing != &device_id);
            self.drop_bot_docked_phone(stop_old);

            let phone = backend.phone().clone();
            let preview_max_width = self.ui_state.phone.live_preview_max_width;
            let relay_allowed = self.ui_state.phone.live_preview_route.allows_relay();
            if let Some(runtime) = self.local_authority() {
                runtime.set_relay_live_preview(relay_allowed);
            } else {
                let phone_for_pref = phone.clone();
                tokio.spawn(async move {
                    let _ = phone_for_pref
                        .set_phone_relay_live_preview(vibex_backend::MutationRequest::new(
                            relay_allowed,
                        ))
                        .await;
                });
            }

            let device_for_panel = device_id.clone();
            let sid_for_panel = agent_session_id.clone();
            let surface = cx.new(|cx| {
                let mut s = PhoneSurface::new_in(
                    phone,
                    tokio,
                    ComputerPanelMode::Window,
                    device_for_panel,
                    sid_for_panel,
                    preview_max_width,
                    cx,
                );
                s.set_docked(true, cx);
                s
            });
            let device_for_sub = device_id.clone();
            let sid_for_sub = agent_session_id;
            let sub = cx.subscribe(
                &surface,
                move |wb, _, event: &PhoneSurfaceEvent, cx| match event {
                    PhoneSurfaceEvent::DockRequested(false) => {
                        wb.detach_bot_phone_to_window(
                            ComputerPanelMode::Floating,
                            device_for_sub.clone(),
                            sid_for_sub.clone(),
                            cx,
                        );
                    }
                    PhoneSurfaceEvent::DockRequested(true) => {}
                    PhoneSurfaceEvent::ModeRequested(mode) => {
                        wb.detach_bot_phone_to_window(
                            *mode,
                            device_for_sub.clone(),
                            sid_for_sub.clone(),
                            cx,
                        );
                    }
                    PhoneSurfaceEvent::Closed => {
                        wb.drop_bot_docked_phone(true);
                        if wb.bot_shell.stage_manager.active_modality
                            == Some(BotStageModality::Phone)
                        {
                            wb.bot_shell.stage_manager.open = false;
                            wb.bot_shell.stage_manager.active_modality = None;
                        }
                        cx.notify();
                    }
                },
            );
            self.bot_shell.stage_manager.docked_phone = Some((device_id, surface));
            self.bot_shell.stage_manager.docked_phone_sub = Some(sub);
        }
        cx.notify();
    }

    fn detach_bot_phone_to_window(
        &mut self,
        mode: ComputerPanelMode,
        device_id: String,
        agent_session_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone().filter(|facade| {
            facade
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneStream)
        }) else {
            return;
        };
        let tokio = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));

        // Hand over stream smoothly without stopping it when popping out.
        self.drop_bot_docked_phone(false);
        if self.bot_shell.stage_manager.active_modality == Some(BotStageModality::Phone) {
            self.bot_shell.stage_manager.open = false;
            self.bot_shell.stage_manager.active_modality = None;
        }
        if let Some(prev) = self.bot_shell.stage_manager.floating_phone_window.take() {
            defer_window_removal(prev, cx);
        }

        let phone = backend.phone().clone();
        let preview_max_width = self.ui_state.phone.live_preview_max_width;
        let relay_allowed = self.ui_state.phone.live_preview_route.allows_relay();
        if let Some(runtime) = self.local_authority() {
            runtime.set_relay_live_preview(relay_allowed);
        } else {
            let phone_for_pref = phone.clone();
            tokio.spawn(async move {
                let _ = phone_for_pref
                    .set_phone_relay_live_preview(vibex_backend::MutationRequest::new(
                        relay_allowed,
                    ))
                    .await;
            });
        }

        let options = if mode.is_floating() {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(252.0), px(540.0)),
                    cx,
                ))),
                kind: WindowKind::Floating,
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                #[cfg(target_os = "linux")]
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(180.0), px(380.0))),
                app_id: super::super::release_application_id()
                    .ok()
                    .map(str::to_string),
                icon: super::super::window_icon().ok(),
                ..Default::default()
            }
        } else {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(400.0), px(800.0)),
                    cx,
                ))),
                titlebar: Some(crate::titled_titlebar(locale::text(
                    "Phone preview",
                    "手机实时画面",
                    "手機即時畫面",
                ))),
                window_min_size: Some(size(px(300.0), px(580.0))),
                app_id: super::super::release_application_id()
                    .ok()
                    .map(str::to_string),
                icon: super::super::window_icon().ok(),
                ..Default::default()
            }
        };

        let appearance = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let workbench = cx.weak_entity();
        let dev_panel = device_id.clone();
        let dev_events = device_id.clone();
        let sid_panel = agent_session_id.clone();
        let sid_events = agent_session_id;

        let open_window = cx.open_window(options, move |window, cx| {
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            let surface = cx.new(|cx| {
                PhoneSurface::new_in(
                    phone,
                    tokio,
                    mode,
                    dev_panel,
                    sid_panel,
                    preview_max_width,
                    cx,
                )
            });
            let surface_events = surface.clone();
            cx.subscribe(&surface_events, move |_, event: &PhoneSurfaceEvent, cx| {
                let workbench = workbench.clone();
                match event {
                    PhoneSurfaceEvent::ModeRequested(next_mode) => {
                        let next_mode = *next_mode;
                        let dev = dev_events.clone();
                        let sid = sid_events.clone();
                        let _ = workbench.update(cx, |wb, cx| {
                            wb.detach_bot_phone_to_window(next_mode, dev, sid, cx);
                        });
                    }
                    PhoneSurfaceEvent::DockRequested(true) => {
                        let dev = dev_events.clone();
                        let sid = sid_events.clone();
                        let _ = workbench.update(cx, |wb, cx| {
                            wb.bot_shell.stage_manager.open = true;
                            wb.bot_shell.stage_manager.active_modality =
                                Some(BotStageModality::Phone);
                            wb.dock_bot_phone_in_stage(dev, sid, cx);
                        });
                    }
                    PhoneSurfaceEvent::DockRequested(false) => {}
                    PhoneSurfaceEvent::Closed => {
                        let dev = dev_events.clone();
                        let _ = workbench.update(cx, |wb, cx| {
                            wb.bot_shell.stage_manager.floating_phone_open_task = None;
                            wb.bot_shell.stage_manager.floating_phone_device_id = None;
                            if let Some(h) = wb.bot_shell.stage_manager.floating_phone_window.take()
                            {
                                defer_window_removal(h, cx);
                            }
                            wb.stop_bot_phone_stream_background(dev);
                            cx.notify();
                        });
                    }
                }
            })
            .detach();
            surface
        });

        self.bot_shell.stage_manager.floating_phone_device_id = Some(device_id);
        self.bot_shell.stage_manager.floating_phone_open_task =
            Some(cx.spawn(async move |this, cx| {
                let opened = open_window.await;
                let _ = this.update(cx, |wb, cx| {
                    wb.bot_shell.stage_manager.floating_phone_open_task = None;
                    if let Ok(handle) = opened {
                        wb.bot_shell.stage_manager.floating_phone_window = Some(handle.into());
                    }
                    cx.notify();
                });
            }));
        cx.notify();
    }

    /// Renders the unified right-side `Bot Live Stage` companion pane beside
    /// `bot-nsh-main` (Browser / Computer / Phone / Agent Canvas).
    pub(in super::super) fn render_bot_live_stage(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.bot_shell.stage_manager.open {
            if self.bot_shell.canvas_manager.side_panel.is_some() {
                return self.render_bot_canvas_side_panel(cx);
            }
            return None;
        }

        let modality = self.bot_shell.stage_manager.active_modality?;
        let active_sid = self.active_bot_direct_session_id();
        let active_bot_id = self.current_direct_bot_and_session().map(|(bid, _)| bid)?;

        // Never paint an empty right-side pane when the active modality has
        // nothing live or in-flight to display.
        let browser_has_surface = active_sid.as_ref().is_some_and(|sid| {
            self.bot_shell
                .stage_manager
                .browser_sessions
                .get(sid)
                .is_some_and(|s| !s.tabs.is_empty() && !s.surfaces.is_empty())
        });
        let browser_is_opening = active_sid.as_ref().is_some_and(|sid| {
            self.bot_shell
                .stage_manager
                .browser_opening_sessions
                .contains(sid)
        });
        let document_docked_for_bot = self
            .bot_shell
            .stage_manager
            .docked_document
            .as_ref()
            .is_some_and(|(bid, _, _)| bid == &active_bot_id);
        let active_has_content = match modality {
            BotStageModality::Browser => browser_has_surface || browser_is_opening,
            BotStageModality::Computer => self.bot_shell.stage_manager.docked_computer.is_some(),
            BotStageModality::Phone => self.bot_shell.stage_manager.docked_phone.is_some(),
            BotStageModality::Canvas => self.bot_shell.canvas_manager.side_panel.is_some(),
            BotStageModality::Document => document_docked_for_bot,
        };
        if !active_has_content {
            return None;
        }

        // Collect all modalities currently present in this Bot session so the
        // switcher only shows real live slots (never empty placeholders).
        let mut available_modalities = Vec::new();
        if browser_has_surface || browser_is_opening {
            available_modalities.push(BotStageModality::Browser);
        }
        if active_sid.as_ref().is_some_and(|sid| {
            self.bot_shell
                .stage_manager
                .computer_active_sessions
                .contains(sid)
                || self
                    .bot_shell
                    .stage_manager
                    .computer_paused_sessions
                    .contains(sid)
        }) || self.bot_shell.stage_manager.docked_computer.is_some()
        {
            available_modalities.push(BotStageModality::Computer);
        }
        if active_sid.as_ref().is_some_and(|sid| {
            self.bot_phone_active_lease_for_session(sid.as_str())
                .is_some()
        }) || self.bot_shell.stage_manager.docked_phone.is_some()
        {
            available_modalities.push(BotStageModality::Phone);
        }
        if self.bot_shell.canvas_manager.side_panel.is_some() {
            available_modalities.push(BotStageModality::Canvas);
        }
        if document_docked_for_bot
            || self
                .bot_shell
                .stage_manager
                .document_target_by_bot
                .contains_key(&active_bot_id)
        {
            available_modalities.push(BotStageModality::Document);
        }

        // Delegate single-modality Agent Canvas straight to its specialized header
        // when no other device stage is active, keeping 100% existing UX intact.
        if modality == BotStageModality::Canvas && available_modalities.len() <= 1 {
            return self.render_bot_canvas_side_panel(cx);
        }

        let viewport_w: f32 = window.viewport_size().width.into();
        let forced_narrow_fullscreen = should_force_narrow_fullscreen(viewport_w, modality);
        let effective_fullscreen =
            self.bot_shell.stage_manager.fullscreen || forced_narrow_fullscreen;

        let modality_label = |m: BotStageModality| match m {
            BotStageModality::Browser => locale::text("Browser", "浏览器", "瀏覽器"),
            BotStageModality::Computer => locale::text("Computer", "电脑", "電腦"),
            BotStageModality::Phone => locale::text("Phone", "手机", "手機"),
            BotStageModality::Canvas => locale::text("Canvas", "画布", "畫布"),
            BotStageModality::Document => locale::text("Document", "文档", "文件"),
        };

        let leading_el: AnyElement = if available_modalities.len() > 1 {
            let mut switcher = h_flex().items_center().gap_1().flex_1().min_w_0();
            for m in available_modalities {
                let selected = m == modality;
                let bid = active_bot_id.clone();
                switcher = switcher.child(
                    Button::new(format!("bot-stage-tab-{m:?}"))
                        .xsmall()
                        .when(selected, |b| b.secondary())
                        .when(!selected, |b| b.ghost())
                        .label(modality_label(m))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_bot_stage_from_ui(bid.clone(), m, None, cx);
                        })),
                );
            }
            switcher.into_any_element()
        } else {
            let title_text = match modality {
                BotStageModality::Browser => active_sid
                    .as_ref()
                    .and_then(|sid| self.bot_shell.stage_manager.browser_sessions.get(sid))
                    .and_then(|s| s.active_tab())
                    .map(browser_tab_display_title)
                    .unwrap_or_else(|| locale::text("Browser", "浏览器", "瀏覽器").to_string()),
                BotStageModality::Computer => active_sid
                    .as_ref()
                    .and_then(|sid| {
                        self.bot_shell
                            .stage_manager
                            .computer_target_by_session
                            .get(sid)
                    })
                    .cloned()
                    .unwrap_or_else(|| {
                        locale::text("Computer", "电脑控制", "電腦控制").to_string()
                    }),
                BotStageModality::Phone => active_sid
                    .as_ref()
                    .and_then(|sid| {
                        self.bot_phone_active_lease_for_session(sid.as_str())
                            .map(|l| l.device_name)
                    })
                    .unwrap_or_else(|| locale::text("Phone", "手机画面", "手機畫面").to_string()),
                BotStageModality::Canvas => self
                    .bot_shell
                    .canvas_manager
                    .side_panel
                    .as_ref()
                    .map(|p| p.meta.surface.title.clone())
                    .unwrap_or_else(|| locale::text("Canvas", "画布", "畫布").to_string()),
                BotStageModality::Document => self
                    .bot_shell
                    .stage_manager
                    .docked_document
                    .as_ref()
                    .and_then(|(_, p, _)| {
                        std::path::Path::new(p)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| locale::text("Document", "文档", "文件").to_string()),
            };
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(7.0))
                        .flex_none()
                        .rounded_full()
                        .bg(cx.theme().success),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(title_text),
                )
                .into_any_element()
        };

        let mut trailing = h_flex().flex_none().items_center().gap_1();

        match modality {
            BotStageModality::Browser => {
                trailing = trailing.child(
                    Button::new("bot-stage-browser-new-tab")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Plus)
                        .tooltip(locale::text("New tab", "新建标签页", "新增分頁"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.create_bot_browser_tab_from_stage(cx);
                        })),
                );
            }
            BotStageModality::Computer => {
                let sid_pop = active_sid.clone();
                trailing = trailing
                    .child(
                        Button::new("bot-stage-computer-stop")
                            .xsmall()
                            .danger()
                            .label(locale::text("Emergency stop", "紧急停止", "緊急停止"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emergency_stop_bot_computer_from_ui(cx);
                            })),
                    )
                    .child(
                        Button::new("bot-stage-computer-popout")
                            .xsmall()
                            .ghost()
                            .label(locale::text("Pop out", "弹出浮窗", "彈出浮窗"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.detach_bot_computer_to_window(
                                    ComputerPanelMode::Floating,
                                    sid_pop.clone(),
                                    cx,
                                );
                            })),
                    );
            }
            BotStageModality::Phone => {
                if let Some((dev_id, _)) = self.bot_shell.stage_manager.docked_phone.as_ref() {
                    let dev_release = dev_id.clone();
                    let dev_pop = dev_id.clone();
                    let sid_pop = active_sid.as_ref().map(|s| s.as_str().to_string());
                    trailing = trailing
                        .child(
                            Button::new("bot-stage-phone-release")
                                .xsmall()
                                .ghost()
                                .label(locale::text("Release phone", "释放手机", "釋放手機"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.release_bot_phone_from_ui(dev_release.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new("bot-stage-phone-popout")
                                .xsmall()
                                .ghost()
                                .label(locale::text("Pop out", "弹出浮窗", "彈出浮窗"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.detach_bot_phone_to_window(
                                        ComputerPanelMode::Floating,
                                        dev_pop.clone(),
                                        sid_pop.clone(),
                                        cx,
                                    );
                                })),
                        );
                }
            }
            BotStageModality::Canvas | BotStageModality::Document => {}
        }

        // Fullscreen + Collapse controls.
        trailing = trailing
            .when(!forced_narrow_fullscreen, |bar| {
                bar.child(
                    Button::new("bot-stage-fullscreen")
                        .xsmall()
                        .ghost()
                        .icon(if effective_fullscreen {
                            IconName::Minimize
                        } else {
                            IconName::Maximize
                        })
                        .tooltip(if effective_fullscreen {
                            locale::text("Restore split view", "还原分栏", "還原分割檢視")
                        } else {
                            locale::text("Full screen", "全屏查看", "全螢幕檢視")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bot_shell.stage_manager.fullscreen =
                                !this.bot_shell.stage_manager.fullscreen;
                            this.bot_shell.stage_manager.resize_drag = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("bot-stage-close")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip(locale::text(
                        "Hide panel (keeps background control running)",
                        "收起右侧画面（不中断后台控制）",
                        "收起右側畫面（不中斷後台控制）",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_bot_stage_from_ui(cx);
                    })),
            );

        let header = h_flex()
            .id("bot-live-stage-header")
            .w_full()
            .h(px(40.0))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .bg(cx.theme().secondary.opacity(0.45))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(leading_el)
            .child(trailing);

        // Optional urgent human-in-the-loop banner (Browser help/takeover or Phone handoff).
        let handoff_banner =
            self.render_bot_stage_handoff_banner(modality, active_sid.as_ref(), cx);

        // Optional multi-tab bar when Bot Browser has 2+ tabs.
        let browser_tab_bar = if modality == BotStageModality::Browser {
            self.render_bot_browser_tab_strip(active_sid.as_ref(), cx)
        } else {
            None
        };

        // Modality viewport body.
        let body: AnyElement = match modality {
            BotStageModality::Browser => {
                let surface = active_sid
                    .as_ref()
                    .and_then(|sid| self.bot_shell.stage_manager.browser_sessions.get(sid))
                    .and_then(|state| {
                        let key = state
                            .active_tab_id
                            .as_ref()
                            .map(|t| t.as_str())
                            .or_else(|| state.tabs.first().map(|t| t.tab_id.as_str()))?;
                        state.surfaces.get(key).cloned()
                    });
                if let Some(browser) = surface {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .bg(cx.theme().background)
                        .child(browser)
                        .into_any_element()
                } else {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .px_6()
                        .child(
                            Icon::new(IconName::Globe)
                                .size(px(22.0))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "Starting embedded browser",
                                    "正在打开内置浏览器",
                                    "正在開啟內建瀏覽器",
                                )),
                        )
                        .into_any_element()
                }
            }
            BotStageModality::Computer => {
                if let Some((_, surface)) = self.bot_shell.stage_manager.docked_computer.as_ref() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .bg(cx.theme().background)
                        .child(surface.clone())
                        .into_any_element()
                } else {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .px_6()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Computer control is unavailable on this host",
                                    "当前宿主机未就绪电脑控制能力",
                                    "目前宿主機未就緒電腦控制能力",
                                )),
                        )
                        .into_any_element()
                }
            }
            BotStageModality::Phone => {
                if let Some((_, surface)) = self.bot_shell.stage_manager.docked_phone.as_ref() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .bg(cx.theme().background)
                        .child(surface.clone())
                        .into_any_element()
                } else {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .px_6()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "No paired phone is connected right now",
                                    "当前未连接已配对的手机设备",
                                    "目前未連線已配對的手機裝置",
                                )),
                        )
                        .into_any_element()
                }
            }
            BotStageModality::Canvas => self
                .render_bot_canvas_side_panel_embedded(cx)
                .unwrap_or_else(|| div().flex_1().into_any_element()),
            BotStageModality::Document => {
                // Lazily materialize PdfSurface on the first frame where `window` is available.
                if let Some((_, _, doc)) = self.bot_shell.stage_manager.docked_document.as_mut()
                    && let BotDockedDocument::PdfPending(pdf_path) = doc
                {
                    let path = pdf_path.clone();
                    let surface = cx.new(|cx| {
                        crate::pdf_surface::PdfSurface::new(
                            vibex_content::PdfiumEngine::discover_library_path(),
                            Some(path),
                            None,
                            window,
                            cx,
                        )
                    });
                    *doc = BotDockedDocument::Pdf(surface);
                }
                if let Some((_, _, doc)) = self.bot_shell.stage_manager.docked_document.as_ref() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .bg(cx.theme().background)
                        .child(doc.render_element())
                        .into_any_element()
                } else {
                    div().flex_1().into_any_element()
                }
            }
        };

        let stage_col = v_flex()
            .id("bot-live-stage-panel")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .when(!effective_fullscreen, |el| {
                el.border_l_1().border_color(cx.theme().border)
            })
            .child(header)
            .when_some(handoff_banner, |el, banner| el.child(banner))
            .when_some(browser_tab_bar, |el, strip| el.child(strip))
            .child(body);

        if effective_fullscreen {
            return Some(stage_col.into_any_element());
        }

        let max_share = bot_stage_max_share(modality);
        let container_w = self.bot_shell.stage_manager.container_width_px.get();
        let (clamp_min_w, clamp_max_w) = bot_stage_width_limits(modality, container_w);
        let width = self
            .bot_shell
            .stage_manager
            .resolve_width_px(modality)
            .clamp(clamp_min_w, clamp_max_w);
        let shell_min_w = if container_w.is_finite() && container_w > 1.0 {
            clamp_min_w.min(container_w)
        } else {
            clamp_min_w
        };
        let resize_active = self.bot_shell.stage_manager.resize_drag.is_some();
        let seam_key = resize_seam::seam_hover_key("bot-live-stage");
        let mod_resize = modality;
        let increment_target = cx.weak_entity();
        let decrement_target = cx.weak_entity();
        let resize_handle = div()
            .id("bot-live-stage-resize-handle")
            .role(Role::Splitter)
            .aria_label(locale::text(
                "Resize device panel",
                "调整设备分栏宽度",
                "調整裝置分欄寬度",
            ))
            .aria_numeric_value(width as f64)
            .aria_numeric_value_step(BOT_STAGE_RESIZE_KEYBOARD_STEP_PX as f64)
            .aria_min_numeric_value(clamp_min_w as f64)
            .aria_max_numeric_value(clamp_max_w as f64)
            .aria_orientation(Orientation::Vertical)
            .focusable()
            .tab_index(0)
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-3.0))
            .w(px(6.0))
            .cursor_col_resize()
            .occlude()
            .on_hover(hover_listener(cx.entity_id(), seam_key.clone()))
            .focus_visible(|style| style.bg(cx.theme().border.opacity(0.16)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let delta = match event.keystroke.key.as_str() {
                    "left" => BOT_STAGE_RESIZE_KEYBOARD_STEP_PX,
                    "right" => -BOT_STAGE_RESIZE_KEYBOARD_STEP_PX,
                    _ => return,
                };
                this.adjust_bot_stage_width(mod_resize, delta, cx);
                cx.stop_propagation();
            }))
            .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| {
                let _ = increment_target.update(cx, |this, cx| {
                    this.adjust_bot_stage_width(mod_resize, BOT_STAGE_RESIZE_KEYBOARD_STEP_PX, cx);
                });
            })
            .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| {
                let _ = decrement_target.update(cx, |this, cx| {
                    this.adjust_bot_stage_width(mod_resize, -BOT_STAGE_RESIZE_KEYBOARD_STEP_PX, cx);
                });
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        this.bot_shell.stage_manager.resize_drag = None;
                        this.bot_shell.stage_manager.reset_width_px(mod_resize);
                        cx.notify();
                        return;
                    }
                    this.bot_shell.stage_manager.resize_drag = Some(BotStageResizeDragState {
                        modality: mod_resize,
                        start_window_x: f32::from(ev.position.x),
                        start_width: width,
                        min_width: clamp_min_w,
                        max_width: clamp_max_w,
                    });
                    cx.notify();
                }),
            )
            .on_drag(BotStageResizeDrag, |_, _, _, cx| {
                cx.new(|_| BotStageResizeDrag)
            })
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<BotStageResizeDrag>, _, cx| {
                    cx.stop_propagation();
                    this.update_bot_stage_resize(f32::from(event.event.position.x), cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_bot_stage_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_bot_stage_resize(cx)),
            )
            .child(
                resize_seam::seam_line(&seam_key, cx.theme().border, false, resize_active, false)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(3.0))
                    .w(px(1.0)),
            );

        // Size and cap the direct child of `bot-nsh-main`'s flex row so
        // `max_w(relative(max_share))` resolves against the full Bot workspace
        // width rather than an inner wrapper, keeping the stage flush to the
        // right edge with zero dead space.
        Some(
            div()
                .id("bot-live-stage-shell")
                .relative()
                .h_full()
                .min_h_0()
                .w(px(width))
                .min_w(px(shell_min_w))
                .max_w(gpui::relative(max_share))
                .flex_none()
                .child(stage_col)
                .child(resize_handle)
                .into_any_element(),
        )
    }

    fn render_bot_stage_handoff_banner(
        &self,
        modality: BotStageModality,
        active_sid: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sid = active_sid?;
        match modality {
            BotStageModality::Browser => {
                let state = self.bot_shell.stage_manager.browser_sessions.get(sid)?;
                let urgent_reason = state.needs_human();
                let can_hand_back = state.execution_source == BrowserExecutionSource::User
                    && (state.help_reason.is_some()
                        || state.tabs.iter().any(|t| t.owner == BrowserTabOwner::Agent));
                if urgent_reason.is_none() && !can_hand_back {
                    return None;
                }
                let message = urgent_reason.unwrap_or_else(|| {
                    locale::text(
                        "You have control of this browser tab",
                        "当前由你接管该浏览器页面",
                        "目前由你接管該瀏覽器頁面",
                    )
                    .to_string()
                });
                let target_id = state
                    .active_tab_id
                    .as_ref()
                    .map(|t| t.as_str().to_string())
                    .unwrap_or_default();
                Some(
                    h_flex()
                        .w_full()
                        .flex_none()
                        .px_3()
                        .py_1p5()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .bg(cx.theme().warning.opacity(0.12))
                        .border_b_1()
                        .border_color(cx.theme().warning.opacity(0.28))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(message),
                        )
                        .when(can_hand_back, |el| {
                            el.child(
                                Button::new("bot-stage-browser-handback")
                                    .xsmall()
                                    .primary()
                                    .label(locale::text(
                                        "Done, hand back to Bot",
                                        "我已处理完，交还 Bot",
                                        "我已處理完，交還 Bot",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.hand_back_bot_device_control_from_ui(
                                            BotStageModality::Browser,
                                            target_id.clone(),
                                            cx,
                                        );
                                    })),
                            )
                        })
                        .into_any_element(),
                )
            }
            BotStageModality::Phone => {
                let lease = self.bot_phone_active_lease_for_session(sid.as_str())?;
                if lease.control_state != PhoneControlState::UserTakeover {
                    return None;
                }
                let device_id = lease.device_id;
                Some(
                    h_flex()
                        .w_full()
                        .flex_none()
                        .px_3()
                        .py_1p5()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .bg(cx.theme().warning.opacity(0.12))
                        .border_b_1()
                        .border_color(cx.theme().warning.opacity(0.28))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "Phone handed off for manual input",
                                    "手机已交给你操作，完成后可交还 Bot",
                                    "手機已交給你操作，完成後可交還 Bot",
                                )),
                        )
                        .child(
                            Button::new("bot-stage-phone-handback")
                                .xsmall()
                                .primary()
                                .label(locale::text(
                                    "Return to Bot",
                                    "处理完成，交还 Bot",
                                    "處理完成，交還 Bot",
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hand_back_bot_device_control_from_ui(
                                        BotStageModality::Phone,
                                        device_id.clone(),
                                        cx,
                                    );
                                })),
                        )
                        .into_any_element(),
                )
            }
            BotStageModality::Computer | BotStageModality::Canvas | BotStageModality::Document => {
                None
            }
        }
    }

    fn render_bot_browser_tab_strip(
        &self,
        active_sid: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sid = active_sid?;
        let state = self.bot_shell.stage_manager.browser_sessions.get(sid)?;
        if state.tabs.len() <= 1 {
            return None;
        }
        let active_tab_id = state.active_tab_id.as_ref();
        let mut row = h_flex()
            .id("bot-stage-browser-tabs")
            .w_full()
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .overflow_hidden()
            .bg(cx.theme().secondary.opacity(0.25))
            .border_b_1()
            .border_color(cx.theme().border);

        for tab in &state.tabs {
            let is_active = active_tab_id == Some(&tab.tab_id);
            let label = browser_tab_display_title(tab);
            let sid_select = sid.clone();
            let tid_select = tab.tab_id.clone();
            let tid_close = tab.tab_id.as_str().to_string();

            row = row.child(
                h_flex()
                    .h(px(24.0))
                    .max_w(px(176.0))
                    .px_2()
                    .gap_1()
                    .items_center()
                    .rounded(px(6.0))
                    .when(is_active, |el| {
                        el.bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                    })
                    .when(!is_active, |el| el.hover(|s| s.bg(cx.theme().secondary)))
                    .child(
                        div()
                            .id(format!("bot-browser-tab-sel-{}", tab.tab_id.as_str()))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .cursor_pointer()
                            .text_color(if is_active {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(label)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(st) = this
                                        .bot_shell
                                        .stage_manager
                                        .browser_sessions
                                        .get_mut(&sid_select)
                                    {
                                        st.active_tab_id = Some(tid_select.clone());
                                    }
                                    this.sync_bot_browser_surface_activity(cx);
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        Button::new(format!("bot-browser-tab-close-{}", tab.tab_id.as_str()))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_bot_browser_tab_from_ui(tid_close.clone(), cx);
                            })),
                    ),
            );
        }

        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_stage_manager_uses_portrait_width_for_phone_and_landscape_for_others() {
        let mut mgr = BotStageManager::default();
        assert_eq!(
            mgr.resolve_width_px(BotStageModality::Phone),
            BOT_STAGE_PORTRAIT_DEFAULT_WIDTH_PX
        );
        assert_eq!(
            mgr.resolve_width_px(BotStageModality::Browser),
            BOT_STAGE_LANDSCAPE_DEFAULT_WIDTH_PX
        );
        assert_eq!(
            mgr.resolve_width_px(BotStageModality::Computer),
            BOT_STAGE_LANDSCAPE_DEFAULT_WIDTH_PX
        );

        mgr.adjust_width_px(BotStageModality::Phone, 500.0);
        assert_eq!(
            mgr.resolve_width_px(BotStageModality::Phone),
            BOT_STAGE_PORTRAIT_MAX_WIDTH_PX
        );
        assert_eq!(
            mgr.resolve_width_px(BotStageModality::Browser),
            BOT_STAGE_LANDSCAPE_DEFAULT_WIDTH_PX
        );
    }

    #[test]
    fn narrow_window_forces_fullscreen_for_browser_and_canvas_only() {
        assert!(should_force_narrow_fullscreen(
            920.0,
            BotStageModality::Browser
        ));
        assert!(should_force_narrow_fullscreen(
            920.0,
            BotStageModality::Canvas
        ));
        assert!(!should_force_narrow_fullscreen(
            920.0,
            BotStageModality::Phone
        ));
        assert!(!should_force_narrow_fullscreen(
            920.0,
            BotStageModality::Computer
        ));
        assert!(!should_force_narrow_fullscreen(
            1280.0,
            BotStageModality::Browser
        ));
    }

    #[test]
    fn browser_tab_display_title_prefers_title_then_url_host() {
        let make_tab = |title: &str, url: &str| BrowserTab {
            tab_id: BrowserTabId::new(),
            url: url.to_string(),
            title: title.to_string(),
            status: vibex_core::BrowserTabStatus::Ready,
            owner: BrowserTabOwner::Agent,
            agent_session_id: None,
            created_at_ms: 0,
            last_activity_at_ms: 0,
            generation: 1,
            can_go_back: false,
            can_go_forward: false,
        };
        assert_eq!(
            browser_tab_display_title(&make_tab("Pull Request #118", "https://github.com/a/b")),
            "Pull Request #118"
        );
        assert_eq!(
            browser_tab_display_title(&make_tab("", "https://github.com/vibex/pulls")),
            "github.com"
        );
    }

    #[test]
    fn bot_stage_width_limits_respect_share_and_minimum_chat_width() {
        // Wide Bot container (e.g. 1259 px): share cap (62% / 46%) wins.
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Browser, 1259.0),
            (BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX, 780.0)
        );
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Computer, 1259.0),
            (BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX, 780.0)
        );
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Phone, 1259.0),
            (BOT_STAGE_PORTRAIT_MIN_WIDTH_PX, 579.0)
        );

        // Medium Bot container (900 px): preserving 420 px chat caps Browser at 480 px.
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Browser, 900.0),
            (BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX, 480.0)
        );

        // Ultrawide container: hard max cap applies.
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Browser, 2400.0),
            (
                BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX,
                BOT_STAGE_LANDSCAPE_MAX_WIDTH_PX
            )
        );
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Phone, 2400.0),
            (
                BOT_STAGE_PORTRAIT_MIN_WIDTH_PX,
                BOT_STAGE_PORTRAIT_MAX_WIDTH_PX
            )
        );

        // Unmeasured first frame: falls back cleanly to orientation hard limits.
        assert_eq!(
            bot_stage_width_limits(BotStageModality::Browser, 0.0),
            (
                BOT_STAGE_LANDSCAPE_MIN_WIDTH_PX,
                BOT_STAGE_LANDSCAPE_MAX_WIDTH_PX
            )
        );
    }

    #[test]
    fn resized_bot_stage_width_widens_left_and_narrows_right_within_bounds() {
        // Dragging the left seam leftward (smaller x) widens the right panel.
        assert_eq!(
            resized_bot_stage_width(540.0, 700.0, 620.0, 360.0, 780.0),
            620.0
        );
        // Dragging rightward (larger x) narrows it and clamps to min_width.
        assert_eq!(
            resized_bot_stage_width(540.0, 700.0, 980.0, 360.0, 780.0),
            360.0
        );
        // Dragging far leftward clamps cleanly to max_width.
        assert_eq!(
            resized_bot_stage_width(540.0, 700.0, 100.0, 360.0, 780.0),
            780.0
        );
    }

    #[test]
    fn bot_web_links_open_in_stage_only_when_embedded_mode_and_stage_host_are_ready() {
        assert!(should_open_bot_web_link_in_stage(
            BrowserLinkOpenMode::EmbeddedBrowser,
            true,
            true,
            true,
        ));
        assert!(!should_open_bot_web_link_in_stage(
            BrowserLinkOpenMode::SystemDefault,
            true,
            true,
            true,
        ));
        assert!(!should_open_bot_web_link_in_stage(
            BrowserLinkOpenMode::EmbeddedBrowser,
            false,
            true,
            true,
        ));
        assert!(!should_open_bot_web_link_in_stage(
            BrowserLinkOpenMode::EmbeddedBrowser,
            true,
            false,
            true,
        ));
        assert!(!should_open_bot_web_link_in_stage(
            BrowserLinkOpenMode::EmbeddedBrowser,
            true,
            true,
            false,
        ));
    }

    #[test]
    fn bot_space_web_link_handlers_route_through_browser_link_preference() {
        let host_src = include_str!("bot_nsh_host.rs");
        let open_ext_arm = host_src
            .split_once("BotSpaceCommand::OpenExternalUrl(url) => {")
            .and_then(|(_, tail)| tail.split_once("BotSpaceCommand::OpenPathExternal(path) => {"))
            .map(|(body, _)| body)
            .expect("BotSpaceCommand::OpenExternalUrl arm should remain inspectable");
        assert!(
            open_ext_arm.contains("self.open_bot_web_link(trimmed, cx);"),
            "Bot Space web links must route through open_bot_web_link"
        );

        let inline_web = host_src
            .split_once(
                "if target_trimmed.starts_with(\"http://\") || target_trimmed.starts_with(\"https://\") {",
            )
            .and_then(|(_, tail)| tail.split_once("if matches!(kind.as_str(), \"file\" | \"image\")"))
            .map(|(body, _)| body)
            .expect("inline web token branch should remain inspectable");
        assert!(
            inline_web.contains("self.open_bot_web_link(target_trimmed, cx);"),
            "Bot Space inline http(s) tokens must route through open_bot_web_link"
        );
        assert!(
            !inline_web.contains("cx.open_url("),
            "Bot Space inline http(s) tokens must not bypass open_bot_web_link"
        );
    }

    fn make_computer_session(
        session_id: ComputerSessionId,
        agent_session_id: VibexSessionId,
        state: ComputerSessionState,
    ) -> vibex_core::ComputerSession {
        vibex_core::ComputerSession {
            session_id,
            agent_session_id: Some(agent_session_id),
            workspace_id: None,
            state,
            target: None,
            delivery_mode: None,
            tier: vibex_core::ComputerToolTier::Visual,
            started_at_ms: 1_000,
            last_activity_at_ms: 1_000,
            paused_reason: None,
        }
    }

    #[test]
    fn unannounced_computer_session_handshake_does_not_activate_bot_control_bar() {
        let mut mgr = BotStageManager::default();
        let csid = ComputerSessionId::new();
        let agent_sid = VibexSessionId::parse("session_new_bot_home").unwrap();

        // MCP `tools/list` token resolution creates a dormant Running session
        // and emits `SessionChanged(Running)` without `AgentSessionStarted`.
        let session = make_computer_session(
            csid.clone(),
            agent_sid.clone(),
            ComputerSessionState::Running,
        );
        let outcome = mgr.apply_computer_service_event(
            &ComputerServiceEvent::SessionChanged(Box::new(session)),
            |sid| sid == &agent_sid,
        );
        assert!(matches!(outcome, BotComputerEventOutcome::Ignored));
        assert!(!mgr.computer_active_sessions.contains(&agent_sid));
        assert!(!mgr.computer_paused_sessions.contains(&agent_sid));

        // Disconnect/pause sweeps on an unannounced session must also stay hidden.
        let paused_session = make_computer_session(
            csid.clone(),
            agent_sid.clone(),
            ComputerSessionState::PausedOffline,
        );
        assert!(matches!(
            mgr.apply_computer_service_event(
                &ComputerServiceEvent::Paused {
                    session_id: csid.clone(),
                    reason: "offline".to_string(),
                },
                |sid| sid == &agent_sid,
            ),
            BotComputerEventOutcome::Ignored
        ));
        assert!(matches!(
            mgr.apply_computer_service_event(
                &ComputerServiceEvent::SessionChanged(Box::new(paused_session)),
                |sid| sid == &agent_sid,
            ),
            BotComputerEventOutcome::Ignored
        ));
        assert!(!mgr.computer_active_sessions.contains(&agent_sid));
        assert!(!mgr.computer_paused_sessions.contains(&agent_sid));
    }

    #[test]
    fn announced_computer_control_tracks_active_pause_resume_and_stop_lifecycle() {
        let mut mgr = BotStageManager::default();
        let csid = ComputerSessionId::new();
        let agent_sid = VibexSessionId::parse("session_active_bot").unwrap();

        // First real tool call announces the session and activates control.
        let started = mgr.apply_computer_service_event(
            &ComputerServiceEvent::AgentSessionStarted {
                session_id: csid.clone(),
                agent_session_id: agent_sid.clone(),
            },
            |sid| sid == &agent_sid,
        );
        assert!(matches!(
            started,
            BotComputerEventOutcome::AgentSessionStarted { .. }
        ));
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::AgentControlChanged {
                agent_session_id: agent_sid.clone(),
                active: true,
            },
            |sid| sid == &agent_sid,
        );
        assert!(mgr.computer_active_sessions.contains(&agent_sid));

        // Pausing emits Paused -> SessionChanged(PausedByUser) -> AgentControlChanged(false);
        // the session must stay in `computer_paused_sessions` so the Resume button remains visible.
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::Paused {
                session_id: csid.clone(),
                reason: "user paused".to_string(),
            },
            |sid| sid == &agent_sid,
        );
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::SessionChanged(Box::new(make_computer_session(
                csid.clone(),
                agent_sid.clone(),
                ComputerSessionState::PausedByUser,
            ))),
            |sid| sid == &agent_sid,
        );
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::AgentControlChanged {
                agent_session_id: agent_sid.clone(),
                active: false,
            },
            |sid| sid == &agent_sid,
        );
        assert!(!mgr.computer_active_sessions.contains(&agent_sid));
        assert!(mgr.computer_paused_sessions.contains(&agent_sid));

        // Resuming returns the session to active.
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::Resumed {
                session_id: csid.clone(),
            },
            |sid| sid == &agent_sid,
        );
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::AgentControlChanged {
                agent_session_id: agent_sid.clone(),
                active: true,
            },
            |sid| sid == &agent_sid,
        );
        assert!(mgr.computer_active_sessions.contains(&agent_sid));
        assert!(!mgr.computer_paused_sessions.contains(&agent_sid));

        // Emergency stop clears both active and paused state.
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::Stopped {
                session_id: csid,
                reason: "emergency stop".to_string(),
            },
            |sid| sid == &agent_sid,
        );
        mgr.apply_computer_service_event(
            &ComputerServiceEvent::AgentControlChanged {
                agent_session_id: agent_sid.clone(),
                active: false,
            },
            |sid| sid == &agent_sid,
        );
        assert!(!mgr.computer_active_sessions.contains(&agent_sid));
        assert!(!mgr.computer_paused_sessions.contains(&agent_sid));
    }
}
