//! Floating Bot Mascot Live Co-Pilot Companion for Vibex Bot.
//!
//! Designed strictly per `docs/specs/surfaces/bot-live-copilot.md` §3, the
//! floating Bot Chat header mascot silhouette, and the GPUI Kit Design Guides:
//! - Semantic `SpaceTheme` tokens + Bot `tile_color` identity (zero raw hex literals);
//! - Stage 1 (Compact Floating Mascot): frameless 68 px 3D volumetric Bot mascot
//!   tracking the user's pointer with a tucked dynamic nameplate pill beneath it
//!   showing live phase effects (animated soundwave while listening, speaking
//!   equalizer, acting scan wave, connecting shimmer, paused sleepy state);
//! - Stage 2 (Hover Quick-Action Bar): hovering the Bot mascot or nameplate
//!   drops a floating action capsule directly underneath with Recording/Mute,
//!   Pause/Resume, and More controls (also reachable by clicking the nameplate);
//! - Stage 3 (Expanded "More" Drawer): clicking More expands the full Live
//!   Co-Pilot control card underneath (3-mode segmented control, Confirm Gate,
//!   Demonstrate recorder, live transcript, hybrid text composer, capture scope,
//!   and End co-pilot);
//! - Zero trailing ellipses (`…` / `...`) on any command button or label.

use std::sync::{Arc, Mutex};

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use nsh_base::{button, input};
use nsh_core::{canvas::LineCap, prelude::*};
use vibex_core::{
    BotAvatar, BotExpressionState, BotId, BotLiveCaptureScope, BotLiveCoPilotMode,
    BotLiveCoPilotPhase, BotLiveCoPilotSnapshot, BotLiveTranscriptRole, VibexSessionId,
};
use vibex_ui::bot_avatar::{AvatarMood, AvatarMotionState, GazeTarget};

use crate::avatar::{AvatarLiveClock, bot_avatar_live_passive_motion, use_avatar_clock};
use crate::bridge::{BotSpaceAppearance, BotSpaceLocale, BotSpaceThemePalette};
use crate::icons;
use crate::theme::{SpaceTheme, bot_palette, contrast_fg, mix_hsla, with_alpha};

/// Stage 1 (idle floating Bot mascot + dynamic status nameplate) geometry.
/// Includes shadow headroom on Windows where `SetWindowRgn` clips painting as
/// well as pointer hit-testing.
pub const PILL_COLLAPSED_WIDTH_PX: f32 = 260.0;
pub const PILL_COLLAPSED_HEIGHT_PX: f32 = 122.0;
/// Stage 2 (mascot + nameplate + 4-action hover quick bar) geometry (logical px).
/// Sized generously for localized / Downloading labels plus `shadow_lg()` so
/// Windows `SetWindowRgn` never clips the right side of the action capsule.
pub const PILL_HOVER_WIDTH_PX: f32 = 352.0;
pub const PILL_HOVER_HEIGHT_PX: f32 = 178.0;
/// Side-docked Stage 2 hover column inset & inner width (logical px).
pub const PILL_SIDE_HOVER_INSET_PX: f32 = 10.0;
pub const PILL_SIDE_HOVER_INNER_WIDTH_PX: f32 = 324.0;
/// Stage 1 + floating real-time subtitles (up to 3 translucent lines) height (logical px).
pub const PILL_SUBTITLE_COLLAPSED_HEIGHT_PX: f32 = 312.0;
/// Stage 2 + floating real-time subtitles height (logical px).
pub const PILL_SUBTITLE_HOVER_HEIGHT_PX: f32 = 368.0;
/// Stage 3 (expanded "More" drawer) geometry (logical px).
pub const PILL_EXPANDED_WIDTH_PX: f32 = 368.0;
pub const PILL_EXPANDED_HEIGHT_PX: f32 = 486.0;
/// Top transparent breathing room & drag hitbox aligned to the 68 px 3D Bot mascot.
pub const PILL_MASCOT_TOP_PAD_PX: f32 = 8.0;
pub const PILL_MASCOT_DRAG_WIDTH_PX: f32 = 72.0;
pub const PILL_MASCOT_DRAG_HEIGHT_PX: f32 = 68.0;
/// Docked side-edge peeking tab footprint (logical px, including shadow margin).
pub const PILL_DOCK_SIDE_WIDTH_PX: f32 = 68.0;
pub const PILL_DOCK_SIDE_HEIGHT_PX: f32 = 68.0;
/// Docked top-edge peeking pill footprint (logical px, including shadow margin).
pub const PILL_DOCK_TOP_WIDTH_PX: f32 = 188.0;
pub const PILL_DOCK_TOP_HEIGHT_PX: f32 = 48.0;
/// Pointer movement threshold (logical px) distinguishing a click from a drag.
pub const PILL_DRAG_THRESHOLD_PX: f32 = 5.0;
/// Screen-edge proximity threshold (logical px) triggering automatic edge snap & collapse.
pub const PILL_EDGE_SNAP_THRESHOLD_PX: f32 = 28.0;
/// Maximum transcript entries kept in the companion drawer buffer.
pub const PILL_MAX_TRANSCRIPT_LINES: usize = 24;
/// Maximum conversational messages (User + Bot combined) shown as floating
/// subtitles beneath the collapsed Bot companion.
pub const PILL_MAX_FLOATING_SUBTITLES: usize = 3;

const SUBTITLE_ENTER_SECS: f32 = 0.36;
const SUBTITLE_GLOW_SECS: f32 = 0.78;
const SUBTITLE_SHIFT_SECS: f32 = 0.28;
const SUBTITLE_EXIT_SECS: f32 = 0.30;
const SUBTITLE_MAX_CHARS: usize = 68;

/// Screen edge the floating Bot companion is currently snapped & collapsed against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotLiveDockEdge {
    #[default]
    None,
    Left,
    Right,
    Top,
}

/// Computes the active interactive/hit-test rectangle `(x, y, width, height)` in
/// local companion-box coordinates (`0..PILL_EXPANDED_WIDTH_PX × 0..PILL_EXPANDED_HEIGHT_PX`),
/// or `None` when the full expanded surface should receive input.
pub fn compute_pill_active_region(
    docked_edge: BotLiveDockEdge,
    hovered: bool,
    expanded: bool,
    dragging: bool,
) -> Option<(f32, f32, f32, f32)> {
    compute_pill_active_region_in(
        PILL_EXPANDED_WIDTH_PX,
        docked_edge,
        hovered,
        expanded,
        dragging,
    )
}

/// Computes the active interactive/hit-test rectangle `(x, y, width, height)` in
/// local companion-box coordinates for a container of width `container_w` (NSH
/// points), or `None` when the full expanded surface should receive input.
pub fn compute_pill_active_region_in(
    container_w: f32,
    docked_edge: BotLiveDockEdge,
    hovered: bool,
    expanded: bool,
    dragging: bool,
) -> Option<(f32, f32, f32, f32)> {
    if expanded {
        return None;
    }
    let box_w = container_w.max(1.0);
    if dragging {
        let w = PILL_COLLAPSED_WIDTH_PX.min(box_w);
        let left = ((box_w - w) * 0.5).max(0.0);
        return Some((left, 0.0, w, PILL_COLLAPSED_HEIGHT_PX));
    }
    match (docked_edge, hovered) {
        (BotLiveDockEdge::Left, false) => Some((
            0.0,
            0.0,
            PILL_DOCK_SIDE_WIDTH_PX.min(box_w),
            PILL_DOCK_SIDE_HEIGHT_PX,
        )),
        (BotLiveDockEdge::Right, false) => {
            let w = PILL_DOCK_SIDE_WIDTH_PX.min(box_w);
            Some(((box_w - w).max(0.0), 0.0, w, PILL_DOCK_SIDE_HEIGHT_PX))
        }
        (BotLiveDockEdge::Top, false) => {
            let w = PILL_DOCK_TOP_WIDTH_PX.min(box_w);
            let left = ((box_w - w) * 0.5).max(0.0);
            Some((left, 0.0, w, PILL_DOCK_TOP_HEIGHT_PX))
        }
        (BotLiveDockEdge::Left, true) => Some((
            0.0,
            0.0,
            PILL_HOVER_WIDTH_PX.min(box_w),
            PILL_HOVER_HEIGHT_PX,
        )),
        (BotLiveDockEdge::Right, true) => {
            let w = PILL_HOVER_WIDTH_PX.min(box_w);
            Some(((box_w - w).max(0.0), 0.0, w, PILL_HOVER_HEIGHT_PX))
        }
        (BotLiveDockEdge::None | BotLiveDockEdge::Top, true) => {
            let w = PILL_HOVER_WIDTH_PX.min(box_w);
            let left = ((box_w - w) * 0.5).max(0.0);
            Some((left, 0.0, w, PILL_HOVER_HEIGHT_PX))
        }
        (BotLiveDockEdge::None, false) => {
            let w = PILL_COLLAPSED_WIDTH_PX.min(box_w);
            let left = ((box_w - w) * 0.5).max(0.0);
            Some((left, 0.0, w, PILL_COLLAPSED_HEIGHT_PX))
        }
    }
}

/// Computes the mascot / docked-handle drag hitbox `(x, y, width, height)` inside
/// a container of width `container_w` so dragging and hover align pixel-perfectly
/// with the rendered Bot mascot or edge peeking tab.
pub fn compute_mascot_drag_rect(
    container_w: f32,
    docked_edge: BotLiveDockEdge,
    hovered: bool,
    expanded: bool,
    dragging: bool,
) -> (f32, f32, f32, f32) {
    if !hovered && !expanded && !dragging {
        match docked_edge {
            BotLiveDockEdge::Left => return (0.0, PILL_MASCOT_TOP_PAD_PX, 58.0, 48.0),
            BotLiveDockEdge::Right => {
                return (
                    (container_w - 58.0).max(0.0),
                    PILL_MASCOT_TOP_PAD_PX,
                    58.0,
                    48.0,
                );
            }
            BotLiveDockEdge::Top => {
                let w = 168.0;
                return (((container_w - w) * 0.5).max(0.0), 0.0, w, 36.0);
            }
            BotLiveDockEdge::None => {}
        }
    }

    // Side-docked hover unfolds into a `PILL_SIDE_HOVER_INNER_WIDTH_PX` column
    // inset `PILL_SIDE_HOVER_INSET_PX` from the docked edge.
    if hovered && !expanded && !dragging {
        match docked_edge {
            BotLiveDockEdge::Left => {
                let center_x = PILL_SIDE_HOVER_INSET_PX + PILL_SIDE_HOVER_INNER_WIDTH_PX * 0.5;
                return (
                    center_x - PILL_MASCOT_DRAG_WIDTH_PX * 0.5,
                    PILL_MASCOT_TOP_PAD_PX,
                    PILL_MASCOT_DRAG_WIDTH_PX,
                    PILL_MASCOT_DRAG_HEIGHT_PX,
                );
            }
            BotLiveDockEdge::Right => {
                let center_x =
                    container_w - PILL_SIDE_HOVER_INSET_PX - PILL_SIDE_HOVER_INNER_WIDTH_PX * 0.5;
                return (
                    (center_x - PILL_MASCOT_DRAG_WIDTH_PX * 0.5).max(0.0),
                    PILL_MASCOT_TOP_PAD_PX,
                    PILL_MASCOT_DRAG_WIDTH_PX,
                    PILL_MASCOT_DRAG_HEIGHT_PX,
                );
            }
            BotLiveDockEdge::None | BotLiveDockEdge::Top => {}
        }
    }

    let left = ((container_w - PILL_MASCOT_DRAG_WIDTH_PX) * 0.5).max(0.0);
    (
        left,
        PILL_MASCOT_TOP_PAD_PX,
        PILL_MASCOT_DRAG_WIDTH_PX,
        PILL_MASCOT_DRAG_HEIGHT_PX,
    )
}

/// Returns `true` when `(x, y)` inside a companion container of width
/// `container_w` lies on a draggable area (either the 68 px 3D Bot mascot, the
/// tucked Bot nameplate pill directly underneath it, or the edge-docked peeking
/// tab), while leaving the Stage 2 quick-action bar (`y >= 105`) and Stage 3
/// drawer (`y >= 151`) completely unobstructed.
pub fn is_in_pill_drag_zone(
    x: f32,
    y: f32,
    container_w: f32,
    docked_edge: BotLiveDockEdge,
    hovered: bool,
    expanded: bool,
    dragging: bool,
) -> bool {
    let (hx, hy, hw, hh) =
        compute_mascot_drag_rect(container_w, docked_edge, hovered, expanded, dragging);
    if x >= hx && x <= hx + hw && y >= hy && y <= hy + hh {
        return true;
    }

    // When not tucked into a side/top peeking tab, also let the owner grab the
    // tucked nameplate pill directly below the mascot (`y = 68..100`) to drag.
    let is_tucked = docked_edge != BotLiveDockEdge::None && !hovered && !expanded && !dragging;
    if is_tucked {
        return false;
    }
    let center_x = hx + hw * 0.5;
    let nameplate_half_w = 108.0_f32;
    let np_left = (center_x - nameplate_half_w).max(0.0);
    let np_right = (center_x + nameplate_half_w).min(container_w);
    x >= np_left && x <= np_right && (68.0..=100.0).contains(&y)
}

/// Evaluates whether the released mascot rectangle `(left, top, width, height)` is
/// within [`PILL_EDGE_SNAP_THRESHOLD_PX`] of the monitor work area's Left, Right,
/// or Top edges.
pub fn resolve_dock_edge_snap(
    mascot_left: f32,
    mascot_top: f32,
    mascot_w: f32,
    work_left: f32,
    work_top: f32,
    work_right: f32,
    threshold: f32,
) -> BotLiveDockEdge {
    let dist_left = mascot_left - work_left;
    let dist_right = work_right - (mascot_left + mascot_w);
    let dist_top = mascot_top - work_top;

    if dist_left <= threshold && dist_left <= dist_right {
        BotLiveDockEdge::Left
    } else if dist_right <= threshold {
        BotLiveDockEdge::Right
    } else if dist_top <= threshold {
        BotLiveDockEdge::Top
    } else {
        BotLiveDockEdge::None
    }
}

/// One bounded live transcript line rendered inside the companion drawer and
/// floating subtitles beneath the collapsed Bot mascot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLivePillTranscriptLine {
    /// Monotonic per-session identifier used to drive subtitle entrance and
    /// eviction animations smoothly across streaming delta updates.
    pub id: u64,
    pub role: BotLiveTranscriptRole,
    pub text: String,
    pub is_final: bool,
}

/// Returns up to the latest [`PILL_MAX_FLOATING_SUBTITLES`] (3) non-empty
/// conversational messages (`User` + `Bot` combined, oldest to newest) to render
/// as translucent floating subtitles beneath the collapsed Bot companion.
pub fn recent_floating_subtitles(
    transcript: &[BotLivePillTranscriptLine],
) -> Vec<&BotLivePillTranscriptLine> {
    let mut recent: Vec<&BotLivePillTranscriptLine> = transcript
        .iter()
        .rev()
        .filter(|line| {
            matches!(
                line.role,
                BotLiveTranscriptRole::User | BotLiveTranscriptRole::Bot
            ) && !line.text.trim().is_empty()
        })
        .take(PILL_MAX_FLOATING_SUBTITLES)
        .collect();
    recent.reverse();
    recent
}

/// Normalizes whitespace and bounds a floating subtitle excerpt to a concise
/// multi-line display length without splitting multi-byte Unicode characters.
/// For streaming (`keep_tail = true`) lines growing past `max_chars`, preserves
/// the latest trailing speech so live captions stay readable.
pub fn format_subtitle_excerpt(raw: &str, max_chars: usize, keep_tail: bool) -> String {
    let normalized: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_chars == 0 || normalized.is_empty() {
        return String::new();
    }
    let char_count = normalized.chars().count();
    if char_count <= max_chars {
        return normalized;
    }
    if keep_tail {
        let skip = char_count.saturating_sub(max_chars.saturating_sub(1));
        let tail: String = normalized.chars().skip(skip).collect();
        format!("…{}", tail.trim_start())
    } else {
        let head: String = normalized
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        format!("{}…", head.trim_end())
    }
}

/// Authoritative presentation snapshot pushed from `apps/desktop` to the
/// Floating Bot Companion Pill.
#[derive(Clone, PartialEq)]
pub struct BotLivePillSnapshot {
    pub locale: BotSpaceLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<BotSpaceThemePalette>,
    pub appearance: BotSpaceAppearance,
    pub bot_id: BotId,
    pub bot_name: String,
    pub avatar: BotAvatar,
    pub live: Option<BotLiveCoPilotSnapshot>,
    pub transcript: Vec<BotLivePillTranscriptLine>,
    /// True while the Stage 2 quick-action bar is revealed beneath the nameplate.
    pub hovered: bool,
    /// True while the Stage 3 full "More" control drawer is expanded.
    pub expanded: bool,
    /// Whether floating real-time subtitles beneath the collapsed Bot mascot are
    /// enabled (initialized from persistent Bot SayGo settings, toggleable
    /// temporarily per session without mutating saved preferences).
    pub show_subtitles: bool,
    /// Screen edge the companion is snapped & collapsed against, if any.
    pub docked_edge: BotLiveDockEdge,
    /// True while the owner is actively dragging the floating Bot mascot.
    pub dragging: bool,
    pub status_error: Option<String>,
    /// Normalized pointer gaze vector (`-1.0..=1.0`, `-1.0..=1.0`) derived from
    /// `DeicticPointerContext` so the 3D Bot avatar tracks where the owner points.
    pub pointer_gaze: Option<(f32, f32)>,
    /// True while the Companion Pill is animating a takeoff or return flight
    /// between the Bot chat header and its floating screen position.
    pub in_flight: bool,
    /// Visual scale multiplier applied during takeoff/return flight (`1.0` at rest).
    pub flight_scale: f32,
    /// Visual opacity applied during takeoff fade-in and return touchdown (`1.0` at rest).
    pub flight_opacity: f32,
    /// Local vertical offset (logical px) applied during flight on platforms
    /// whose floating window does not translate globally (`0.0` at rest).
    pub flight_offset_y: f32,
}

impl Default for BotLivePillSnapshot {
    fn default() -> Self {
        Self {
            locale: BotSpaceLocale::En,
            dark_mode: false,
            theme_palette: None,
            appearance: BotSpaceAppearance::default(),
            bot_id: BotId::new(),
            bot_name: "Bot".to_string(),
            avatar: BotAvatar::default(),
            live: None,
            transcript: Vec::new(),
            hovered: false,
            expanded: false,
            show_subtitles: true,
            docked_edge: BotLiveDockEdge::None,
            dragging: false,
            status_error: None,
            pointer_gaze: None,
            in_flight: false,
            flight_scale: 1.0,
            flight_opacity: 1.0,
            flight_offset_y: 0.0,
        }
    }
}

impl BotLivePillSnapshot {
    pub fn theme(&self) -> SpaceTheme {
        self.theme_palette
            .map(SpaceTheme::from_palette)
            .unwrap_or_else(|| SpaceTheme::for_mode(self.dark_mode))
    }

    pub fn push_transcript(&mut self, role: BotLiveTranscriptRole, text: String, is_final: bool) {
        if text.is_empty() || (is_final && text.trim().is_empty()) {
            return;
        }
        if let Some(last) = self.transcript.last_mut()
            && last.role == role
            && !last.is_final
        {
            if is_final {
                last.text = text.trim().to_string();
                last.is_final = true;
            } else {
                last.text.push_str(&text);
            }
            return;
        }
        let stored_text = if is_final {
            text.trim().to_string()
        } else {
            text
        };
        let next_id = self.transcript.last().map(|l| l.id).unwrap_or(0) + 1;
        self.transcript.push(BotLivePillTranscriptLine {
            id: next_id,
            role,
            text: stored_text,
            is_final,
        });
        if self.transcript.len() > PILL_MAX_TRANSCRIPT_LINES {
            let excess = self.transcript.len() - PILL_MAX_TRANSCRIPT_LINES;
            self.transcript.drain(0..excess);
        }
    }
}

/// Typed commands emitted from [`BotLivePillRoot`] to the GPUI host (`apps/desktop`),
/// which forwards every mutation strictly through `BackendFacade::bot()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotLivePillCommand {
    SetHovered(bool),
    ToggleHoverBar,
    SetExpanded(bool),
    ToggleSubtitles(bool),
    ToggleMute(bool),
    SetMode(BotLiveCoPilotMode),
    SetCaptureScope(BotLiveCaptureScope),
    Pause,
    Resume,
    HardStop,
    EndCoPilot,
    SendText(String),
    ResolveConfirm { request_id: String, approved: bool },
    ReplayDemo,
    SaveDemoToMemory,
    ClearDemo,
    OpenWorkerSession(VibexSessionId),
    CloseWindow,
}

/// Bidirectional bridge between `apps/desktop`'s floating GPUI window and
/// [`BotLivePillRoot`].
pub struct BotLivePillBridge {
    latest: Mutex<BotLivePillSnapshot>,
    snapshot_tx: Mutex<Option<mpsc::UnboundedSender<BotLivePillSnapshot>>>,
    command_tx: mpsc::UnboundedSender<BotLivePillCommand>,
}

impl BotLivePillBridge {
    pub fn new(
        initial: BotLivePillSnapshot,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<BotLivePillCommand>) {
        let (command_tx, command_rx) = mpsc::unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            snapshot_tx: Mutex::new(None),
            command_tx,
        });
        (bridge, command_rx)
    }

    pub fn latest_snapshot(&self) -> BotLivePillSnapshot {
        self.latest
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: BotLivePillSnapshot) {
        *self.latest.lock().unwrap_or_else(|p| p.into_inner()) = snapshot.clone();
        if let Some(tx) = self
            .snapshot_tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            let _ = tx.unbounded_send(snapshot);
        }
    }

    pub fn subscribe_snapshots(&self) -> mpsc::UnboundedReceiver<BotLivePillSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        *self.snapshot_tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        rx
    }

    pub fn send(&self, cmd: BotLivePillCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }
}

/// Maps runtime [`BotLiveCoPilotPhase`] to the three-cue presentation tuple:
/// `(expression, motion_state, mood, status_label)`.
pub fn live_phase_presentation(
    phase: BotLiveCoPilotPhase,
    speaking: bool,
    locale: BotSpaceLocale,
) -> (
    BotExpressionState,
    AvatarMotionState,
    AvatarMood,
    &'static str,
) {
    match phase {
        BotLiveCoPilotPhase::Connecting => (
            BotExpressionState::Waiting,
            AvatarMotionState::Thinking,
            AvatarMood::Neutral,
            locale.tr("Connecting", "连接中", "連線中"),
        ),
        BotLiveCoPilotPhase::Listening => (
            BotExpressionState::Idle,
            if speaking {
                AvatarMotionState::Working
            } else {
                AvatarMotionState::Idle
            },
            if speaking {
                AvatarMood::Eager
            } else {
                AvatarMood::Neutral
            },
            if speaking {
                locale.tr("Speaking", "回应中", "回應中")
            } else {
                locale.tr("Listening", "倾听中", "傾聽中")
            },
        ),
        BotLiveCoPilotPhase::Watching => (
            BotExpressionState::Waiting,
            AvatarMotionState::Waiting,
            AvatarMood::Eager,
            locale.tr(
                "Yielded · watching",
                "已礼让 · 看你操作",
                "已禮讓 · 看你操作",
            ),
        ),
        BotLiveCoPilotPhase::Acting => (
            BotExpressionState::Working,
            AvatarMotionState::Working,
            AvatarMood::Neutral,
            locale.tr("Acting on desktop", "协同操作中", "協同操作中"),
        ),
        BotLiveCoPilotPhase::Guide => (
            BotExpressionState::Idle,
            AvatarMotionState::Idle,
            AvatarMood::Neutral,
            locale.tr("Guide only", "只指不点", "只指不點"),
        ),
        BotLiveCoPilotPhase::AwaitingConfirm => (
            BotExpressionState::NeedsYou,
            AvatarMotionState::Blocked,
            AvatarMood::Neutral,
            locale.tr("Waiting for confirmation", "等待确认", "等待確認"),
        ),
        BotLiveCoPilotPhase::Paused => (
            BotExpressionState::Paused,
            AvatarMotionState::Paused,
            AvatarMood::Neutral,
            locale.tr("Paused", "已暂停", "已暫停"),
        ),
        BotLiveCoPilotPhase::Stopped => (
            BotExpressionState::Paused,
            AvatarMotionState::Paused,
            AvatarMood::Neutral,
            locale.tr("Stopped", "已急停", "已急停"),
        ),
    }
}

/// Computes normalized eye gaze (`-1.0..=1.0`) from logical desktop pointer coordinates.
pub fn pointer_to_gaze(point: (f64, f64), viewport: (f64, f64)) -> GazeTarget {
    let vw = viewport.0.max(1.0);
    let vh = viewport.1.max(1.0);
    let nx = ((point.0 / vw) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
    let ny = ((point.1 / vh) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
    GazeTarget { x: nx, y: ny }
}

fn mode_label(mode: BotLiveCoPilotMode, locale: BotSpaceLocale) -> &'static str {
    match mode {
        BotLiveCoPilotMode::Guide => locale.tr("Guide", "只指不点", "只指不點"),
        BotLiveCoPilotMode::CoOp => locale.tr("Co-op", "协同操作", "協同操作"),
        BotLiveCoPilotMode::Demonstrate => locale.tr("Show me", "看我示范", "看我示範"),
    }
}

fn capture_scope_label(scope: BotLiveCaptureScope, locale: BotSpaceLocale) -> &'static str {
    match scope {
        BotLiveCaptureScope::ActiveWindow => locale.tr("Active window", "当前窗口", "目前視窗"),
        BotLiveCaptureScope::Display => locale.tr("Full display", "整个屏幕", "整個螢幕"),
        BotLiveCaptureScope::VirtualDesktop => {
            locale.tr("Virtual desktop", "隔离虚拟桌面", "隔離虛擬桌面")
        }
    }
}

/// Concise localized status label shown inside the floating Bot nameplate while
/// the built-in offline speech recognition model is downloading before recording.
pub fn stt_downloading_label(percent: Option<u8>, locale: BotSpaceLocale) -> String {
    match percent.filter(|&pct| pct > 0) {
        Some(pct) => locale.tr_fmt(
            "Downloading speech {pct}%",
            "语音模型下载中 {pct}%",
            "語音模型下載中 {pct}%",
            &[("pct", pct.to_string())],
        ),
        None => locale
            .tr(
                "Downloading speech model",
                "语音模型下载中",
                "語音模型下載中",
            )
            .to_string(),
    }
}

/// Compact localized downloading copy for ultra-narrow surfaces (e.g. top-docked pill).
pub fn stt_downloading_compact_label(locale: BotSpaceLocale) -> &'static str {
    locale.tr("Downloading speech", "语音模型下载中", "語音模型下載中")
}

/// Renders a crisp circular loading spinner driven by `AvatarLiveClock`
/// (falling back to a static progress arc when reduced motion is enabled).
fn render_stt_loading_spinner(
    size_px: f32,
    percent: Option<u8>,
    color: Hsla,
    dark: bool,
    clock: AvatarLiveClock,
) -> AnyElement {
    canvas(move || {
        let reduced = crate::effective_reduce_motion();
        let t = if reduced { 0.0 } else { clock.time_secs() };
        let center = size_px * 0.5;
        let radius = (size_px * 0.5 - 2.0).max(2.0);
        let stroke_w = if size_px >= 13.5 { 1.8 } else { 1.6 };
        let mut p = Painter::new()
            .begin_path()
            .arc(center, center, radius, 0.0, std::f32::consts::TAU)
            .close_path()
            .stroke_color(with_alpha(color, if dark { 0.22 } else { 0.16 }))
            .line_width(stroke_w)
            .stroke();

        let (arc_start, arc_sweep) = if reduced {
            let sweep = percent
                .filter(|&pct| pct > 0)
                .map(|pct| (f32::from(pct) / 100.0).clamp(0.15, 1.0) * std::f32::consts::TAU)
                .unwrap_or(std::f32::consts::PI * 1.35);
            (-std::f32::consts::FRAC_PI_2, sweep)
        } else {
            (t * 5.2, 2.55_f32)
        };
        p = p
            .begin_path()
            .arc(center, center, radius, arc_start, arc_start + arc_sweep)
            .stroke_color(color)
            .line_width(stroke_w)
            .line_cap(LineCap::Round)
            .stroke();
        p
    })
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
    .into_element()
}

/// Renders an isolated 30 fps live phase effect (soundwave equalizer, speaking
/// cadence bars, acting scan wave, connecting shimmer, STT model download
/// loading spinner, or calm paused dot) inside the Bot nameplate pill without
/// re-rendering the outer control tree.
#[allow(clippy::too_many_arguments)]
fn render_live_status_effect(
    phase: BotLiveCoPilotPhase,
    speaking: bool,
    muted: bool,
    stt_downloading: bool,
    stt_download_percent: Option<u8>,
    has_error: bool,
    accent: Hsla,
    theme: SpaceTheme,
    clock: AvatarLiveClock,
) -> AnyElement {
    if has_error {
        return view()
            .size(px(7.0))
            .rounded_full()
            .bg(theme.danger)
            .flex_shrink_0()
            .into_element();
    }

    if matches!(
        phase,
        BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
    ) {
        return view()
            .size(px(6.5))
            .rounded_full()
            .bg(theme.fg_muted)
            .flex_shrink_0()
            .into_element();
    }

    if stt_downloading {
        return render_stt_loading_spinner(
            14.0,
            stt_download_percent,
            theme.primary,
            theme.dark,
            clock,
        );
    }

    if matches!(phase, BotLiveCoPilotPhase::Listening) && !speaking && muted {
        return svg(icons::mic_off())
            .size(px(12.0))
            .text_color(theme.danger)
            .flex_shrink_0()
            .into_element();
    }

    dynamic(move || {
        let reduced = crate::effective_reduce_motion();
        let t = if reduced { 0.0 } else { clock.time_secs() };

        match phase {
            BotLiveCoPilotPhase::Listening if speaking => {
                // 5-bar symmetric speaking equalizer in Bot accent color.
                let base_profile = [0.45_f32, 0.80, 1.0, 0.80, 0.45];
                let freqs = [8.2_f32, 9.6, 7.4, 10.1, 8.7];
                let phases = [0.0_f32, 1.1, 2.3, 3.4, 4.5];
                let mut row = view()
                    .h(px(14.0))
                    .flex_row()
                    .items_center()
                    .gap(px(1.8))
                    .flex_shrink_0();
                for i in 0..5 {
                    let wave = if reduced {
                        base_profile[i]
                    } else {
                        let osc = 0.5 + 0.5 * (t * freqs[i] + phases[i]).sin();
                        (0.28 + 0.72 * osc) * base_profile[i]
                    };
                    let bar_h = 3.5 + 10.0 * wave;
                    row = row.child(view().w(px(2.2)).h(px(bar_h)).rounded_full().bg(accent));
                }
                row.into_element()
            }
            BotLiveCoPilotPhase::Listening => {
                // 4-bar organic listening soundwave in semantic success green.
                let static_h = [5.5_f32, 11.0, 8.0, 4.5];
                let freqs = [5.4_f32, 6.9, 6.0, 4.8];
                let phases = [0.2_f32, 1.7, 3.1, 4.4];
                let mut row = view()
                    .h(px(14.0))
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0();
                for i in 0..4 {
                    let bar_h = if reduced {
                        static_h[i]
                    } else {
                        let osc = 0.5 + 0.5 * (t * freqs[i] + phases[i]).sin();
                        4.0 + 8.5 * osc
                    };
                    row = row.child(
                        view()
                            .w(px(2.4))
                            .h(px(bar_h))
                            .rounded_full()
                            .bg(theme.success),
                    );
                }
                row.into_element()
            }
            BotLiveCoPilotPhase::Acting => {
                // 4-bar directional scan wave indicating active desktop execution.
                let mut row = view()
                    .h(px(14.0))
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0();
                for i in 0..4 {
                    let osc = if reduced {
                        0.55
                    } else {
                        0.5 + 0.5 * (t * 7.2 - (i as f32) * 0.95).sin()
                    };
                    let bar_h = 4.0 + 8.0 * osc;
                    row = row.child(
                        view()
                            .w(px(2.4))
                            .h(px(bar_h))
                            .rounded_full()
                            .bg(with_alpha(accent, 0.55 + 0.45 * osc)),
                    );
                }
                row.into_element()
            }
            BotLiveCoPilotPhase::Connecting => {
                // 3-dot traveling pulse wave while handshaking with live cortex.
                let mut row = view()
                    .h(px(14.0))
                    .flex_row()
                    .items_center()
                    .gap(px(2.5))
                    .flex_shrink_0();
                for i in 0..3 {
                    let osc = if reduced {
                        0.7
                    } else {
                        0.5 + 0.5 * (t * 5.2 - (i as f32) * 1.1).sin()
                    };
                    row = row.child(
                        view()
                            .size(px(3.8 + 1.4 * osc))
                            .rounded_full()
                            .bg(with_alpha(theme.warning, 0.40 + 0.60 * osc)),
                    );
                }
                row.into_element()
            }
            BotLiveCoPilotPhase::Watching
            | BotLiveCoPilotPhase::Guide
            | BotLiveCoPilotPhase::AwaitingConfirm => {
                let color = match phase {
                    BotLiveCoPilotPhase::Watching => theme.warning,
                    BotLiveCoPilotPhase::Guide => accent,
                    _ => theme.danger,
                };
                let osc = if reduced {
                    0.65
                } else {
                    0.5 + 0.5 * (t * 4.4).sin()
                };
                view()
                    .size(px(12.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(with_alpha(color, 0.14 + 0.18 * osc))
                    .child(view().size(px(6.0)).rounded_full().bg(color))
                    .into_element()
            }
            BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped => view()
                .size(px(6.5))
                .rounded_full()
                .bg(theme.fg_muted)
                .flex_shrink_0()
                .into_element(),
        }
    })
    .into_element()
}

#[derive(Clone, PartialEq)]
struct ExitingSubtitle {
    line: BotLivePillTranscriptLine,
    exited_at: f32,
}

#[derive(Clone, Default, PartialEq)]
struct SubtitleAnimTracker {
    was_visible: bool,
    visible_lines: Vec<BotLivePillTranscriptLine>,
    entered_at: Vec<(u64, f32)>,
    exiting: Vec<ExitingSubtitle>,
    last_shift_at: Option<f32>,
}

impl SubtitleAnimTracker {
    fn sync_from_snapshot(&mut self, snap: &BotLivePillSnapshot, now: f32) {
        let show_quick_bar = (snap.hovered || snap.expanded) && !snap.dragging && !snap.in_flight;
        let show_more_drawer = snap.expanded && !snap.dragging && !snap.in_flight;
        let is_tucked = snap.docked_edge != BotLiveDockEdge::None
            && !show_quick_bar
            && !snap.dragging
            && !snap.in_flight;
        let now_visible = snap.show_subtitles && !show_more_drawer && !is_tucked && !snap.in_flight;

        let next_lines: Vec<BotLivePillTranscriptLine> =
            recent_floating_subtitles(&snap.transcript)
                .into_iter()
                .cloned()
                .collect();

        if !now_visible {
            self.was_visible = false;
            self.visible_lines = next_lines;
            self.exiting.clear();
            self.last_shift_at = None;
            return;
        }

        self.exiting
            .retain(|item| (now - item.exited_at) < SUBTITLE_EXIT_SECS + 0.08);

        if !self.was_visible {
            self.entered_at = next_lines
                .iter()
                .enumerate()
                .map(|(idx, line)| (line.id, now + (idx as f32) * 0.045))
                .collect();
            self.exiting.clear();
            self.last_shift_at = None;
            self.visible_lines = next_lines;
            self.was_visible = true;
            return;
        }

        let mut evicted_any = false;
        for prev in &self.visible_lines {
            if !next_lines.iter().any(|n| n.id == prev.id) {
                evicted_any = true;
                if !self.exiting.iter().any(|e| e.line.id == prev.id) {
                    self.exiting.push(ExitingSubtitle {
                        line: prev.clone(),
                        exited_at: now,
                    });
                }
            }
        }
        if self.exiting.len() > 2 {
            let excess = self.exiting.len() - 2;
            self.exiting.drain(0..excess);
        }

        let mut added_any = false;
        for line in &next_lines {
            if !self.entered_at.iter().any(|(id, _)| *id == line.id) {
                self.entered_at.push((line.id, now));
                added_any = true;
            }
        }
        self.entered_at
            .retain(|(id, _)| next_lines.iter().any(|n| n.id == *id));

        if evicted_any || (added_any && !self.visible_lines.is_empty()) {
            self.last_shift_at = Some(now);
        }

        self.visible_lines = next_lines;
        self.was_visible = true;
    }

    fn entered_at_for(&self, id: u64, fallback_now: f32) -> f32 {
        self.entered_at
            .iter()
            .find_map(|(line_id, ts)| (*line_id == id).then_some(*ts))
            .unwrap_or(fallback_now)
    }

    fn has_active_animation(&self, now: f32) -> bool {
        if self.visible_lines.iter().any(|line| !line.is_final) {
            return true;
        }
        if self
            .entered_at
            .iter()
            .any(|(_, ts)| (now - *ts) < SUBTITLE_GLOW_SECS)
        {
            return true;
        }
        if self
            .exiting
            .iter()
            .any(|item| (now - item.exited_at) < SUBTITLE_EXIT_SECS)
        {
            return true;
        }
        if let Some(shift_at) = self.last_shift_at
            && (now - shift_at) < SUBTITLE_SHIFT_SECS
        {
            return true;
        }
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn render_subtitle_card(
    line: &BotLivePillTranscriptLine,
    age: usize,
    bot_name: &str,
    locale: BotSpaceLocale,
    bot_accent: Hsla,
    theme: SpaceTheme,
    opacity: f32,
    slide_y: f32,
    scale: f32,
    glow: f32,
    pulse: f32,
) -> AnyElement {
    let is_bot = matches!(line.role, BotLiveTranscriptRole::Bot);
    let speaker_accent = if is_bot { bot_accent } else { theme.primary };
    let speaker_name = if is_bot {
        bot_name
    } else {
        locale.tr("You", "你", "你")
    };
    let excerpt = format_subtitle_excerpt(&line.text, SUBTITLE_MAX_CHARS, !line.is_final);

    let base_bg_alpha = if theme.dark {
        match age {
            0 => 0.78,
            1 => 0.70,
            _ => 0.62,
        }
    } else {
        match age {
            0 => 0.88,
            1 => 0.80,
            _ => 0.72,
        }
    };
    let tint_mix = (if is_bot { 0.08 } else { 0.03 }) + 0.14 * glow;
    let card_bg = mix_hsla(
        with_alpha(theme.surface_elevated, base_bg_alpha),
        with_alpha(speaker_accent, base_bg_alpha),
        tint_mix,
    );
    let base_border = if is_bot {
        with_alpha(bot_accent, if age == 0 { 0.30 } else { 0.16 })
    } else {
        with_alpha(theme.border_strong, if age == 0 { 0.86 } else { 0.52 })
    };
    let card_border = mix_hsla(base_border, with_alpha(speaker_accent, 0.80), 0.65 * glow);
    let bar_color = with_alpha(speaker_accent, if age == 0 { 0.92 } else { 0.54 });

    let mut header = view().flex_row().items_center().gap(px(5.0)).child(
        text(speaker_name.to_string())
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if is_bot { bot_accent } else { theme.fg_muted })
            .truncate(),
    );
    if !line.is_final {
        header = header.child(
            view()
                .size(px(5.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(with_alpha(speaker_accent, 0.40 + 0.60 * pulse)),
        );
    }

    view()
        .w_full()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(11.0))
        .bg(card_bg)
        .border(px(1.0))
        .border_color(card_border)
        .shadow_sm()
        .opacity(opacity.clamp(0.0, 1.0))
        .scale(scale)
        .translate_y(px(slide_y))
        .flex_row()
        .items_start()
        .gap(px(7.0))
        .pointer_events(PointerEvents::None)
        .child(
            view()
                .w(px(2.5))
                .h(px(15.0))
                .mt(px(2.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(bar_color),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(1.5))
                .child(header)
                .child(
                    text(excerpt)
                        .text_size(px(11.5))
                        .line_height(px(15.5))
                        .font_weight(if age == 0 {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if age == 0 {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        }),
                ),
        )
        .into_element()
}

/// Renders up to the latest 3 translucent conversational subtitles directly below
/// the collapsed Bot mascot or Stage 2 hover bar, with smooth entrance glow,
/// upward shift choreography, and fade-up eviction when older lines roll off.
#[allow(clippy::too_many_arguments)]
fn render_floating_subtitles(
    tracker: SubtitleAnimTracker,
    bot_name: String,
    locale: BotSpaceLocale,
    bot_accent: Hsla,
    theme: SpaceTheme,
    reduced_motion_pref: bool,
    max_width: f32,
    clock: AvatarLiveClock,
) -> Option<AnyElement> {
    if tracker.visible_lines.is_empty() && tracker.exiting.is_empty() {
        return None;
    }
    Some(
        dynamic(move || {
            let reduced = reduce_motion() || reduced_motion_pref;
            let peek_now = clock.peek_time_secs();
            let now = if !reduced && tracker.has_active_animation(peek_now) {
                clock.time_secs()
            } else {
                peek_now
            };
            let pulse = if reduced {
                0.75
            } else {
                0.5 + 0.5 * (now * 5.2).sin()
            };

            let mut stack = view()
                .mt(px(8.0))
                .w_full()
                .max_w(px(max_width))
                .relative()
                .flex_col()
                .gap(px(5.0))
                .pointer_events(PointerEvents::None);

            if !reduced {
                for item in &tracker.exiting {
                    let elapsed = (now - item.exited_at).max(0.0);
                    if elapsed >= SUBTITLE_EXIT_SECS {
                        continue;
                    }
                    let ep = (elapsed / SUBTITLE_EXIT_SECS).clamp(0.0, 1.0);
                    let ee = ep * ep;
                    let card = render_subtitle_card(
                        &item.line,
                        2,
                        &bot_name,
                        locale,
                        bot_accent,
                        theme,
                        (1.0 - ee) * 0.56,
                        -14.0 * ee,
                        1.0 - 0.04 * ee,
                        0.0,
                        0.0,
                    );
                    stack = stack.child(
                        view()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .pointer_events(PointerEvents::None)
                            .child(card),
                    );
                }
            }

            let count = tracker.visible_lines.len();
            for (idx, line) in tracker.visible_lines.iter().enumerate() {
                let age = count.saturating_sub(1).saturating_sub(idx);
                let depth_opacity = match age {
                    0 => 0.96,
                    1 => 0.78,
                    _ => 0.56,
                };
                let entered_at = tracker.entered_at_for(line.id, now);
                let elapsed = (now - entered_at).max(0.0);

                let (enter_alpha, slide_y, scale, glow) = if reduced {
                    (1.0, 0.0, 1.0, 0.0)
                } else if now < entered_at {
                    (0.0, 15.0, 0.94, 1.0)
                } else if elapsed < SUBTITLE_ENTER_SECS {
                    let p = (elapsed / SUBTITLE_ENTER_SECS).clamp(0.0, 1.0);
                    let ease = 1.0 - (1.0 - p).powi(3);
                    let gp = (elapsed / SUBTITLE_GLOW_SECS).clamp(0.0, 1.0);
                    (
                        (p / 0.65).clamp(0.0, 1.0),
                        (1.0 - ease) * 15.0,
                        0.94 + 0.06 * ease,
                        (1.0 - gp).powi(2),
                    )
                } else {
                    let gp = (elapsed / SUBTITLE_GLOW_SECS).clamp(0.0, 1.0);
                    let glow = (1.0 - gp).powi(2);
                    let shift_y = if let Some(shift_at) = tracker.last_shift_at
                        && (now - shift_at) < SUBTITLE_SHIFT_SECS
                    {
                        let sp = ((now - shift_at).max(0.0) / SUBTITLE_SHIFT_SECS).clamp(0.0, 1.0);
                        let se = 1.0 - (1.0 - sp).powi(3);
                        (1.0 - se) * 10.0
                    } else {
                        0.0
                    };
                    (1.0, shift_y, 1.0, glow)
                };

                stack = stack.child(render_subtitle_card(
                    line,
                    age,
                    &bot_name,
                    locale,
                    bot_accent,
                    theme,
                    depth_opacity * enter_alpha,
                    slide_y,
                    scale,
                    glow,
                    pulse,
                ));
            }

            stack.into_element()
        })
        .into_element(),
    )
}

/// Embedded Native Shell root for the frameless Floating Bot Mascot Live Co-Pilot window.
#[component]
pub fn BotLivePillRoot() -> impl IntoElement {
    let bridge: Arc<BotLivePillBridge> = engine_context::<Arc<BotLivePillBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| BotLivePillBridge::new(BotLivePillSnapshot::default()).0);

    let initial_snap = bridge.latest_snapshot();
    let avatar_clock = use_avatar_clock();
    let mut initial_anim = SubtitleAnimTracker::default();
    initial_anim.sync_from_snapshot(&initial_snap, avatar_clock.peek_time_secs());

    let snapshot = signal(initial_snap);
    let subtitle_anim = signal(initial_anim);
    let draft_text = signal(String::new());

    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            let now = avatar_clock.peek_time_secs();
            subtitle_anim.update(|tracker| tracker.sync_from_snapshot(&next, now));
            snapshot.set(next);
        }
    });

    view()
        .size_full()
        .style_with(move |s| {
            let weight = snapshot.with(|snap| snap.appearance.clamped_interface_font_weight());
            s.font_weight(FontWeight(weight))
        })
        .child(dynamic(move || {
            let snap = snapshot.get();
            let theme = snap.theme();
            let pal = bot_palette(snap.avatar.tile_color, theme.dark);
            let locale = snap.locale;
            let live = snap.live.as_ref();

            let phase = live
                .map(|l| l.phase)
                .unwrap_or(BotLiveCoPilotPhase::Connecting);
            let speaking = live.is_some_and(|l| l.speaking);
            let muted = live.is_some_and(|l| l.muted);
            let stt_downloading = live.is_some_and(|l| l.stt_model_downloading);
            let stt_download_percent = live.and_then(|l| l.stt_download_percent);
            let mode = live.map(|l| l.mode).unwrap_or(BotLiveCoPilotMode::CoOp);
            let capture_scope = live
                .map(|l| l.capture_scope)
                .unwrap_or(BotLiveCaptureScope::ActiveWindow);
            let is_paused_or_stopped = matches!(
                phase,
                BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
            );
            let has_error = snap
                .status_error
                .as_ref()
                .is_some_and(|e| !e.trim().is_empty());
            let stt_loading_active = stt_downloading && !has_error && !is_paused_or_stopped;
            let (expr, motion_state, mood, _status_label) = if stt_loading_active {
                (
                    BotExpressionState::Waiting,
                    AvatarMotionState::Thinking,
                    AvatarMood::Neutral,
                    stt_downloading_compact_label(locale),
                )
            } else {
                live_phase_presentation(phase, speaking, locale)
            };
            let nameplate_border = if has_error
                || matches!(phase, BotLiveCoPilotPhase::AwaitingConfirm)
                || (!stt_loading_active
                    && matches!(phase, BotLiveCoPilotPhase::Listening)
                    && !speaking
                    && muted)
            {
                with_alpha(theme.danger, 0.36)
            } else if stt_loading_active {
                with_alpha(theme.primary, 0.28)
            } else if matches!(phase, BotLiveCoPilotPhase::Listening) && !muted && !speaking {
                with_alpha(theme.success, 0.30)
            } else if matches!(phase, BotLiveCoPilotPhase::Acting) || speaking {
                with_alpha(pal.accent, 0.36)
            } else {
                theme.border_subtle
            };

            let gaze = snap
                .pointer_gaze
                .map(|(x, y)| GazeTarget { x, y })
                .or_else(|| {
                    live.and_then(|l| l.latest_pointer.as_ref())
                        .map(|ptr| pointer_to_gaze(ptr.point, (1920.0, 1080.0)))
                });

            let show_quick_bar =
                (snap.hovered || snap.expanded) && !snap.dragging && !snap.in_flight;
            let show_more_drawer = snap.expanded && !snap.dragging && !snap.in_flight;
            let is_tucked = snap.docked_edge != BotLiveDockEdge::None
                && !show_quick_bar
                && !snap.dragging
                && !snap.in_flight;
            let show_floating_subtitles =
                snap.show_subtitles && !show_more_drawer && !is_tucked && !snap.in_flight;
            let subtitle_tracker = subtitle_anim.with_untracked(|t| t.clone());

            // -----------------------------------------------------------------
            // 0. Edge-Docked Collapsed Silhouettes (Left / Right / Top)
            // -----------------------------------------------------------------
            if is_tucked {
                let accent_bar_color = if has_error
                    || matches!(phase, BotLiveCoPilotPhase::AwaitingConfirm)
                    || (!stt_loading_active
                        && matches!(phase, BotLiveCoPilotPhase::Listening)
                        && !speaking
                        && muted)
                {
                    theme.danger
                } else if stt_loading_active {
                    theme.primary
                } else if matches!(phase, BotLiveCoPilotPhase::Listening) && !speaking {
                    theme.success
                } else if matches!(phase, BotLiveCoPilotPhase::Acting) || speaking {
                    pal.accent
                } else if matches!(
                    phase,
                    BotLiveCoPilotPhase::Connecting | BotLiveCoPilotPhase::Watching
                ) {
                    theme.warning
                } else {
                    theme.fg_muted
                };

                let b_enter = bridge.clone();
                let b_leave = bridge.clone();
                let b_press = bridge.clone();

                match snap.docked_edge {
                    BotLiveDockEdge::Left => {
                        let tab = button()
                            .on_press(move || b_press.send(BotLivePillCommand::ToggleHoverBar))
                            .on_mouse_enter(move |_ev: &MouseEvent| {
                                b_enter.send(BotLivePillCommand::SetHovered(true));
                            })
                            .on_mouse_leave(move |_ev: &MouseEvent| {
                                b_leave.send(BotLivePillCommand::SetHovered(false));
                            })
                            .mt(px(PILL_MASCOT_TOP_PAD_PX))
                            .w(px(56.0))
                            .h(px(46.0))
                            .pr(px(6.0))
                            .rounded_tr(px(23.0))
                            .rounded_br(px(23.0))
                            .bg(with_alpha(theme.surface_elevated, 0.96))
                            .border(px(1.0))
                            .border_color(nameplate_border)
                            .shadow_md()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(2.0))
                            .child(
                                view()
                                    .w(px(3.0))
                                    .h(px(20.0))
                                    .rounded_tr(px(2.0))
                                    .rounded_br(px(2.0))
                                    .bg(accent_bar_color),
                            )
                            .child(bot_avatar_live_passive_motion(
                                snap.bot_id.as_str(),
                                &snap.avatar,
                                expr,
                                motion_state,
                                mood,
                                Some(GazeTarget { x: 0.48, y: 0.0 }),
                                32.0,
                                theme.dark,
                                false,
                                avatar_clock,
                            ))
                            .child(
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(accent_bar_color)
                                    .flex_shrink_0(),
                            );
                        return view()
                            .size_full()
                            .flex_col()
                            .items_start()
                            .child(tab)
                            .into_element();
                    }
                    BotLiveDockEdge::Right => {
                        let tab = button()
                            .on_press(move || b_press.send(BotLivePillCommand::ToggleHoverBar))
                            .on_mouse_enter(move |_ev: &MouseEvent| {
                                b_enter.send(BotLivePillCommand::SetHovered(true));
                            })
                            .on_mouse_leave(move |_ev: &MouseEvent| {
                                b_leave.send(BotLivePillCommand::SetHovered(false));
                            })
                            .mt(px(PILL_MASCOT_TOP_PAD_PX))
                            .w(px(56.0))
                            .h(px(46.0))
                            .pl(px(6.0))
                            .rounded_tl(px(23.0))
                            .rounded_bl(px(23.0))
                            .bg(with_alpha(theme.surface_elevated, 0.96))
                            .border(px(1.0))
                            .border_color(nameplate_border)
                            .shadow_md()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(2.0))
                            .child(
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(accent_bar_color)
                                    .flex_shrink_0(),
                            )
                            .child(bot_avatar_live_passive_motion(
                                snap.bot_id.as_str(),
                                &snap.avatar,
                                expr,
                                motion_state,
                                mood,
                                Some(GazeTarget { x: -0.48, y: 0.0 }),
                                32.0,
                                theme.dark,
                                false,
                                avatar_clock,
                            ))
                            .child(
                                view()
                                    .w(px(3.0))
                                    .h(px(20.0))
                                    .rounded_tl(px(2.0))
                                    .rounded_bl(px(2.0))
                                    .bg(accent_bar_color),
                            );
                        return view()
                            .size_full()
                            .flex_col()
                            .items_end()
                            .child(tab)
                            .into_element();
                    }
                    BotLiveDockEdge::Top => {
                        let top_pill = button()
                            .on_press(move || b_press.send(BotLivePillCommand::ToggleHoverBar))
                            .on_mouse_enter(move |_ev: &MouseEvent| {
                                b_enter.send(BotLivePillCommand::SetHovered(true));
                            })
                            .on_mouse_leave(move |_ev: &MouseEvent| {
                                b_leave.send(BotLivePillCommand::SetHovered(false));
                            })
                            .h(px(34.0))
                            .max_w(px(172.0))
                            .px(px(12.0))
                            .rounded_bl(px(16.0))
                            .rounded_br(px(16.0))
                            .bg(with_alpha(theme.surface_elevated, 0.96))
                            .border(px(1.0))
                            .border_color(nameplate_border)
                            .shadow_md()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .child(bot_avatar_live_passive_motion(
                                snap.bot_id.as_str(),
                                &snap.avatar,
                                expr,
                                motion_state,
                                mood,
                                Some(GazeTarget { x: 0.0, y: 0.42 }),
                                24.0,
                                theme.dark,
                                false,
                                avatar_clock,
                            ))
                            .child(render_live_status_effect(
                                phase,
                                speaking,
                                muted,
                                stt_downloading,
                                stt_download_percent,
                                has_error,
                                pal.accent,
                                theme,
                                avatar_clock,
                            ))
                            .child(
                                text(if stt_loading_active {
                                    stt_downloading_compact_label(locale).to_string()
                                } else {
                                    snap.bot_name.clone()
                                })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                            );
                        return view()
                            .size_full()
                            .flex_col()
                            .items_center()
                            .child(top_pill)
                            .into_element();
                    }
                    BotLiveDockEdge::None => {}
                }
            }

            let side_hover_only = show_quick_bar
                && !show_more_drawer
                && matches!(
                    snap.docked_edge,
                    BotLiveDockEdge::Left | BotLiveDockEdge::Right
                );

            let mut root_col = view()
                .size_full()
                .pt(px(PILL_MASCOT_TOP_PAD_PX))
                .pb(px(14.0))
                .flex_col();

            root_col = if side_hover_only && snap.docked_edge == BotLiveDockEdge::Left {
                root_col.items_start()
            } else if side_hover_only && snap.docked_edge == BotLiveDockEdge::Right {
                root_col.items_end()
            } else {
                root_col.px(px(14.0)).items_center()
            };

            if snap.in_flight {
                root_col = root_col
                    .opacity(snap.flight_opacity)
                    .scale(snap.flight_scale)
                    .translate_y(px(snap.flight_offset_y))
                    .pointer_events(PointerEvents::None);
            }

            // -----------------------------------------------------------------
            // 1. Floating 68 px 3D Bot Mascot + Tucked Dynamic Status Nameplate
            //    (Matches Bot Chat's top floating Bot mascot silhouette)
            // -----------------------------------------------------------------
            let mascot_scale = if snap.in_flight {
                1.0_f32
            } else if snap.dragging {
                1.06_f32
            } else if snap.hovered {
                1.04_f32
            } else {
                1.0_f32
            };
            let mascot = view()
                .flex_shrink_0()
                .scale(mascot_scale)
                .transition_all()
                .duration(150.0)
                .ease_out()
                .child(bot_avatar_live_passive_motion(
                    snap.bot_id.as_str(),
                    &snap.avatar,
                    expr,
                    motion_state,
                    mood,
                    gaze,
                    68.0,
                    theme.dark,
                    matches!(phase, BotLiveCoPilotPhase::Acting) || speaking,
                    avatar_clock,
                ));

            let bridge_nameplate_enter = bridge.clone();
            let bridge_nameplate_leave = bridge.clone();
            let bridge_nameplate_press = bridge.clone();
            let nameplate = button()
                .on_press(move || {
                    bridge_nameplate_press.send(BotLivePillCommand::ToggleHoverBar);
                })
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    bridge_nameplate_enter.send(BotLivePillCommand::SetHovered(true));
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    bridge_nameplate_leave.send(BotLivePillCommand::SetHovered(false));
                })
                .mt(px(-7.0))
                .z_index(2)
                .h(px(28.0))
                .max_w(px(216.0))
                .px(px(12.0))
                .rounded_full()
                .bg(with_alpha(theme.surface_elevated, 0.96))
                .border(px(1.0))
                .border_color(nameplate_border)
                .shadow_md()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_elevated))
                .child(render_live_status_effect(
                    phase,
                    speaking,
                    muted,
                    stt_downloading,
                    stt_download_percent,
                    has_error,
                    pal.accent,
                    theme,
                    avatar_clock,
                ))
                .child(
                    text(if stt_loading_active {
                        stt_downloading_label(stt_download_percent, locale)
                    } else {
                        snap.bot_name.clone()
                    })
                    .text_size(px(if stt_loading_active { 12.0 } else { 12.5 }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
                );

            if !show_quick_bar {
                let mut stage1 = root_col.child(mascot).child(nameplate);
                if show_floating_subtitles
                    && let Some(subtitles) = render_floating_subtitles(
                        subtitle_tracker,
                        snap.bot_name.clone(),
                        locale,
                        pal.accent,
                        theme,
                        snap.appearance.reduced_motion,
                        320.0,
                        avatar_clock,
                    )
                {
                    stage1 = stage1.child(subtitles);
                }
                return stage1.into_element();
            }

            // -----------------------------------------------------------------
            // 2. Stage 2: Hover Quick-Action Bar (Listening / Pause / Subtitles / More)
            // -----------------------------------------------------------------
            let bridge_bar_enter = bridge.clone();
            let bridge_bar_leave = bridge.clone();
            let bridge_mute = bridge.clone();
            let bridge_pause = bridge.clone();
            let bridge_subtitles = bridge.clone();
            let bridge_more = bridge.clone();
            let next_expanded = !snap.expanded;
            let next_show_subtitles = !snap.show_subtitles;

            let quick_bar = view()
                .mt(px(8.0))
                .h(px(38.0))
                .px(px(6.0))
                .rounded_full()
                .bg(with_alpha(theme.surface_elevated, 0.97))
                .border(px(1.0))
                .border_color(theme.border)
                .shadow_lg()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    bridge_bar_enter.send(BotLivePillCommand::SetHovered(true));
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    bridge_bar_leave.send(BotLivePillCommand::SetHovered(false));
                })
                // 2a. Listening / Mute toggle (shows downloading status until STT model is ready)
                .child(if stt_loading_active {
                    view()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded_full()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .bg(theme.surface_subtle)
                        .child(render_stt_loading_spinner(
                            12.0,
                            stt_download_percent,
                            theme.primary,
                            theme.dark,
                            avatar_clock,
                        ))
                        .child(
                            text(locale.tr("Downloading", "下载中", "下載中"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .into_element()
                } else {
                    button()
                        .on_press(move || {
                            bridge_mute.send(BotLivePillCommand::ToggleMute(!muted));
                        })
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded_full()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .bg(if muted {
                            with_alpha(theme.danger, 0.14)
                        } else {
                            with_alpha(theme.success, 0.13)
                        })
                        .hover(move |s| {
                            s.bg(if muted {
                                with_alpha(theme.danger, 0.22)
                            } else {
                                with_alpha(theme.success, 0.21)
                            })
                        })
                        .child(
                            svg(if muted {
                                icons::mic_off()
                            } else {
                                icons::mic()
                            })
                            .size(px(13.0))
                            .text_color(if muted {
                                theme.danger
                            } else {
                                theme.success
                            }),
                        )
                        .child(
                            text(if muted {
                                locale.tr("Muted", "静音", "靜音")
                            } else {
                                locale.tr("Listen", "倾听", "傾聽")
                            })
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if muted {
                                theme.danger
                            } else {
                                theme.success
                            }),
                        )
                        .into_element()
                })
                // 2b. Pause / Resume toggle
                .child(
                    button()
                        .on_press(move || {
                            if is_paused_or_stopped {
                                bridge_pause.send(BotLivePillCommand::Resume);
                            } else {
                                bridge_pause.send(BotLivePillCommand::Pause);
                            }
                        })
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded_full()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .bg(if is_paused_or_stopped {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            svg(if is_paused_or_stopped {
                                icons::play()
                            } else {
                                icons::pause()
                            })
                            .size(px(12.0))
                            .text_color(if is_paused_or_stopped {
                                pal.accent
                            } else {
                                theme.fg_secondary
                            }),
                        )
                        .child(
                            text(if is_paused_or_stopped {
                                locale.tr("Resume", "继续", "繼續")
                            } else {
                                locale.tr("Pause", "暂停", "暫停")
                            })
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_paused_or_stopped {
                                pal.accent
                            } else {
                                theme.fg_secondary
                            }),
                        ),
                )
                // 2c. Temporary Floating Subtitles toggle
                .child(
                    button()
                        .on_press(move || {
                            bridge_subtitles
                                .send(BotLivePillCommand::ToggleSubtitles(next_show_subtitles));
                        })
                        .size(px(28.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(if snap.show_subtitles {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .hover(move |s| {
                            s.bg(if snap.show_subtitles {
                                with_alpha(pal.accent, 0.22)
                            } else {
                                theme.surface_hover
                            })
                        })
                        .child(
                            svg(if snap.show_subtitles {
                                icons::captions()
                            } else {
                                icons::captions_off()
                            })
                            .size(px(13.5))
                            .text_color(if snap.show_subtitles {
                                pal.accent
                            } else {
                                theme.fg_muted
                            }),
                        ),
                )
                // 2d. More / Collapse drawer toggle
                .child(
                    button()
                        .on_press(move || {
                            bridge_more.send(BotLivePillCommand::SetExpanded(next_expanded));
                        })
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded_full()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .bg(if snap.expanded {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(if snap.expanded {
                                locale.tr("Less", "收起", "收合")
                            } else {
                                locale.tr("More", "更多", "更多")
                            })
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if snap.expanded {
                                pal.accent
                            } else {
                                theme.fg_secondary
                            }),
                        )
                        .child(
                            svg(if snap.expanded {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(12.5))
                            .text_color(if snap.expanded {
                                pal.accent
                            } else {
                                theme.fg_secondary
                            }),
                        ),
                );

            if !show_more_drawer {
                if side_hover_only {
                    let b_side_enter = bridge.clone();
                    let b_side_leave = bridge.clone();
                    let mut side_inner = view()
                        .w(px(PILL_SIDE_HOVER_INNER_WIDTH_PX))
                        .flex_col()
                        .items_center()
                        .child(mascot)
                        .child(nameplate)
                        .child(quick_bar);
                    if show_floating_subtitles
                        && let Some(subtitles) = render_floating_subtitles(
                            subtitle_tracker,
                            snap.bot_name.clone(),
                            locale,
                            pal.accent,
                            theme,
                            snap.appearance.reduced_motion,
                            PILL_SIDE_HOVER_INNER_WIDTH_PX,
                            avatar_clock,
                        )
                    {
                        side_inner = side_inner.child(subtitles);
                    }
                    let mut side_zone = view()
                        .w(px(PILL_SIDE_HOVER_INNER_WIDTH_PX + PILL_SIDE_HOVER_INSET_PX))
                        .flex_col()
                        .on_mouse_enter(move |_ev: &MouseEvent| {
                            b_side_enter.send(BotLivePillCommand::SetHovered(true));
                        })
                        .on_mouse_leave(move |_ev: &MouseEvent| {
                            b_side_leave.send(BotLivePillCommand::SetHovered(false));
                        });
                    side_zone = if snap.docked_edge == BotLiveDockEdge::Left {
                        side_zone.pl(px(PILL_SIDE_HOVER_INSET_PX)).items_start()
                    } else {
                        side_zone.pr(px(PILL_SIDE_HOVER_INSET_PX)).items_end()
                    };
                    side_zone = side_zone.child(side_inner);
                    return root_col.child(side_zone).into_element();
                }
                if snap.docked_edge == BotLiveDockEdge::Top {
                    let b_top_enter = bridge.clone();
                    let b_top_leave = bridge.clone();
                    let top_zone = view()
                        .w(px(PILL_HOVER_WIDTH_PX - 16.0))
                        .flex_col()
                        .items_center()
                        .on_mouse_enter(move |_ev: &MouseEvent| {
                            b_top_enter.send(BotLivePillCommand::SetHovered(true));
                        })
                        .on_mouse_leave(move |_ev: &MouseEvent| {
                            b_top_leave.send(BotLivePillCommand::SetHovered(false));
                        })
                        .child(mascot)
                        .child(nameplate)
                        .child(quick_bar);
                    let mut top_root = root_col.child(top_zone);
                    if show_floating_subtitles
                        && let Some(subtitles) = render_floating_subtitles(
                            subtitle_tracker,
                            snap.bot_name.clone(),
                            locale,
                            pal.accent,
                            theme,
                            snap.appearance.reduced_motion,
                            320.0,
                            avatar_clock,
                        )
                    {
                        top_root = top_root.child(subtitles);
                    }
                    return top_root.into_element();
                }
                let mut stage2 = root_col.child(mascot).child(nameplate).child(quick_bar);
                if show_floating_subtitles
                    && let Some(subtitles) = render_floating_subtitles(
                        subtitle_tracker,
                        snap.bot_name.clone(),
                        locale,
                        pal.accent,
                        theme,
                        snap.appearance.reduced_motion,
                        320.0,
                        avatar_clock,
                    )
                {
                    stage2 = stage2.child(subtitles);
                }
                return stage2.into_element();
            }

            root_col = root_col.child(mascot).child(nameplate).child(quick_bar);

            // -----------------------------------------------------------------
            // 3. Stage 3: Expanded "More" Operations Drawer Card
            // -----------------------------------------------------------------
            let bridge_drawer_enter = bridge.clone();
            let bridge_drawer_leave = bridge.clone();
            let mut body = view()
                .mt(px(8.0))
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .p(px(12.0))
                .rounded(px(16.0))
                .bg(with_alpha(theme.surface_elevated, 0.97))
                .border(px(1.0))
                .border_color(theme.border)
                .shadow_lg()
                .overflow_hidden()
                .flex_col()
                .gap(px(10.0))
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    bridge_drawer_enter.send(BotLivePillCommand::SetHovered(true));
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    bridge_drawer_leave.send(BotLivePillCommand::SetHovered(false));
                });

            // 2a. 3-Mode Segmented Control (`Guide` | `Co-op` | `Show me`)
            let modes = [
                BotLiveCoPilotMode::Guide,
                BotLiveCoPilotMode::CoOp,
                BotLiveCoPilotMode::Demonstrate,
            ];
            let mut mode_track = view()
                .w_full()
                .p(px(2.0))
                .rounded(px(9.0))
                .bg(theme.pill_track)
                .flex_row()
                .items_center()
                .gap(px(2.0));
            for m in modes {
                let selected = mode == m;
                let bridge_mode = bridge.clone();
                mode_track = mode_track.child(
                    button()
                        .on_press(move || {
                            bridge_mode.send(BotLivePillCommand::SetMode(m));
                        })
                        .flex_1()
                        .h(px(26.0))
                        .rounded(px(7.0))
                        .items_center()
                        .justify_center()
                        .bg(if selected {
                            theme.surface_elevated
                        } else {
                            Hsla::transparent_black()
                        })
                        .hover(move |s| {
                            s.bg(if selected {
                                theme.surface_elevated
                            } else {
                                theme.surface_hover
                            })
                        })
                        .child(
                            text(mode_label(m, locale))
                                .text_size(px(11.5))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if selected {
                                    theme.fg
                                } else {
                                    theme.fg_secondary
                                }),
                        ),
                );
            }
            body = body.child(mode_track);

            // 2b. Inline Confirm Pill (when an approval-gated action is pending)
            if let Some(confirm) = live.and_then(|l| l.pending_confirm.as_ref()) {
                let req_deny = confirm.request_id.clone();
                let req_allow = confirm.request_id.clone();
                let bridge_deny = bridge.clone();
                let bridge_allow = bridge.clone();
                body = body.child(
                    view()
                        .w_full()
                        .p(px(9.0))
                        .rounded(px(10.0))
                        .bg(with_alpha(theme.danger, 0.08))
                        .border(px(1.0))
                        .border_color(with_alpha(theme.danger, 0.30))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(confirm.summary.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    text(confirm.target_app.clone())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(11.0))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_shrink_0()
                                        .child(
                                            button()
                                                .on_press(move || {
                                                    bridge_deny.send(
                                                        BotLivePillCommand::ResolveConfirm {
                                                            request_id: req_deny.clone(),
                                                            approved: false,
                                                        },
                                                    );
                                                })
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .bg(theme.surface_elevated)
                                                .border(px(1.0))
                                                .border_color(theme.border)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(locale.tr("Cancel", "取消", "取消"))
                                                        .text_size(px(11.5))
                                                        .text_color(theme.fg_secondary),
                                                ),
                                        )
                                        .child(
                                            button()
                                                .on_press(move || {
                                                    bridge_allow.send(
                                                        BotLivePillCommand::ResolveConfirm {
                                                            request_id: req_allow.clone(),
                                                            approved: true,
                                                        },
                                                    );
                                                })
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .bg(theme.primary)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(locale.tr(
                                                        "Allow",
                                                        "允许操作",
                                                        "允許操作",
                                                    ))
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.primary_fg),
                                                ),
                                        ),
                                ),
                        ),
                );
            }

            // 2c. Inline error banner (if any)
            if let Some(err) = snap.status_error.as_ref().filter(|e| !e.trim().is_empty()) {
                body = body.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(with_alpha(theme.danger, 0.10))
                        .child(
                            text(err.clone())
                                .text_size(px(11.5))
                                .text_color(theme.danger),
                        ),
                );
            }

            // 2c-bis. Demonstrate ("Show me") semantic recording panel
            if let Some(demo) = live.and_then(|l| l.demo_recording.as_ref())
                && (mode == BotLiveCoPilotMode::Demonstrate || !demo.steps.is_empty())
            {
                let step_count = demo.steps.len();
                let replay_running = demo.replay_running;
                let has_steps = step_count > 0;
                let b_clear = bridge.clone();
                let b_replay = bridge.clone();
                let b_save = bridge.clone();

                let mut demo_box = view()
                    .w_full()
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(view().size(px(7.0)).rounded_full().bg(
                                        if replay_running {
                                            pal.accent
                                        } else {
                                            theme.warning
                                        },
                                    ))
                                    .child(
                                        text(demo_status_label(step_count, replay_running, locale))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg),
                                    ),
                            )
                            .child(when(
                                move || has_steps && !replay_running,
                                move || {
                                    let bc = b_clear.clone();
                                    button()
                                        .on_press(move || bc.send(BotLivePillCommand::ClearDemo))
                                        .h(px(20.0))
                                        .px(px(6.0))
                                        .rounded(px(6.0))
                                        .hover(move |s| s.bg(theme.surface_hover))
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(locale.tr("Clear", "清空", "清空"))
                                                .text_size(px(10.5))
                                                .text_color(theme.fg_muted),
                                        )
                                },
                            )),
                    );

                if demo.steps.is_empty() {
                    demo_box = demo_box.child(
                        text(locale.tr(
                            "Click or Alt+drag on screen to demonstrate steps.",
                            "在屏幕上点击或按住 Alt 圈选即可录制示范步骤。",
                            "在螢幕上點擊或按住 Alt 圈選即可錄製示範步驟。",
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                    );
                } else {
                    for step in demo.steps.iter().rev().take(4).rev() {
                        demo_box = demo_box.child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    text(format!("{}.", step.index))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(step.summary.clone())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(11.0))
                                        .text_color(if step.redacted {
                                            theme.fg_muted
                                        } else {
                                            theme.fg
                                        })
                                        .truncate(),
                                ),
                        );
                    }

                    if let Some(note) = demo.last_replay_summary.as_deref() {
                        demo_box = demo_box.child(
                            text(note.to_string())
                                .text_size(px(10.5))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        );
                    } else if demo.saved_memory_journal_id.is_some() {
                        demo_box = demo_box.child(
                            text(locale.tr(
                                "Saved to Bot memory",
                                "已保存到 Bot 记忆",
                                "已儲存到 Bot 記憶",
                            ))
                            .text_size(px(10.5))
                            .text_color(theme.success),
                        );
                    }

                    demo_box = demo_box.child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                button()
                                    .on_press(move || {
                                        if !replay_running {
                                            b_save.send(BotLivePillCommand::SaveDemoToMemory);
                                        }
                                    })
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(theme.surface_card)
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(locale.tr("Save to memory", "存为记忆", "存為記憶"))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    ),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        if !replay_running {
                                            b_replay.send(BotLivePillCommand::ReplayDemo);
                                        }
                                    })
                                    .h(px(24.0))
                                    .px(px(9.0))
                                    .rounded(px(6.0))
                                    .bg(pal.accent)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(if replay_running {
                                            locale.tr("Replaying", "回放中", "回放中")
                                        } else {
                                            locale.tr("Replay steps", "回放步骤", "回放步驟")
                                        })
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(contrast_fg(pal.accent)),
                                    ),
                            ),
                    );
                }

                body = body.child(demo_box);
            }

            // 2d. Bounded Live Transcript Strip
            let mut transcript_col = view().w_full().p(px(8.0)).flex_col().gap(px(6.0));
            if snap.transcript.is_empty() {
                transcript_col = transcript_col.child(
                    text(if stt_loading_active {
                        locale.tr(
                            "Downloading offline speech model. Voice recording will start automatically once finished; you can type below in the meantime.",
                            "语音模型下载中，下载完成后会自动开始语音录音；期间可先在下方输入文字指令。",
                            "語音模型下載中，下載完成後會自動開始語音錄音；期間可先在下方輸入文字指令。",
                        )
                    } else {
                        locale.tr(
                            "Speak naturally or type below to work together on screen.",
                            "直接说话或在下方输入指令，我会看着屏幕和你一起操作。",
                            "直接說話或在下方輸入指令，我會看著螢幕和你一起操作。",
                        )
                    })
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
            } else {
                for line in snap.transcript.iter().rev().take(6).rev() {
                    let who = match line.role {
                        BotLiveTranscriptRole::User => locale.tr("You", "你", "你"),
                        BotLiveTranscriptRole::Bot => snap.bot_name.as_str(),
                        BotLiveTranscriptRole::System => locale.tr("System", "系统", "系統"),
                    };
                    let who_color = match line.role {
                        BotLiveTranscriptRole::User => theme.fg_muted,
                        BotLiveTranscriptRole::Bot => pal.accent,
                        BotLiveTranscriptRole::System => theme.warning,
                    };
                    transcript_col = transcript_col.child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                text(who.to_string())
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(who_color),
                            )
                            .child(
                                text(line.text.clone())
                                    .text_size(px(12.0))
                                    .text_color(theme.fg),
                            ),
                    );
                }
            }
            body = body.child(
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .child(transcript_col),
            );

            // 2e. Conditional Linked Background Worker Strip
            if let Some(worker_sid) = live.and_then(|l| l.linked_worker_sessions.last()) {
                let sid_open = worker_sid.clone();
                let bridge_worker = bridge.clone();
                let worker_count = live.map(|l| l.linked_worker_sessions.len()).unwrap_or(1);
                body = body.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(pal.soft_tint)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr_fmt(
                                "{count} linked worker",
                                "已关联 {count} 个后台 Worker",
                                "已關聯 {count} 個背景 Worker",
                                &[("count", worker_count.to_string())],
                            ))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.accent)
                            .truncate(),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    bridge_worker.send(BotLivePillCommand::OpenWorkerSession(
                                        sid_open.clone(),
                                    ));
                                })
                                .h(px(22.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(pal.accent)
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .child(
                                    text(locale.tr("Open workspace", "查看工作区", "檢視工作區"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(contrast_fg(pal.accent)),
                                ),
                        ),
                );
            }

            // 2f. Hybrid Text Composer (usable when muted or typing precise values)
            let can_send_memo = computed(move || !draft_text.with(|s| s.trim().is_empty()));
            let bridge_send = bridge.clone();
            let composer = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(9.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.composer_border)
                        .child(
                            input()
                                .w_full()
                                .value(move || draft_text.get())
                                .placeholder(locale.tr(
                                    "Type an instruction when speaking is inconvenient",
                                    "不便说话时可在此输入指令",
                                    "不便說話時可在此輸入指令",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(pal.accent)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |val: &str| {
                                    draft_text.set(val.to_string());
                                }),
                        ),
                )
                .child(dynamic(move || {
                    let can_send = can_send_memo.get();
                    let bridge_send = bridge_send.clone();
                    button()
                        .on_press(move || {
                            let msg = draft_text.get_untracked();
                            let trimmed = msg.trim().to_string();
                            if !trimmed.is_empty() {
                                draft_text.set(String::new());
                                bridge_send.send(BotLivePillCommand::SendText(trimmed));
                            }
                        })
                        .h(px(30.0))
                        .px(px(11.0))
                        .rounded(px(8.0))
                        .bg(if can_send {
                            theme.primary
                        } else {
                            theme.surface_subtle
                        })
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(
                            text(locale.tr("Send", "发送", "傳送"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if can_send {
                                    theme.primary_fg
                                } else {
                                    theme.fg_muted
                                }),
                        )
                        .into_element()
                }));
            body = body.child(composer);

            // 2g. Footer Band: capture scope + temporary subtitles toggle + shortcut hint + End SayGo
            let bridge_end = bridge.clone();
            let bridge_scope = bridge.clone();
            let bridge_footer_subs = bridge.clone();
            let next_scope = next_capture_scope(capture_scope);
            let footer_next_subs = !snap.show_subtitles;
            let footer = view()
                .w_full()
                .pt(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            button()
                                .on_press(move || {
                                    bridge_scope
                                        .send(BotLivePillCommand::SetCaptureScope(next_scope));
                                })
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .bg(theme.surface_subtle)
                                .flex_shrink_0()
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    text(capture_scope_label(capture_scope, locale))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    bridge_footer_subs.send(
                                        BotLivePillCommand::ToggleSubtitles(footer_next_subs),
                                    );
                                })
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .flex_shrink_0()
                                .bg(if snap.show_subtitles {
                                    pal.soft_tint
                                } else {
                                    theme.surface_subtle
                                })
                                .hover(move |s| {
                                    s.bg(if snap.show_subtitles {
                                        with_alpha(pal.accent, 0.22)
                                    } else {
                                        theme.surface_hover
                                    })
                                })
                                .child(
                                    svg(if snap.show_subtitles {
                                        icons::captions()
                                    } else {
                                        icons::captions_off()
                                    })
                                    .size(px(11.0))
                                    .text_color(if snap.show_subtitles {
                                        pal.accent
                                    } else {
                                        theme.fg_muted
                                    }),
                                )
                                .child(
                                    text(locale.tr("CC", "字幕", "字幕"))
                                        .text_size(px(10.5))
                                        .text_color(if snap.show_subtitles {
                                            pal.accent
                                        } else {
                                            theme.fg_muted
                                        }),
                                ),
                        )
                        .child(
                            text(locale.tr("Esc×2 stop", "Esc×2 急停", "Esc×2 急停"))
                                .min_w(px(0.0))
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            bridge_end.send(BotLivePillCommand::EndCoPilot);
                        })
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .bg(with_alpha(theme.danger, 0.10))
                        .flex_shrink_0()
                        .hover(move |s| s.bg(with_alpha(theme.danger, 0.18)))
                        .items_center()
                        .justify_center()
                        .child(
                            text(locale.tr("End SayGo", "结束 SayGo", "結束 SayGo"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.danger),
                        ),
                );
            body = body.child(footer);

            root_col.child(body).into_element()
        }))
}

/// Cycles the live screen capture scope cleanly in footer quick-switch order.
pub fn next_capture_scope(scope: BotLiveCaptureScope) -> BotLiveCaptureScope {
    match scope {
        BotLiveCaptureScope::ActiveWindow => BotLiveCaptureScope::Display,
        BotLiveCaptureScope::Display => BotLiveCaptureScope::VirtualDesktop,
        BotLiveCaptureScope::VirtualDesktop => BotLiveCaptureScope::ActiveWindow,
    }
}

/// Concise localized header label for the `Demonstrate` ("Show me") recording panel.
pub fn demo_status_label(
    step_count: usize,
    replay_running: bool,
    locale: BotSpaceLocale,
) -> String {
    if replay_running {
        return locale
            .tr("Replaying workflow", "正在回放步骤", "正在回放步驟")
            .to_string();
    }
    if step_count == 0 {
        locale
            .tr("Show me · Ready", "看我示范 · 待录制", "看我示範 · 待錄製")
            .to_string()
    } else {
        locale.tr_fmt(
            "Show me · {count} steps",
            "看我示范 · 已录 {count} 步",
            "看我示範 · 已錄 {count} 步",
            &[("count", step_count.to_string())],
        )
    }
}

/// Default Target-Anchored Confirm Pill width (logical px).
pub const CONFIRM_PILL_WIDTH_PX: f64 = 340.0;
/// Default Target-Anchored Confirm Pill height (logical px).
pub const CONFIRM_PILL_HEIGHT_PX: f64 = 112.0;
/// Vertical clearance between the target element and the Confirm Pill.
pub const CONFIRM_PILL_GAP_PX: f64 = 8.0;
/// Viewport margin enforced when clamping the Confirm Pill inside display bounds.
pub const CONFIRM_PILL_MARGIN_PX: f64 = 12.0;

/// Computes clamped desktop coordinates for the Target-Anchored Confirm Pill.
///
/// Placement rules (Surface Spec §5.2):
/// 1. Prefer placing the pill `8 px` below `target`, horizontally centered.
/// 2. If bottom clearance inside `display_work_area` is insufficient, flip
///    `8 px` above `target`.
/// 3. If `target` is absent, anchor near the upper-center of `active_window`
///    (or `display_work_area`).
/// 4. Always clamp strictly inside `display_work_area` (supporting negative
///    multi-monitor coordinates cleanly).
pub fn compute_confirm_pill_bounds(
    target: Option<vibex_core::ComputerRect>,
    active_window: Option<vibex_core::ComputerRect>,
    display_work_area: vibex_core::ComputerRect,
    pill_size: (f64, f64),
) -> vibex_core::ComputerRect {
    let pill_w = pill_size.0.max(1.0);
    let pill_h = pill_size.1.max(1.0);

    let min_x = display_work_area.x + CONFIRM_PILL_MARGIN_PX;
    let max_x = (display_work_area.x + display_work_area.width - pill_w - CONFIRM_PILL_MARGIN_PX)
        .max(min_x);
    let min_y = display_work_area.y + CONFIRM_PILL_MARGIN_PX;
    let max_y = (display_work_area.y + display_work_area.height - pill_h - CONFIRM_PILL_MARGIN_PX)
        .max(min_y);

    let (raw_x, raw_y) = if let Some(t) = target {
        let center_x = t.x + (t.width - pill_w) * 0.5;
        let below_y = t.y + t.height + CONFIRM_PILL_GAP_PX;
        let above_y = t.y - pill_h - CONFIRM_PILL_GAP_PX;
        let fits_below = below_y <= max_y;
        let fits_above = above_y >= min_y;
        let chosen_y = if fits_below {
            below_y
        } else if fits_above {
            above_y
        } else {
            below_y
        };
        (center_x, chosen_y)
    } else if let Some(win) = active_window {
        let center_x = win.x + (win.width - pill_w) * 0.5;
        let upper_y = win.y + 44.0;
        (center_x, upper_y)
    } else {
        let center_x = display_work_area.x + (display_work_area.width - pill_w) * 0.5;
        let upper_y = display_work_area.y + 56.0;
        (center_x, upper_y)
    };

    vibex_core::ComputerRect {
        x: raw_x.clamp(min_x, max_x),
        y: raw_y.clamp(min_y, max_y),
        width: pill_w,
        height: pill_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> vibex_core::ComputerRect {
        vibex_core::ComputerRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn confirm_pill_places_below_flips_above_clamps_multimonitor_and_falls_back() {
        let work = rect(0.0, 0.0, 1920.0, 1080.0);
        let target = rect(500.0, 300.0, 120.0, 36.0);
        let below = compute_confirm_pill_bounds(
            Some(target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(below.y, target.y + target.height + CONFIRM_PILL_GAP_PX);
        assert_eq!(below.x, 500.0 + (120.0 - CONFIRM_PILL_WIDTH_PX) * 0.5);

        let bottom_target = rect(800.0, 1000.0, 140.0, 40.0);
        let flipped = compute_confirm_pill_bounds(
            Some(bottom_target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(
            flipped.y,
            bottom_target.y - CONFIRM_PILL_HEIGHT_PX - CONFIRM_PILL_GAP_PX
        );

        let left_display = rect(-1920.0, 0.0, 1920.0, 1080.0);
        let edge_target = rect(-1915.0, 200.0, 40.0, 30.0);
        let clamped = compute_confirm_pill_bounds(
            Some(edge_target),
            None,
            left_display,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert!(clamped.x >= left_display.x + CONFIRM_PILL_MARGIN_PX);
        assert!(
            clamped.x + clamped.width
                <= left_display.x + left_display.width - CONFIRM_PILL_MARGIN_PX
        );

        let win = rect(200.0, 100.0, 800.0, 600.0);
        let fallback = compute_confirm_pill_bounds(
            None,
            Some(win),
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(fallback.x, 200.0 + (800.0 - CONFIRM_PILL_WIDTH_PX) * 0.5);
        assert_eq!(fallback.y, 144.0);
    }

    #[test]
    fn phase_presentation_covers_all_phases_without_trailing_ellipses() {
        let phases = [
            BotLiveCoPilotPhase::Connecting,
            BotLiveCoPilotPhase::Listening,
            BotLiveCoPilotPhase::Watching,
            BotLiveCoPilotPhase::Acting,
            BotLiveCoPilotPhase::Guide,
            BotLiveCoPilotPhase::AwaitingConfirm,
            BotLiveCoPilotPhase::Paused,
            BotLiveCoPilotPhase::Stopped,
        ];
        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for phase in phases {
                for speaking in [false, true] {
                    let (_, _, _, label) = live_phase_presentation(phase, speaking, locale);
                    assert!(!label.is_empty());
                    assert!(!label.ends_with('…'), "trailing ellipsis in `{label}`");
                    assert!(!label.ends_with("..."), "trailing dots in `{label}`");
                }
            }
            for mode in [
                BotLiveCoPilotMode::Guide,
                BotLiveCoPilotMode::CoOp,
                BotLiveCoPilotMode::Demonstrate,
            ] {
                let label = mode_label(mode, locale);
                assert!(!label.ends_with('…'));
                assert!(!label.ends_with("..."));
            }
        }
    }

    #[test]
    fn pointer_to_gaze_maps_center_and_clamps_corners() {
        let center = pointer_to_gaze((960.0, 540.0), (1920.0, 1080.0));
        assert!(center.x.abs() < 0.001);
        assert!(center.y.abs() < 0.001);

        let bottom_right = pointer_to_gaze((2400.0, 1500.0), (1920.0, 1080.0));
        assert_eq!(bottom_right.x, 1.0);
        assert_eq!(bottom_right.y, 1.0);
    }

    #[test]
    fn pill_snapshot_merges_streaming_deltas_and_caps_transcript_length() {
        let mut snap = BotLivePillSnapshot::default();
        snap.push_transcript(BotLiveTranscriptRole::Bot, "Got ".to_string(), false);
        snap.push_transcript(BotLiveTranscriptRole::Bot, "it".to_string(), false);
        assert_eq!(snap.transcript.len(), 1);
        assert_eq!(snap.transcript[0].text, "Got it");

        snap.push_transcript(BotLiveTranscriptRole::Bot, "Got it now".to_string(), true);
        assert_eq!(snap.transcript.len(), 1);
        assert!(snap.transcript[0].is_final);
        assert_eq!(snap.transcript[0].text, "Got it now");

        for i in 0..40 {
            snap.push_transcript(BotLiveTranscriptRole::User, format!("line {i}"), true);
        }
        assert_eq!(snap.transcript.len(), PILL_MAX_TRANSCRIPT_LINES);
        assert_eq!(snap.transcript.last().unwrap().text, "line 39");
    }

    #[test]
    fn capture_scope_cycles_and_demo_status_copy_has_no_trailing_ellipses() {
        assert_eq!(
            next_capture_scope(BotLiveCaptureScope::ActiveWindow),
            BotLiveCaptureScope::Display
        );
        assert_eq!(
            next_capture_scope(BotLiveCaptureScope::Display),
            BotLiveCaptureScope::VirtualDesktop
        );
        assert_eq!(
            next_capture_scope(BotLiveCaptureScope::VirtualDesktop),
            BotLiveCaptureScope::ActiveWindow
        );

        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for (count, running) in [(0, false), (3, false), (3, true)] {
                let lbl = demo_status_label(count, running, locale);
                assert!(!lbl.is_empty());
                assert!(!lbl.ends_with('…') && !lbl.ends_with("..."));
            }
        }
    }

    #[test]
    fn dock_edge_snap_and_active_regions_align_with_mascot_handles() {
        assert_eq!(
            resolve_dock_edge_snap(10.0, 200.0, 68.0, 0.0, 0.0, 1920.0, 28.0),
            BotLiveDockEdge::Left
        );
        assert_eq!(
            resolve_dock_edge_snap(1830.0, 200.0, 68.0, 0.0, 0.0, 1920.0, 28.0),
            BotLiveDockEdge::Right
        );
        assert_eq!(
            resolve_dock_edge_snap(900.0, 12.0, 68.0, 0.0, 0.0, 1920.0, 28.0),
            BotLiveDockEdge::Top
        );
        assert_eq!(
            resolve_dock_edge_snap(900.0, 300.0, 68.0, 0.0, 0.0, 1920.0, 28.0),
            BotLiveDockEdge::None
        );

        for edge in [
            BotLiveDockEdge::None,
            BotLiveDockEdge::Left,
            BotLiveDockEdge::Right,
            BotLiveDockEdge::Top,
        ] {
            for hovered in [false, true] {
                let region = compute_pill_active_region(edge, hovered, false, false)
                    .expect("non-expanded region should be bounded");
                let handle =
                    compute_mascot_drag_rect(PILL_EXPANDED_WIDTH_PX, edge, hovered, false, false);
                assert!(
                    handle.0 >= region.0,
                    "handle left inside region for {edge:?}"
                );
                assert!(
                    handle.0 + handle.2 <= region.0 + region.2,
                    "handle right inside region for {edge:?}"
                );
                assert!(
                    handle.1 >= region.1,
                    "handle top inside region for {edge:?}"
                );
                assert!(
                    handle.1 + handle.3 <= region.1 + region.3,
                    "handle bottom inside region for {edge:?}"
                );
            }
            assert!(compute_pill_active_region(edge, true, true, false).is_none());
        }

        // Mascot & tucked nameplate are both draggable; hover quick bar (y=120) is not.
        let center_x = PILL_EXPANDED_WIDTH_PX * 0.5;
        assert!(is_in_pill_drag_zone(
            center_x,
            40.0,
            PILL_EXPANDED_WIDTH_PX,
            BotLiveDockEdge::None,
            true,
            false,
            false
        ));
        assert!(is_in_pill_drag_zone(
            center_x,
            84.0,
            PILL_EXPANDED_WIDTH_PX,
            BotLiveDockEdge::None,
            true,
            false,
            false
        ));
        assert!(!is_in_pill_drag_zone(
            center_x,
            122.0,
            PILL_EXPANDED_WIDTH_PX,
            BotLiveDockEdge::None,
            true,
            false,
            false
        ));

        // Side-docked hover column fits completely inside the hover active region.
        const {
            assert!(
                PILL_SIDE_HOVER_INSET_PX + PILL_SIDE_HOVER_INNER_WIDTH_PX <= PILL_HOVER_WIDTH_PX
            );
            assert!(PILL_HOVER_WIDTH_PX <= PILL_EXPANDED_WIDTH_PX);
        }

        // Active regions align flush to custom container widths (preventing right-edge clipping
        // if an OS viewport is slightly wider than `PILL_EXPANDED_WIDTH_PX`).
        let wide_container = PILL_EXPANDED_WIDTH_PX + 8.0;
        let right_tucked = compute_pill_active_region_in(
            wide_container,
            BotLiveDockEdge::Right,
            false,
            false,
            false,
        )
        .expect("right docked region");
        assert!(((right_tucked.0 + right_tucked.2) - wide_container).abs() < 0.01);

        let right_hovered = compute_pill_active_region_in(
            wide_container,
            BotLiveDockEdge::Right,
            true,
            false,
            false,
        )
        .expect("right hovered region");
        assert!(((right_hovered.0 + right_hovered.2) - wide_container).abs() < 0.01);

        let centered_hover = compute_pill_active_region_in(
            wide_container,
            BotLiveDockEdge::None,
            true,
            false,
            false,
        )
        .expect("centered hover region");
        let region_center = centered_hover.0 + centered_hover.2 * 0.5;
        assert!((region_center - wide_container * 0.5).abs() < 0.01);
    }

    #[test]
    fn stt_downloading_labels_are_localized_and_have_no_trailing_ellipses() {
        assert_eq!(
            stt_downloading_label(None, BotSpaceLocale::ZhCn),
            "语音模型下载中"
        );
        assert_eq!(
            stt_downloading_label(Some(0), BotSpaceLocale::ZhCn),
            "语音模型下载中"
        );
        assert_eq!(
            stt_downloading_label(Some(42), BotSpaceLocale::ZhCn),
            "语音模型下载中 42%"
        );
        assert_eq!(
            stt_downloading_label(None, BotSpaceLocale::En),
            "Downloading speech model"
        );
        assert_eq!(
            stt_downloading_label(Some(75), BotSpaceLocale::En),
            "Downloading speech 75%"
        );
        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for pct in [None, Some(0), Some(42), Some(100)] {
                let lbl = stt_downloading_label(pct, locale);
                assert!(!lbl.is_empty());
                assert!(!lbl.ends_with('…') && !lbl.ends_with("..."));
            }
            let compact = stt_downloading_compact_label(locale);
            assert!(!compact.is_empty());
            assert!(!compact.ends_with('…') && !compact.ends_with("..."));
        }
    }

    #[test]
    fn floating_subtitles_keep_latest_three_conversational_messages_and_track_evictions() {
        let mut snap = BotLivePillSnapshot::default();
        assert!(snap.show_subtitles);

        snap.push_transcript(BotLiveTranscriptRole::User, "第一句".to_string(), true);
        snap.push_transcript(
            BotLiveTranscriptRole::System,
            "system notice".to_string(),
            true,
        );
        snap.push_transcript(BotLiveTranscriptRole::Bot, "好的，".to_string(), false);
        let streaming_id = snap.transcript.last().unwrap().id;
        snap.push_transcript(BotLiveTranscriptRole::Bot, "我来处理".to_string(), false);
        assert_eq!(snap.transcript.last().unwrap().id, streaming_id);
        snap.push_transcript(
            BotLiveTranscriptRole::Bot,
            "好的，我来处理".to_string(),
            true,
        );
        assert_eq!(snap.transcript.last().unwrap().id, streaming_id);
        snap.push_transcript(BotLiveTranscriptRole::User, "第二句".to_string(), true);

        let three = recent_floating_subtitles(&snap.transcript);
        assert_eq!(three.len(), PILL_MAX_FLOATING_SUBTITLES);
        assert_eq!(three[0].text, "第一句");
        assert_eq!(three[1].text, "好的，我来处理");
        assert_eq!(three[2].text, "第二句");

        let mut tracker = SubtitleAnimTracker::default();
        tracker.sync_from_snapshot(&snap, 1.0);
        assert!(tracker.was_visible);
        assert_eq!(tracker.visible_lines.len(), 3);
        assert!(tracker.exiting.is_empty());

        // 4th conversational message evicts the oldest ("第一句").
        snap.push_transcript(BotLiveTranscriptRole::Bot, "已经完成了".to_string(), true);
        tracker.sync_from_snapshot(&snap, 2.0);
        assert_eq!(tracker.visible_lines.len(), 3);
        assert_eq!(tracker.visible_lines[0].text, "好的，我来处理");
        assert_eq!(tracker.visible_lines[2].text, "已经完成了");
        assert_eq!(tracker.exiting.len(), 1);
        assert_eq!(tracker.exiting[0].line.text, "第一句");

        // Expanding "More" drawer hides subtitles and clears exiting queue;
        // collapsing restores them with staggered entrance timestamps.
        snap.expanded = true;
        tracker.sync_from_snapshot(&snap, 3.0);
        assert!(!tracker.was_visible);
        assert!(tracker.exiting.is_empty());

        snap.expanded = false;
        tracker.sync_from_snapshot(&snap, 4.0);
        assert!(tracker.was_visible);
        assert_eq!(tracker.entered_at.len(), 3);
        assert!(tracker.entered_at[2].1 > tracker.entered_at[0].1);
    }

    #[test]
    fn subtitle_excerpt_normalizes_whitespace_and_truncates_utf8_safely() {
        assert_eq!(
            format_subtitle_excerpt("  你好\n  世界  ", 20, false),
            "你好 世界"
        );
        let head = format_subtitle_excerpt("一二三四五六七八九十", 6, false);
        assert_eq!(head.chars().count(), 6);
        assert!(head.ends_with('…'));

        let tail = format_subtitle_excerpt("一二三四五六七八九十", 6, true);
        assert_eq!(tail.chars().count(), 6);
        assert!(tail.starts_with('…'));
        assert!(tail.ends_with('十'));
    }
}
