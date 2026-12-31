//! Smooth streaming presentation and damped bottom-follow motion for desktop
//! project sessions.
//!
//! This module keeps all streaming motion state machines self-contained and
//! side-effect-free so `TimelineSurfaceView` can drive smooth追底 (damped
//! bottom-follow), adaptive streaming reveal pacing, and one-shot live process
//! row entrances without breaking `gpui-fast`'s list scroll layers, `.cached()`
//! settled turns, or reduced-motion / inactive-window guarantees.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Hsla, IntoElement as _, ParentElement as _, Styled as _, div, linear_color_stop,
    linear_gradient, px,
};
use gpui_component::v_flex;

use crate::motion;

// ---------------------------------------------------------------------------
// Bottom fade veil (mirroring the top fade veil without scroll-offset reads)
// ---------------------------------------------------------------------------

/// Piecewise ease-out bands (`(height_px, start_alpha, end_alpha)`) for the
/// bottom fade veil above the composer in a project session timeline.
///
/// Total height is 24px (each band a multiple of 4px so adjacent segments land
/// on integer physical pixels at 100%–200% DPI). Because the virtual list's
/// `py_4` (16px) plus the trailing turn's `pb_5` (20px) leave 36px below the
/// last line of text when settled at the live edge, this veil keeps settled
/// prose crisp while dissolving incoming lines that glide upward during smooth
/// bottom-follow or manual scroll.
pub(crate) const AGENT_TIMELINE_BOTTOM_FADE_BANDS: [(f32, f32, f32); 3] =
    [(8.0, 0.00, 0.16), (8.0, 0.16, 0.48), (8.0, 0.48, 1.00)];

/// Renders the subtle non-interactive translucent gradient veil pinned to the
/// bottom edge of a project session's timeline viewport.
///
/// Matches `render_timeline_top_fade_veil`: zero scroll-offset reads (preserves
/// `gpui-fast`'s `splice_cached`), pointer/wheel/selection pass-through, and
/// wallpaper-aware `Hsla::opacity` scaling.
pub(crate) fn render_timeline_bottom_fade_veil(background: Hsla) -> AnyElement {
    // Over a translucent wallpaper surface, stacking a full-strength page
    // gradient at the timeline's bottom edge creates a visible shelf above the
    // composer; damp the veil so scrolling lines soften without a hard band.
    let background = if background.a < 0.99 {
        background.opacity(0.18)
    } else {
        background
    };
    let mut veil = v_flex()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .overflow_hidden();
    for (height_px, from_alpha, to_alpha) in AGENT_TIMELINE_BOTTOM_FADE_BANDS {
        veil = veil.child(
            div()
                .w_full()
                .h(px(height_px))
                .flex_none()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(background.opacity(from_alpha), 0.0),
                    linear_color_stop(background.opacity(to_alpha), 1.0),
                )),
        );
    }
    veil.into_any_element()
}

// ---------------------------------------------------------------------------
// P0: Exponentially damped bottom-follow & smooth jump-to-bottom controller
// ---------------------------------------------------------------------------

/// Exponential damping time constant for live streaming tail follow.
///
/// 65ms (~45ms half-life) turns discrete `+22px` line wraps into ~110ms glides
/// and merges continuous streaming output into a steady, readable scroll
/// without feeling laggy.
const LIVE_CHASE_TAU_SECS: f32 = 0.065;

/// Exponential damping time constant for explicit "scroll to bottom" / sent
/// message jumps: slightly brisker than live chase so long glides land crisply.
const JUMP_CHASE_TAU_SECS: f32 = 0.058;

/// Distance at or below which smooth follow snaps cleanly into
/// `gpui::FollowMode::Tail` and stops scheduling animation frames.
pub(crate) const SMOOTH_SCROLL_SETTLE_EPSILON_PX: f32 = 0.75;

/// Minimum non-zero advance per frame so the final tail does not crawl at
/// sub-pixel speeds on high-refresh displays.
const SMOOTH_SCROLL_MIN_STEP_PX: f32 = 0.75;

/// If live streaming bursts push the target farther than this multiple of the
/// viewport height, fast-forward first so the reader never falls far behind.
const LIVE_CHASE_MAX_LAG_VIEWPORT_RATIO: f32 = 1.10;
const LIVE_CHASE_FAST_FORWARD_LEAVE_RATIO: f32 = 0.65;

/// If an explicit jump-to-bottom starts farther than this multiple of the
/// viewport height, pre-position closer before gliding in so jumping from deep
/// history stays brisk (~250–320ms).
const JUMP_MAX_GLIDE_VIEWPORT_RATIO: f32 = 1.40;
const JUMP_PREPOSITION_LEAVE_RATIO: f32 = 1.10;

/// Minimum viewport height before viewport-proportional lag clamping applies.
const MIN_VIEWPORT_FOR_LAG_CLAMP_PX: f32 = 64.0;

/// Step delta bounds so a paused tab or jittery first frame never overshoots or
/// stalls.
const DT_MIN_SECS: f32 = 0.004;
const DT_MAX_SECS: f32 = 0.050;
const FIRST_STEP_DT_SECS: f32 = 1.0 / 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SmoothScrollMode {
    #[default]
    Idle,
    /// Chasing newly appended height at the live edge while streaming.
    LiveChase,
    /// Explicit return-to-bottom click or sent-message focus glide.
    JumpToBottom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SmoothScrollStep {
    /// No smooth scroll is active; stop scheduling frames.
    Idle,
    /// Advance `ListState::scroll_by(px(delta))` downward by this positive distance.
    Advance(f32),
    /// Within settle epsilon; re-engage `FollowMode::Tail` and stop scheduling frames.
    LandAtBottom,
}

/// Per-session smooth bottom-follow and jump-to-bottom controller.
///
/// Owned by `SessionView`. Driven from `window.on_next_frame` (outside
/// `TimelineSurfaceView::render`), so advancing `ListState::scroll_by` preserves
/// `gpui-fast`'s scroll-layer compositing (`owner_animating == false`).
#[derive(Debug, Default)]
pub(crate) struct TimelineSmoothScroll {
    mode: SmoothScrollMode,
    last_tick: Option<Instant>,
    /// True on the frame new height was committed before `gpui::list` lays it
    /// out, so we skip stepping until the list reports the new `max_offset`.
    pending_layout_frame: bool,
    frame_scheduled: bool,
}

impl TimelineSmoothScroll {
    pub(crate) fn is_active(&self) -> bool {
        self.mode != SmoothScrollMode::Idle
    }

    #[cfg(test)]
    pub(crate) fn is_jump(&self) -> bool {
        self.mode == SmoothScrollMode::JumpToBottom
    }

    /// Arms damped bottom chasing for live streaming growth. If a chase or jump
    /// is already running, keeps its clock continuous instead of restarting.
    /// Defers one layout frame so `gpui::list` measures the newly grown row
    /// before `remaining_px` is sampled.
    pub(crate) fn arm_live_chase(&mut self) {
        self.pending_layout_frame = true;
        if self.mode == SmoothScrollMode::Idle {
            self.mode = SmoothScrollMode::LiveChase;
            self.last_tick = None;
        }
    }

    /// Arms a brisk damped glide to the bottom (button click or sent message).
    /// Pass `wait_for_layout = true` when a brand-new turn was just appended at
    /// the live edge so the list lays it out before sampling `remaining_px`.
    pub(crate) fn arm_jump_to_bottom(&mut self, wait_for_layout: bool) {
        self.mode = SmoothScrollMode::JumpToBottom;
        self.last_tick = None;
        self.pending_layout_frame = wait_for_layout;
    }

    /// Consumes the one-frame layout deferral flag; returns `true` when the
    /// caller should let `gpui::list` lay out once before advancing.
    pub(crate) fn take_pending_layout_frame(&mut self) -> bool {
        std::mem::take(&mut self.pending_layout_frame)
    }

    /// Immediately hands control back to the user with zero resistance.
    pub(crate) fn cancel(&mut self) {
        self.mode = SmoothScrollMode::Idle;
        self.last_tick = None;
        self.pending_layout_frame = false;
    }

    /// Records that an `on_next_frame` callback is queued for this session.
    /// Returns `true` if the caller should schedule one, `false` if one is
    /// already in flight.
    pub(crate) fn try_mark_frame_scheduled(&mut self) -> bool {
        if self.frame_scheduled {
            false
        } else {
            self.frame_scheduled = true;
            true
        }
    }

    pub(crate) fn clear_frame_scheduled(&mut self) {
        self.frame_scheduled = false;
    }

    /// Computes one frame's downward scroll delta toward the live bottom edge.
    ///
    /// `remaining_px` is the padding-normalized distance from the current
    /// viewport bottom to the document bottom (`timeline_distance_to_bottom`).
    pub(crate) fn step(
        &mut self,
        remaining_px: f32,
        viewport_height_px: f32,
        now: Instant,
        speed_scale: f32,
    ) -> SmoothScrollStep {
        if self.mode == SmoothScrollMode::Idle {
            return SmoothScrollStep::Idle;
        }
        if self.last_tick == Some(now) {
            return SmoothScrollStep::Idle;
        }
        if !remaining_px.is_finite() || remaining_px <= SMOOTH_SCROLL_SETTLE_EPSILON_PX {
            self.cancel();
            return SmoothScrollStep::LandAtBottom;
        }

        let dt = self
            .last_tick
            .replace(now)
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(FIRST_STEP_DT_SECS)
            .clamp(DT_MIN_SECS, DT_MAX_SECS);

        if viewport_height_px.is_finite() && viewport_height_px >= MIN_VIEWPORT_FOR_LAG_CLAMP_PX {
            match self.mode {
                SmoothScrollMode::LiveChase => {
                    if remaining_px > viewport_height_px * LIVE_CHASE_MAX_LAG_VIEWPORT_RATIO {
                        let jump =
                            remaining_px - viewport_height_px * LIVE_CHASE_FAST_FORWARD_LEAVE_RATIO;
                        return SmoothScrollStep::Advance(jump.min(remaining_px));
                    }
                }
                SmoothScrollMode::JumpToBottom => {
                    if remaining_px > viewport_height_px * JUMP_MAX_GLIDE_VIEWPORT_RATIO {
                        let jump = remaining_px - viewport_height_px * JUMP_PREPOSITION_LEAVE_RATIO;
                        return SmoothScrollStep::Advance(jump.min(remaining_px));
                    }
                }
                SmoothScrollMode::Idle => unreachable!(),
            }
        }

        let base_tau = match self.mode {
            SmoothScrollMode::LiveChase => LIVE_CHASE_TAU_SECS,
            SmoothScrollMode::JumpToBottom => JUMP_CHASE_TAU_SECS,
            SmoothScrollMode::Idle => unreachable!(),
        };
        let scale = if speed_scale.is_finite() && speed_scale > 0.0 {
            speed_scale
        } else {
            1.0
        };
        let tau = (base_tau * scale).max(0.001);
        let alpha = 1.0 - (-dt / tau).exp();
        let step = (remaining_px * alpha)
            .max(SMOOTH_SCROLL_MIN_STEP_PX)
            .min(remaining_px);
        SmoothScrollStep::Advance(step)
    }
}

// ---------------------------------------------------------------------------
// P1: Adaptive backlog-proportional streaming reveal pacer
// ---------------------------------------------------------------------------

/// Reveal cadence for the active streaming prose row (30fps), aligned with
/// `RUNTIME_UI_STREAMING_COALESCE_DELAY`, `SHIMMER_MAX_FPS`, and `gpui-base`'s
/// `STREAM_FADE_TICK` so the UI never runs competing out-of-phase timers.
pub(crate) const STREAMING_PACER_TICK_INTERVAL: Duration = Duration::from_millis(33);

/// If a newly observed streaming row already holds more than this many bytes
/// (e.g. switching into an already-streaming session), seed at full length
/// instead of replaying existing text from zero.
const STREAMING_PACER_COLD_SEED_THRESHOLD_BYTES: usize = 96;

/// Backlog threshold (in Unicode scalar values) separating normal prose flow
/// from high-speed burst catch-up.
const STREAMING_PACER_SMALL_BACKLOG_CHARS: usize = 24;
const STREAMING_PACER_SMALL_CATCHUP_RATIO: f32 = 0.30;
const STREAMING_PACER_LARGE_CATCHUP_RATIO: f32 = 0.38;
const STREAMING_PACER_MIN_SMALL_CHARS: usize = 3;
const STREAMING_PACER_MIN_LARGE_CHARS: usize = 6;
const STREAMING_PACER_BACKLOG_SCAN_CAP_CHARS: usize = 512;

/// Maximum forward lookahead (in bytes) to avoid splitting an ASCII word.
const STREAMING_PACER_WORD_LOOKAHEAD_BYTES: usize = 10;

/// Maximum forward lookahead (in bytes) on the same line to avoid exposing a
/// freshly opened inline Markdown delimiter (`**`, `*`, `` ` ``, `~~`, `[`)
/// when its closing delimiter has already arrived in the committed buffer.
const STREAMING_PACER_INLINE_MD_LOOKAHEAD_BYTES: usize = 28;

/// Maximum per-row monotonic high-water marks retained per session so
/// long sessions stay memory-bounded without ever resetting active rows.
const STREAMING_PACER_HIGH_WATER_CAPACITY: usize = 64;

/// Per-session adaptive reveal pacer for the active streaming Markdown row.
///
/// Smooths uneven SSE/ACP chunk bursts into a continuous 30Hz flow while
/// keeping visual lag bounded (~≤140ms), preserving `Arc<str>` pointer
/// identity when the displayed prefix has not advanced, and enforcing a strict
/// per-row monotonic high-water mark so already-shown text can never disappear
/// and replay when frame-gate / focus / throttle flags toggle.
#[derive(Debug, Default)]
pub(crate) struct StreamingRevealPacer {
    row_id: Option<String>,
    displayed_bytes: usize,
    committed_bytes: usize,
    last_advance_at: Option<Instant>,
    cached_slice: Option<(usize, Arc<str>)>,
    timer_armed: bool,
    /// Strict monotonic high-water byte count already handed to the UI per row
    /// in the current session. Cleared only on session switch (`reset`).
    high_water_bytes: BTreeMap<String, usize>,
}

impl StreamingRevealPacer {
    /// Clears all state including per-row high-water marks (session switch /
    /// full timeline cache clear only).
    pub(crate) fn reset(&mut self) {
        self.row_id = None;
        self.displayed_bytes = 0;
        self.committed_bytes = 0;
        self.last_advance_at = None;
        self.cached_slice = None;
        self.timer_armed = false;
        self.high_water_bytes.clear();
    }

    /// Stops active timer scheduling (e.g. reduced motion, inactive window, or
    /// frame-gate degradation) WITHOUT erasing per-row high-water marks so
    /// resuming later never rewinds already-displayed text.
    pub(crate) fn pause(&mut self) {
        self.row_id = None;
        self.displayed_bytes = 0;
        self.committed_bytes = 0;
        self.last_advance_at = None;
        self.cached_slice = None;
        self.timer_armed = false;
    }

    /// Records that at least `displayed_bytes` of `row_id` have already been
    /// rendered to the user (including fallback / unthrottled renders), raising
    /// the monotonic floor so future pacer ticks can never shrink below it.
    pub(crate) fn note_displayed(&mut self, row_id: &str, displayed_bytes: usize) {
        if displayed_bytes == 0 {
            return;
        }
        if let Some(entry) = self.high_water_bytes.get_mut(row_id) {
            if displayed_bytes > *entry {
                *entry = displayed_bytes;
            }
        } else {
            if self.high_water_bytes.len() >= STREAMING_PACER_HIGH_WATER_CAPACITY
                && let Some(oldest_key) = self
                    .high_water_bytes
                    .keys()
                    .find(|key| self.row_id.as_deref() != Some(key.as_str()))
                    .cloned()
            {
                self.high_water_bytes.remove(&oldest_key);
            }
            self.high_water_bytes
                .insert(row_id.to_string(), displayed_bytes);
        }
        if self.row_id.as_deref() == Some(row_id) && displayed_bytes > self.displayed_bytes {
            self.displayed_bytes = displayed_bytes;
            self.cached_slice = None;
        }
    }

    /// Updates the known authoritative length of the active streaming row
    /// during `render_timeline_surface` (before `gpui::list` lazily prepaints
    /// row items) so `next_tick_delay` arms the 33ms timer on the same frame.
    pub(crate) fn sync_committed(&mut self, row_id: &str, committed_bytes: usize) {
        if committed_bytes == 0 {
            return;
        }
        if self.row_id.as_deref() == Some(row_id) {
            self.committed_bytes = committed_bytes;
            return;
        }
        let floor = self.high_water_bytes.get(row_id).copied().unwrap_or(0);
        if committed_bytes > floor
            && (floor > 0 || committed_bytes <= STREAMING_PACER_COLD_SEED_THRESHOLD_BYTES)
        {
            self.row_id = Some(row_id.to_string());
            self.displayed_bytes = floor;
            self.committed_bytes = committed_bytes;
            self.last_advance_at = None;
            self.cached_slice = None;
        }
    }

    pub(crate) fn has_backlog(&self) -> bool {
        self.row_id.is_some() && self.displayed_bytes < self.committed_bytes
    }

    pub(crate) fn try_mark_timer_armed(&mut self) -> bool {
        if self.timer_armed {
            false
        } else {
            self.timer_armed = true;
            true
        }
    }

    pub(crate) fn clear_timer_armed(&mut self) {
        self.timer_armed = false;
    }

    /// How long until the next pacer advance should fire, if backlog remains.
    pub(crate) fn next_tick_delay(&self, now: Instant) -> Option<Duration> {
        if !self.has_backlog() {
            return None;
        }
        let elapsed = self
            .last_advance_at
            .map(|prev| now.saturating_duration_since(prev))
            .unwrap_or(STREAMING_PACER_TICK_INTERVAL);
        Some(STREAMING_PACER_TICK_INTERVAL.saturating_sub(elapsed))
    }

    /// Resolves the paced prefix to hand to `TextViewState` for `row_id`.
    ///
    /// Returns `None` when pacing is bypassed (row not streaming, smooth motion
    /// disabled, or empty source) so the caller falls through to the full
    /// authoritative source snapshot with zero overhead while recording the
    /// monotonic high-water mark.
    pub(crate) fn resolve_source(
        &mut self,
        row_id: &str,
        full_source: &str,
        streaming: bool,
        smooth_enabled: bool,
        now: Instant,
    ) -> Option<Arc<str>> {
        if !streaming || !smooth_enabled || full_source.is_empty() {
            self.note_displayed(row_id, full_source.len());
            if self.row_id.as_deref() == Some(row_id) || !streaming {
                self.pause();
            }
            return None;
        }

        let floor = floor_char_boundary(
            full_source,
            self.high_water_bytes
                .get(row_id)
                .copied()
                .unwrap_or(0)
                .min(full_source.len()),
        );

        let switched_row = self.row_id.as_deref() != Some(row_id);
        if switched_row {
            self.row_id = Some(row_id.to_string());
            self.cached_slice = None;
            self.last_advance_at = None;
            // Entering an already-populated streaming row (e.g. session switch)
            // seeds immediately at the current length so existing text never
            // replays from byte 0; returning to a previously seen row never
            // drops below its recorded monotonic high-water mark.
            let cold_seed =
                if floor == 0 && full_source.len() > STREAMING_PACER_COLD_SEED_THRESHOLD_BYTES {
                    full_source.len()
                } else {
                    0
                };
            self.displayed_bytes = floor.max(cold_seed);
        } else if self.displayed_bytes < floor {
            self.displayed_bytes = floor;
            self.cached_slice = None;
        }

        // If an upstream correction shortened or rewrote the prefix, snap to
        // the authoritative text instead of indexing past or showing stale bytes.
        if self.displayed_bytes > full_source.len()
            || !full_source.is_char_boundary(self.displayed_bytes)
            || self
                .cached_slice
                .as_ref()
                .is_some_and(|(_, cached)| !full_source.starts_with(cached.as_ref()))
        {
            self.displayed_bytes = full_source.len();
            self.cached_slice = None;
            self.last_advance_at = Some(now);
            self.high_water_bytes
                .insert(row_id.to_string(), full_source.len());
        }

        self.committed_bytes = full_source.len();

        if self.displayed_bytes < full_source.len() {
            let ready = self.displayed_bytes == 0
                || self.last_advance_at.is_none_or(|prev| {
                    now.saturating_duration_since(prev) >= STREAMING_PACER_TICK_INTERVAL
                });
            if ready {
                let next = next_paced_boundary(full_source, self.displayed_bytes);
                if next > self.displayed_bytes {
                    self.displayed_bytes = next;
                    self.cached_slice = None;
                }
                self.last_advance_at = Some(now);
            }
        }

        self.note_displayed(row_id, self.displayed_bytes);

        if let Some((cached_len, cached)) = &self.cached_slice
            && *cached_len == self.displayed_bytes
        {
            return Some(cached.clone());
        }

        let slice = full_source
            .get(..self.displayed_bytes)
            .unwrap_or(full_source);
        let arc: Arc<str> = Arc::from(slice);
        self.cached_slice = Some((self.displayed_bytes, arc.clone()));
        Some(arc)
    }
}

/// Computes the next UTF-8 and Markdown-safe byte offset after `current` when
/// draining `source` in one adaptive pacer tick.
pub(crate) fn next_paced_boundary(source: &str, current: usize) -> usize {
    let current = floor_char_boundary(source, current.min(source.len()));
    if current >= source.len() {
        return source.len();
    }
    let remaining = &source[current..];

    let backlog_chars = remaining
        .chars()
        .take(STREAMING_PACER_BACKLOG_SCAN_CAP_CHARS)
        .count();
    if backlog_chars <= 4 {
        return source.len();
    }

    let step_chars = if backlog_chars <= STREAMING_PACER_SMALL_BACKLOG_CHARS {
        ((backlog_chars as f32) * STREAMING_PACER_SMALL_CATCHUP_RATIO)
            .ceil()
            .max(STREAMING_PACER_MIN_SMALL_CHARS as f32) as usize
    } else {
        ((backlog_chars as f32) * STREAMING_PACER_LARGE_CATCHUP_RATIO)
            .ceil()
            .max(STREAMING_PACER_MIN_LARGE_CHARS as f32) as usize
    };

    let mut candidate = remaining
        .char_indices()
        .nth(step_chars)
        .map(|(offset, _)| current + offset)
        .unwrap_or(source.len());

    // Avoid splitting mid-ASCII word when the word ends within a short lookahead.
    candidate = extend_to_ascii_word_end(source, candidate);

    // Avoid exposing freshly opened inline Markdown delimiters when the closing
    // delimiter is already present in the committed buffer on the same line.
    candidate = extend_past_inline_markdown_delimiter(source, current, candidate);

    candidate.clamp(current, source.len())
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn is_ascii_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn extend_to_ascii_word_end(source: &str, candidate: usize) -> usize {
    if candidate == 0 || candidate >= source.len() {
        return candidate;
    }
    let bytes = source.as_bytes();
    if !is_ascii_word_byte(bytes[candidate - 1]) || !is_ascii_word_byte(bytes[candidate]) {
        return candidate;
    }
    let limit = (candidate + STREAMING_PACER_WORD_LOOKAHEAD_BYTES).min(source.len());
    let mut end = candidate;
    while end < limit && is_ascii_word_byte(bytes[end]) {
        end += 1;
    }
    // Only snap forward if the word actually ended within the lookahead window
    // (avoid stretching across very long identifiers or URLs).
    if end == source.len() || !is_ascii_word_byte(bytes[end]) {
        end
    } else {
        candidate
    }
}

fn extend_past_inline_markdown_delimiter(source: &str, start: usize, candidate: usize) -> usize {
    if candidate >= source.len() || candidate <= start {
        return candidate;
    }
    let newly_exposed = &source[start..candidate];
    let tail_window = &source[candidate
        ..floor_char_boundary(
            source,
            (candidate + STREAMING_PACER_INLINE_MD_LOOKAHEAD_BYTES).min(source.len()),
        )];
    // Never look across a newline — multi-line structures (fences, lists) should
    // not be pulled together.
    let same_line_tail = tail_window
        .split_once('\n')
        .map(|(head, _)| head)
        .unwrap_or(tail_window);

    // Check most common short inline delimiters (`**`, `` ` ``, `~~`, `*`, `[`).
    for (open, close) in [
        ("**", "**"),
        ("~~", "~~"),
        ("`", "`"),
        ("*", "*"),
        ("[", "]"),
    ] {
        if newly_exposed.ends_with(open)
            && let Some(close_pos) = same_line_tail.find(close)
        {
            let after_close = candidate + close_pos + close.len();
            if after_close <= source.len() && source.is_char_boundary(after_close) {
                return after_close;
            }
        }
    }
    candidate
}

// ---------------------------------------------------------------------------
// P2: One-shot entrance tracker for newly arriving live process rows
// ---------------------------------------------------------------------------

/// Duration of a live process row's entrance glide.
pub(crate) const LIVE_ROW_ENTRANCE_DURATION: Duration = Duration::from_millis(150);

/// Relative vertical rise in logical pixels for a newly arriving live row.
/// Applied via Taffy relative `top` inset so sibling layout geometry is exact
/// from frame 0.
pub(crate) const LIVE_ROW_ENTRANCE_RISE_PX: f32 = 4.0;

/// Cap on tracked row ids per session so very long sessions keep bounded memory.
const LIVE_ROW_SEEN_CAPACITY: usize = 1024;
/// If a single frame introduces more unseen process rows than this cap (e.g.
/// authoritative snapshot replacement or history replay), seed them silently
/// rather than playing a wall of entrances.
const LIVE_ROW_BULK_SEED_THRESHOLD: usize = 4;

/// Tracks which process rows have already been seen in a session so only brand-new
/// rows arriving during a live turn play a brief one-shot entrance.
///
/// Authoritative loads, session switches, and history prepends seed existing ids
/// silently without animating.
#[derive(Debug, Default)]
pub(crate) struct LiveRowEntranceTracker {
    seeded: bool,
    seen_ids: HashSet<String>,
    active: BTreeMap<String, Instant>,
}

impl LiveRowEntranceTracker {
    /// Clears all state so the next render seeds existing rows silently.
    pub(crate) fn reset(&mut self) {
        self.seeded = false;
        self.seen_ids.clear();
        self.active.clear();
    }

    /// Marks every currently loaded row id as seen without triggering entrances.
    pub(crate) fn seed_existing<'a>(&mut self, row_ids: impl Iterator<Item = &'a str>) {
        self.seen_ids.clear();
        self.active.clear();
        for id in row_ids {
            if self.seen_ids.len() >= LIVE_ROW_SEEN_CAPACITY {
                break;
            }
            self.seen_ids.insert(id.to_string());
        }
        self.seeded = true;
    }

    /// Guards against bulk authoritative replacements or history prepends by
    /// silently seeding unseen ids whenever a single frame introduces more than
    /// `LIVE_ROW_BULK_SEED_THRESHOLD` unseen rows at once.
    pub(crate) fn absorb_bulk_unseen<'a>(
        &mut self,
        row_ids: impl Iterator<Item = &'a str> + Clone,
    ) {
        if !self.seeded {
            self.seed_existing(row_ids);
            return;
        }
        let unseen = row_ids
            .clone()
            .filter(|id| !self.seen_ids.contains(*id))
            .take(LIVE_ROW_BULK_SEED_THRESHOLD + 1)
            .count();
        if unseen > LIVE_ROW_BULK_SEED_THRESHOLD {
            for id in row_ids {
                if self.seen_ids.len() >= LIVE_ROW_SEEN_CAPACITY {
                    break;
                }
                self.seen_ids.insert(id.to_string());
            }
        }
    }

    /// Observes `row_id` during render and returns its eased entrance progress
    /// (`0.0..1.0`) if an entrance animation is currently active, or `None` when
    /// the row should render at rest with zero wrapper overhead.
    pub(crate) fn observe(
        &mut self,
        row_id: &str,
        live_turn: bool,
        smooth_enabled: bool,
        now: Instant,
        speed_scale: f32,
    ) -> Option<f32> {
        let scale = if speed_scale.is_finite() && speed_scale > 0.0 {
            speed_scale
        } else {
            1.0
        };
        let duration = LIVE_ROW_ENTRANCE_DURATION.mul_f32(scale);

        if !self.seeded {
            if self.seen_ids.len() < LIVE_ROW_SEEN_CAPACITY {
                self.seen_ids.insert(row_id.to_string());
            }
            return None;
        }

        if !smooth_enabled || duration.is_zero() {
            if !self.seen_ids.contains(row_id) && self.seen_ids.len() < LIVE_ROW_SEEN_CAPACITY {
                self.seen_ids.insert(row_id.to_string());
            }
            self.active.remove(row_id);
            return None;
        }

        if !self.seen_ids.contains(row_id) {
            // Never wipe `seen_ids` mid-session: clearing the set would make
            // already-visible rows appear "unseen" and flash back to opacity 0.08.
            if self.seen_ids.len() >= LIVE_ROW_SEEN_CAPACITY {
                return None;
            }
            self.seen_ids.insert(row_id.to_string());
            if live_turn {
                self.active.insert(row_id.to_string(), now);
                return Some(0.0);
            }
            return None;
        }

        let started_at = *self.active.get(row_id)?;
        let elapsed = now.saturating_duration_since(started_at);
        if elapsed >= duration {
            self.active.remove(row_id);
            return None;
        }
        let raw = (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0);
        Some(motion::EASE_OUT_EXPO.eval(raw))
    }

    /// Drops settled entrances and reports whether another animation frame is
    /// still needed.
    pub(crate) fn prune_and_has_active(&mut self, now: Instant, speed_scale: f32) -> bool {
        if self.active.is_empty() {
            return false;
        }
        let scale = if speed_scale.is_finite() && speed_scale > 0.0 {
            speed_scale
        } else {
            1.0
        };
        let duration = LIVE_ROW_ENTRANCE_DURATION.mul_f32(scale);
        self.active
            .retain(|_, started| now.saturating_duration_since(*started) < duration);
        !self.active.is_empty()
    }
}

/// Applies the live-row entrance visual transform (opacity + relative `top`
/// rise) when `progress` is `Some(t)`, returning `element` untouched when `None`.
pub(crate) fn apply_live_row_entrance(element: AnyElement, progress: Option<f32>) -> AnyElement {
    let Some(t) = progress else {
        return element;
    };
    let t = t.clamp(0.0, 1.0);
    div()
        .w_full()
        .min_w_0()
        .relative()
        .opacity(0.08 + 0.92 * t)
        .top(px(LIVE_ROW_ENTRANCE_RISE_PX * (1.0 - t)))
        .child(element)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Discrete mouse-wheel smoothing & zero-entity-write wheel gesture bridge
// ---------------------------------------------------------------------------

/// Exponential damping time constant for discrete mouse-wheel line detents
/// (`ScrollDelta::Lines`).
///
/// 42ms (~29ms half-life) turns a 60px wheel click into a crisp ~110ms glide
/// with immediate first-frame response (~32% on frame 0), removing the choppy
/// 60px single-frame jump look without feeling floaty. Trackpad pixel deltas
/// (`ScrollDelta::Pixels`) bypass this completely so OS inertia stays native.
const WHEEL_SMOOTH_TAU_SECS: f32 = 0.042;
const WHEEL_SMOOTH_SETTLE_EPSILON_PX: f32 = 0.5;
const WHEEL_SMOOTH_MIN_STEP_PX: f32 = 0.5;
const WHEEL_SMOOTH_MAX_BACKLOG_VIEWPORT_RATIO: f32 = 4.0;
const WHEEL_SMOOTH_MIN_BACKLOG_CAP_PX: f32 = 800.0;

/// Per-session damped smooth scroll state for discrete mouse-wheel detents.
///
/// Driven inside `TimelineSurfaceView`'s `window.on_next_frame` via
/// `ListState::set_offset_from_scrollbar`, so every glide frame stays inside
/// `gpui-fast`'s scroll-layer compositing path with zero `VibexWorkbench`
/// writes.
#[derive(Debug, Default)]
pub(crate) struct TimelineWheelSmoother {
    /// Remaining signed pixel delta (`> 0` scrolls upward toward older turns,
    /// `< 0` scrolls downward toward newer turns, matching `ScrollDelta`).
    remaining_px: f32,
    last_tick: Option<Instant>,
    frame_scheduled: bool,
}

impl TimelineWheelSmoother {
    pub(crate) fn is_active(&self) -> bool {
        self.remaining_px.abs() > WHEEL_SMOOTH_SETTLE_EPSILON_PX
    }

    pub(crate) fn cancel(&mut self) {
        self.remaining_px = 0.0;
        self.last_tick = None;
    }

    pub(crate) fn try_mark_frame_scheduled(&mut self) -> bool {
        if self.frame_scheduled {
            false
        } else {
            self.frame_scheduled = true;
            true
        }
    }

    pub(crate) fn clear_frame_scheduled(&mut self) {
        self.frame_scheduled = false;
    }

    /// Queues a discrete wheel detent (`delta_y` in pixels, matching
    /// `ScrollDelta::pixel_delta`). Reversing direction discards stale opposite
    /// momentum immediately so direction changes have zero rubber-band lag.
    pub(crate) fn push(&mut self, delta_y: f32, viewport_height_px: f32) {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        let max_backlog = (viewport_height_px.max(0.0) * WHEEL_SMOOTH_MAX_BACKLOG_VIEWPORT_RATIO)
            .max(WHEEL_SMOOTH_MIN_BACKLOG_CAP_PX);
        if self.remaining_px != 0.0 && self.remaining_px.signum() != delta_y.signum() {
            self.remaining_px = delta_y.clamp(-max_backlog, max_backlog);
            self.last_tick = None;
        } else {
            self.remaining_px = (self.remaining_px + delta_y).clamp(-max_backlog, max_backlog);
        }
    }

    /// Advances one damped frame and returns the signed pixel delta to apply,
    /// or `None` when settled (or when called twice at the exact same instant).
    pub(crate) fn step(&mut self, now: Instant, speed_scale: f32) -> Option<f32> {
        let abs_remaining = self.remaining_px.abs();
        if !self.remaining_px.is_finite() || abs_remaining <= WHEEL_SMOOTH_SETTLE_EPSILON_PX {
            if self.remaining_px != 0.0 && self.remaining_px.is_finite() {
                let tail = self.remaining_px;
                self.cancel();
                return Some(tail);
            }
            self.cancel();
            return None;
        }
        if self.last_tick == Some(now) {
            return None;
        }
        let dt = self
            .last_tick
            .replace(now)
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(FIRST_STEP_DT_SECS)
            .clamp(DT_MIN_SECS, DT_MAX_SECS);
        let scale = if speed_scale.is_finite() && speed_scale > 0.0 {
            speed_scale
        } else {
            1.0
        };
        let tau = (WHEEL_SMOOTH_TAU_SECS * scale).max(0.001);
        let alpha = 1.0 - (-dt / tau).exp();
        let step_mag = (abs_remaining * alpha)
            .max(WHEEL_SMOOTH_MIN_STEP_PX)
            .min(abs_remaining);
        let signed_step = step_mag.copysign(self.remaining_px);
        self.remaining_px -= signed_step;
        if self.remaining_px.abs() <= WHEEL_SMOOTH_SETTLE_EPSILON_PX {
            let total = signed_step + self.remaining_px;
            self.cancel();
            return Some(total);
        }
        Some(signed_step)
    }
}

/// Settled turn height observed during an active wheel gesture, held outside
/// `VibexWorkbench` so newly scrolled-in turns never write to the workbench
/// entity mid-scroll and never break `gpui-fast` scroll-layer compositing.
#[derive(Debug, Clone)]
pub(crate) struct ParkedTimelineTurnMeasurement {
    pub(crate) turn_id: String,
    pub(crate) measured_height: f32,
    pub(crate) settled_geometry_fingerprint: u64,
}

/// Per-session interior-mutable wheel gesture bridge shared by the timeline
/// scroll listeners without mutating `VibexWorkbench` on repeated wheel events.
///
/// Calling `workbench.update()` from `.on_scroll(cx.listener(...))` on every
/// wheel event increments `EntityAccessLog::update_generation` outside draw,
/// which prevents `gpui-fast`'s `wheel::end_dispatch` from crediting scroll
/// notifications and invalidates every held row in the list's scroll layer.
/// Keeping gesture timestamps, discrete wheel smoothing, and mid-scroll height
/// parks in this lightweight cell restricts `VibexWorkbench` updates to once
/// at gesture start, near-top history prefetch crossings, and once after the
/// 160ms inertia-idle delay.
#[derive(Debug, Default)]
pub(crate) struct TimelineWheelBridge {
    pub(crate) last_wheel_at: Option<Instant>,
    pub(crate) scrolled_toward_bottom: bool,
    pub(crate) idle_task_active: bool,
    pub(crate) needs_gesture_start_sync: bool,
    pub(crate) can_prefetch_older: bool,
    pub(crate) reduced_motion: bool,
    pub(crate) padding_top_px: f32,
    pub(crate) host_view: Option<gpui::EntityId>,
    pub(crate) smoother: TimelineWheelSmoother,
    pub(crate) parked_measurements: BTreeMap<usize, ParkedTimelineTurnMeasurement>,
}

impl TimelineWheelBridge {
    pub(crate) fn is_scrolling(&self) -> bool {
        self.idle_task_active || self.smoother.is_active()
    }

    pub(crate) fn reset_gesture(&mut self) {
        self.idle_task_active = false;
        self.last_wheel_at = None;
        self.smoother.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_smoother_decays_reverses_instantly_and_conserves_distance() {
        let mut smoother = TimelineWheelSmoother::default();
        let t0 = Instant::now();
        smoother.push(60.0, 600.0);
        assert!(smoother.is_active());

        let mut total = 0.0_f32;
        let mut prev_step = f32::INFINITY;
        let mut frames = 0;
        let mut now = t0;
        while let Some(delta) = smoother.step(now, 1.0) {
            assert!(delta > 0.0);
            assert!(delta <= prev_step + 0.5);
            prev_step = delta;
            total += delta;
            frames += 1;
            now += Duration::from_millis(16);
            assert!(frames < 30, "discrete wheel glide must settle briskly");
        }
        assert!(
            frames >= 3,
            "60px wheel click should glide over multiple frames, got {frames}"
        );
        assert!(
            (total - 60.0).abs() < 0.01,
            "glide must conserve total distance (got {total})"
        );
        assert!(!smoother.is_active());

        // Opposite detent must discard remaining momentum immediately.
        smoother.push(120.0, 600.0);
        let first = smoother.step(now, 1.0).expect("upward step");
        assert!(first > 0.0);
        smoother.push(-60.0, 600.0);
        now += Duration::from_millis(16);
        let reversed = smoother.step(now, 1.0).expect("reversed downward step");
        assert!(
            reversed < 0.0,
            "direction reversal must move downward on the very next frame"
        );
    }

    #[test]
    fn bottom_fade_veil_bands_are_pixel_aligned_and_continuous() {
        let total: f32 = AGENT_TIMELINE_BOTTOM_FADE_BANDS
            .iter()
            .map(|(h, _, _)| *h)
            .sum();
        assert_eq!(total, 24.0);
        assert_eq!(AGENT_TIMELINE_BOTTOM_FADE_BANDS.first().unwrap().1, 0.0);
        assert_eq!(AGENT_TIMELINE_BOTTOM_FADE_BANDS.last().unwrap().2, 1.0);
        for (height, from_alpha, to_alpha) in AGENT_TIMELINE_BOTTOM_FADE_BANDS {
            assert_eq!(height % 4.0, 0.0);
            assert!(from_alpha < to_alpha);
        }
        for pair in AGENT_TIMELINE_BOTTOM_FADE_BANDS.windows(2) {
            assert_eq!(pair[0].2, pair[1].1);
        }
    }

    #[test]
    fn smooth_scroll_live_chase_decays_monotonically_and_lands() {
        let mut scroller = TimelineSmoothScroll::default();
        let t0 = Instant::now();
        let mut remaining = 60.0_f32;
        scroller.arm_live_chase();
        assert!(scroller.is_active());

        let mut prev_step = f32::INFINITY;
        let mut steps = 0;
        let mut now = t0;
        loop {
            now += Duration::from_millis(16);
            match scroller.step(remaining, 600.0, now, 1.0) {
                SmoothScrollStep::Advance(delta) => {
                    assert!(delta > 0.0 && delta <= remaining);
                    assert!(
                        delta <= prev_step + 0.01,
                        "exponential damping should decelerate: {prev_step} -> {delta}"
                    );
                    prev_step = delta;
                    remaining -= delta;
                    steps += 1;
                    assert!(steps < 40, "live chase should settle briskly");
                }
                SmoothScrollStep::LandAtBottom => {
                    assert!(remaining <= SMOOTH_SCROLL_SETTLE_EPSILON_PX);
                    assert!(!scroller.is_active());
                    break;
                }
                SmoothScrollStep::Idle => panic!("should land before going idle"),
            }
        }
        assert!(steps >= 4, "60px chase should glide over multiple frames");
    }

    #[test]
    fn smooth_scroll_clamps_huge_bursts_and_long_jumps() {
        let mut scroller = TimelineSmoothScroll::default();
        let t0 = Instant::now();

        // Huge live burst (> 1.1 * viewport): fast-forward leaving 0.65 * viewport.
        scroller.arm_live_chase();
        let step = scroller.step(1200.0, 500.0, t0, 1.0);
        assert_eq!(step, SmoothScrollStep::Advance(1200.0 - 500.0 * 0.65));

        // Long explicit jump (> 1.4 * viewport): pre-position leaving 1.1 * viewport.
        scroller.arm_jump_to_bottom(false);
        let step = scroller.step(2400.0, 500.0, t0, 1.0);
        assert_eq!(step, SmoothScrollStep::Advance(2400.0 - 500.0 * 1.10));

        // Immediate cancel yields Idle.
        scroller.cancel();
        assert_eq!(scroller.step(200.0, 500.0, t0, 1.0), SmoothScrollStep::Idle);
    }

    #[test]
    fn streaming_pacer_smooths_bursts_and_respects_utf8_and_markdown_boundaries() {
        let mut pacer = StreamingRevealPacer::default();
        let t0 = Instant::now();
        let text = "Hello **bold** and 中文流式输出与 `code` 内容。";

        // Initial small chunk starts pacing immediately.
        let first = pacer
            .resolve_source("row-1", text, true, true, t0)
            .expect("active streaming row should pace");
        assert!(!first.is_empty());
        assert!(first.len() < text.len());
        assert!(pacer.has_backlog());

        // Calling again within the 33ms tick preserves the exact Arc pointer.
        let same_tick = pacer
            .resolve_source("row-1", text, true, true, t0 + Duration::from_millis(10))
            .expect("still pacing");
        assert!(Arc::ptr_eq(&first, &same_tick));

        // Stepping at 33ms ticks drains smoothly to full text without breaking UTF-8.
        let mut now = t0;
        let mut latest = first;
        for _ in 0..20 {
            now += STREAMING_PACER_TICK_INTERVAL;
            let next = pacer
                .resolve_source("row-1", text, true, true, now)
                .expect("pacing");
            assert!(next.len() >= latest.len());
            assert!(text.starts_with(next.as_ref()));
            latest = next;
            if !pacer.has_backlog() {
                break;
            }
        }
        assert_eq!(latest.as_ref(), text);
        assert!(!pacer.has_backlog());

        // When streaming stops or smooth motion is disabled, pacer bypasses immediately.
        assert!(
            pacer
                .resolve_source("row-1", text, false, true, now)
                .is_none()
        );
        assert!(!pacer.has_backlog());
    }

    #[test]
    fn streaming_pacer_avoids_splitting_words_and_closed_inline_markdown() {
        let text = "Check **important** flag";
        // Cut right after "**" -> should extend through closing "**".
        let next = extend_past_inline_markdown_delimiter(text, 0, 8);
        assert_eq!(&text[..next], "Check **important**");

        // Mid-word cut inside "streaming" -> extends cleanly to word end.
        let word = "smooth streaming output";
        let cut = extend_to_ascii_word_end(word, 11); // "smooth stre"
        assert_eq!(&word[..cut], "smooth streaming");
    }

    #[test]
    fn streaming_pacer_seeds_long_existing_row_without_replay() {
        let mut pacer = StreamingRevealPacer::default();
        let t0 = Instant::now();
        let existing = "a".repeat(200);
        let displayed = pacer
            .resolve_source("existing-row", &existing, true, true, t0)
            .expect("returns seeded slice");
        assert_eq!(displayed.len(), existing.len());
        assert!(!pacer.has_backlog());
    }

    #[test]
    fn streaming_pacer_never_regresses_after_pause_or_fallback_display() {
        let mut pacer = StreamingRevealPacer::default();
        let t0 = Instant::now();
        let part1 = "Already visible text that must never disappear or replay.";
        let part2 =
            "Already visible text that must never disappear or replay. More arriving words.";

        // Simulate fallback display (e.g. unthrottled frame or frame-gate pause)
        // showing all of `part1`.
        pacer.note_displayed("row-1", part1.len());

        // Temporary pause (frame gate / focus loss) must NOT wipe high-water mark.
        pacer.pause();
        assert!(!pacer.has_backlog());

        // Resuming with `part2` must start at or past `part1.len()` — never back at 0.
        let resumed = pacer
            .resolve_source("row-1", part2, true, true, t0)
            .expect("resumed row paces only new tail");
        assert!(
            resumed.len() >= part1.len(),
            "already-displayed prefix must never shrink: {} < {}",
            resumed.len(),
            part1.len()
        );
        assert!(resumed.starts_with(part1));

        // Toggling smooth_enabled false -> true on a short row (<= 96 bytes)
        // must also keep the monotonic floor instead of rewinding to 0.
        assert!(
            pacer
                .resolve_source("row-1", part2, true, false, t0 + Duration::from_millis(16))
                .is_none()
        );
        let part3 = format!("{part2} End.");
        let after_recover = pacer
            .resolve_source("row-1", &part3, true, true, t0 + Duration::from_millis(50))
            .expect("paces only newly appended bytes");
        assert!(after_recover.len() >= part2.len());
        assert!(after_recover.starts_with(part2));

        // `sync_committed` exposes backlog ahead of lazy list prepaint.
        let part4 = format!("{part3} Trailing sentence arriving now.");
        pacer.sync_committed("row-1", part4.len());
        assert!(pacer.has_backlog());
    }

    #[test]
    fn live_row_entrance_never_clears_seen_ids_at_capacity() {
        let mut tracker = LiveRowEntranceTracker::default();
        let t0 = Instant::now();
        tracker.seed_existing((0..LIVE_ROW_SEEN_CAPACITY).map(|_| "seed"));
        tracker.seed_existing(["already-visible"].into_iter());
        for i in 0..LIVE_ROW_SEEN_CAPACITY {
            let id = format!("row-{i}");
            let _ = tracker.observe(&id, false, true, t0, 1.0);
        }
        // Existing seen row must remain seen and never flash back to opacity 0.08.
        assert_eq!(
            tracker.observe("already-visible", true, true, t0, 1.0),
            None
        );
        // Beyond capacity, new rows safely skip entrance instead of wiping seen_ids.
        assert_eq!(tracker.observe("overflow-row", true, true, t0, 1.0), None);
    }

    #[test]
    fn live_row_entrance_seeds_history_silently_and_animates_new_live_rows_once() {
        let mut tracker = LiveRowEntranceTracker::default();
        let t0 = Instant::now();
        tracker.seed_existing(["hist-1", "hist-2"].into_iter());

        // Seeded history never animates.
        assert_eq!(tracker.observe("hist-1", true, true, t0, 1.0), None);
        assert!(!tracker.prune_and_has_active(t0, 1.0));

        // Brand-new row in a live turn starts at progress 0.0 and finishes at 150ms.
        assert_eq!(tracker.observe("live-3", true, true, t0, 1.0), Some(0.0));
        let mid = tracker
            .observe("live-3", true, true, t0 + Duration::from_millis(60), 1.0)
            .expect("mid-flight entrance");
        assert!(mid > 0.0 && mid < 1.0);
        assert!(tracker.prune_and_has_active(t0 + Duration::from_millis(60), 1.0));

        assert_eq!(
            tracker.observe("live-3", true, true, t0 + LIVE_ROW_ENTRANCE_DURATION, 1.0),
            None
        );
        assert!(!tracker.prune_and_has_active(t0 + LIVE_ROW_ENTRANCE_DURATION, 1.0));

        // Finished turn rows or reduced motion never animate.
        assert_eq!(tracker.observe("settled-4", false, true, t0, 1.0), None);
        assert_eq!(tracker.observe("reduced-5", true, false, t0, 1.0), None);
    }
}
