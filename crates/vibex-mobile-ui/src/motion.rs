//! The app's motion preference.
//!
//! `nsh` reports the platform's reduce-motion setting for its own transitions;
//! the phone also keeps an app-level choice, as the GPUI client does, so the
//! app's own indicators can stop while the platform keeps its own behavior.
//! The value is on the drawing thread, like the language and type scale.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::*;

thread_local! {
    static REDUCE_MOTION: Cell<bool> = const { Cell::new(false) };
    static HAPTICS: Cell<bool> = const { Cell::new(true) };
}

/// Pacing tick interval for streaming Markdown prose on mobile (~55 Hz).
///
/// Flushes ordinary token deltas immediately while smoothing larger coalesced
/// network bursts over 1-2 short ticks without adding perceptible lag.
pub const STREAMING_PACER_TICK_MS: u64 = 18;

/// If a streaming row is first observed already longer than this many bytes
/// (session switch, cached resume, or virtual-list cell reuse), seed it at its
/// full length immediately instead of replaying already-seen prose.
const STREAMING_COLD_SEED_BYTES: usize = 96;

/// One-shot native compositor entrance duration for newly arriving live rows.
pub const LIVE_ROW_ENTRANCE_MS: f32 = 160.0;

/// Vertical rise distance (points) for newly arriving live rows.
pub const LIVE_ROW_ENTRANCE_OFFSET_PT: f32 = 6.0;

/// One-shot native compositor entrance duration for subpages and detail views.
pub const SUBPAGE_ENTRANCE_MS: f32 = 165.0;

/// Horizontal slide offset (points) for subpages and detail views.
pub const SUBPAGE_ENTRANCE_OFFSET_PT: f32 = 14.0;

/// One-shot native compositor entrance duration for the floating jump button.
pub const JUMP_BUTTON_REVEAL_MS: f32 = 150.0;

/// Vertical rise distance (points) for the floating jump button.
pub const JUMP_BUTTON_REVEAL_OFFSET_PT: f32 = 8.0;

/// Maximum number of unseen rows in a single snapshot that qualify for live
/// entrance animations; larger batches are treated as bulk sync/history loads.
const MAX_LIVE_ENTRANCE_BATCH: usize = 4;

/// Records whether the reader wants the device's feedback.
pub fn set_haptics(enabled: bool) {
    HAPTICS.with(|cell| cell.set(enabled));
}

/// The tick a page change or a copy gives the hand, when feedback is on.
pub fn tick() {
    if HAPTICS.with(Cell::get) {
        nsh_core::element::haptic(nsh_core::element::Haptic::Selection);
    }
}

/// Records the reader's choice.
pub fn set_reduce_motion(reduce: bool) {
    REDUCE_MOTION.with(|cell| cell.set(reduce));
}

/// Whether the app should skip its own motion.
pub fn reduce_motion() -> bool {
    REDUCE_MOTION.with(Cell::get)
}

/// Binds a one-shot native opacity + upward-rise entrance (`offset_pt -> 0`)
/// directly to `target`. Under Reduce Motion this is a no-op with zero
/// allocated `AnimatedValue`s.
pub fn bind_fade_rise(target: View, duration_ms: f32, offset_pt: f32) -> View {
    if reduce_motion() {
        return target;
    }
    let reveal = animated_value(0.0);
    let _ = reveal.timing(1.0, duration_ms, Easing::EaseOut);
    let rise = reveal.interpolate(&[0.0, 1.0], &[offset_pt, 0.0]);
    target.bind_opacity(&reveal).bind_translate_y(&rise)
}

/// Binds a one-shot native horizontal push-in + fade entrance (`+14pt -> 0`)
/// for mobile subpages and detail views (Settings drill-down, New Session,
/// File Viewer, Diff Viewer, auxiliary hubs). Zero layout cost on the GPU
/// compositor and skipped automatically under Reduce Motion.
pub fn bind_subpage_enter(target: View) -> View {
    if reduce_motion() {
        return target;
    }
    let reveal = animated_value(0.0);
    let _ = reveal.timing(1.0, SUBPAGE_ENTRANCE_MS, Easing::EaseOut);
    let slide = reveal.interpolate(&[0.0, 1.0], &[SUBPAGE_ENTRANCE_OFFSET_PT, 0.0]);
    target.bind_opacity(&reveal).bind_translate_x(&slide)
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut at = index.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn ceil_char_boundary(text: &str, index: usize) -> usize {
    let mut at = index.min(text.len());
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

fn is_ascii_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_trailing_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '。' | '，'
            | '、'
            | '！'
            | '？'
            | '：'
            | '；'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '.'
            | ','
            | '!'
            | '?'
            | ':'
            | ';'
            | ')'
            | ']'
    )
}

/// Computes the next UTF-8-safe byte boundary to reveal for streaming Markdown
/// prose, advancing adaptively based on backlog while avoiding mid-word splits
/// and dangling same-line inline Markdown delimiters (`` ` `` / `**`).
pub fn next_paced_boundary(text: &str, current_bytes: usize) -> usize {
    if current_bytes >= text.len() {
        return text.len();
    }
    let current = floor_char_boundary(text, current_bytes);
    let backlog = text.len() - current;
    if backlog <= 24 {
        return text.len();
    }

    let step = match backlog {
        25..=96 => backlog.div_ceil(2).max(20),
        _ => (backlog * 2).div_ceil(3),
    };
    let mut candidate = ceil_char_boundary(text, (current + step).min(text.len()));

    // Avoid splitting an ASCII word/identifier in half (bounded so long URLs or
    // hashes cannot stall pacing).
    let bytes = text.as_bytes();
    if candidate > current
        && candidate < text.len()
        && is_ascii_word_byte(bytes[candidate - 1])
        && is_ascii_word_byte(bytes[candidate])
    {
        let max_end = (candidate + 24).min(text.len());
        while candidate < max_end && is_ascii_word_byte(bytes[candidate]) {
            candidate += 1;
        }
        candidate = ceil_char_boundary(text, candidate);
    }

    // Attach immediately following closing punctuation so it never orphans onto
    // the next tick.
    if let Some(next_ch) = text[candidate..].chars().next()
        && is_trailing_punctuation(next_ch)
    {
        candidate += next_ch.len_utf8();
    }

    // Same-line inline Markdown delimiter lookahead (bounded to 48 bytes and
    // never crossing a newline) so `**bold**` and `` `code` `` don't briefly
    // flash unclosed syntax when the closing marker has already arrived.
    let line_start = text[..candidate].rfind('\n').map_or(0, |idx| idx + 1);
    let line_limit = text[candidate..]
        .find('\n')
        .map_or(text.len(), |rel| candidate + rel);
    let lookahead_end = floor_char_boundary(text, (candidate + 48).min(line_limit));
    let line_prefix = &text[line_start..candidate];
    let line_rest = &text[candidate..lookahead_end];

    let single_backticks = line_prefix.bytes().filter(|&b| b == b'`').count();
    let has_fence = line_prefix.contains("```");
    if !has_fence
        && single_backticks % 2 == 1
        && let Some(rel_close) = line_rest.find('`')
    {
        candidate = candidate + rel_close + 1;
    } else {
        let double_stars = line_prefix.matches("**").count();
        if double_stars % 2 == 1
            && let Some(rel_close) = line_rest.find("**")
        {
            candidate = candidate + rel_close + 2;
        }
    }

    candidate
        .max(ceil_char_boundary(text, current + 1))
        .min(text.len())
}

#[derive(Default)]
struct PacerState {
    row_id: String,
    shown: usize,
    head: [u8; 16],
    head_len: usize,
    tail: [u8; 16],
    tail_len: usize,
    running: bool,
    generation: u64,
}

impl PacerState {
    fn record_fingerprint(&mut self, text: &str, shown: usize) {
        let safe = floor_char_boundary(text, shown);
        self.shown = safe;
        let slice = &text.as_bytes()[..safe];
        self.head_len = slice.len().min(16);
        self.head[..self.head_len].copy_from_slice(&slice[..self.head_len]);
        self.tail_len = slice.len().min(16);
        let tail_start = slice.len().saturating_sub(self.tail_len);
        self.tail[..self.tail_len].copy_from_slice(&slice[tail_start..]);
    }

    fn prefix_matches(&self, text: &str) -> bool {
        if self.shown > text.len() || !text.is_char_boundary(self.shown) {
            return false;
        }
        let slice = &text.as_bytes()[..self.shown];
        let head_ok =
            slice.len() >= self.head_len && slice[..self.head_len] == self.head[..self.head_len];
        let tail_start = slice.len().saturating_sub(self.tail_len);
        let tail_ok = slice[tail_start..] == self.tail[..self.tail_len];
        head_ok && tail_ok
    }
}

/// Smoothly paces a streaming Markdown body at ~30 Hz without replaying
/// already-populated content or holding any idle timers.
///
/// Callers should keep copy/share/image/find logic bound to the original
/// unpaced `body` memo so every user action always operates on the complete
/// authoritative text received so far.
pub fn paced_streaming_body(
    row_id: Memo<String>,
    body: Memo<String>,
    streaming: Memo<bool>,
) -> Memo<String> {
    let component_owner = Owner::current();
    let shown = signal(0usize);
    let state = Rc::new(RefCell::new(PacerState::default()));

    {
        let state = state.clone();
        effect(move || {
            let id = row_id.get();
            let is_streaming = streaming.get();
            let reduced = reduce_motion();

            let start_generation = body.with(|text| {
                let mut pacer = state.borrow_mut();

                if !is_streaming || reduced || text.is_empty() {
                    pacer.generation = pacer.generation.wrapping_add(1);
                    pacer.running = false;
                    pacer.row_id = id;
                    pacer.record_fingerprint(text, text.len());
                    shown.set(text.len());
                    return None;
                }

                let same_row = pacer.row_id == id;
                if !same_row {
                    pacer.generation = pacer.generation.wrapping_add(1);
                    pacer.running = false;
                    pacer.row_id = id;
                    if text.len() > STREAMING_COLD_SEED_BYTES {
                        pacer.record_fingerprint(text, text.len());
                        shown.set(text.len());
                        return None;
                    }
                    let first = next_paced_boundary(text, 0);
                    pacer.record_fingerprint(text, first);
                    shown.set(first);
                    if first < text.len() {
                        pacer.running = true;
                        return Some(pacer.generation);
                    }
                    return None;
                }

                if !pacer.prefix_matches(text) {
                    pacer.generation = pacer.generation.wrapping_add(1);
                    pacer.running = false;
                    pacer.record_fingerprint(text, text.len());
                    shown.set(text.len());
                    return None;
                }

                if pacer.shown >= text.len() {
                    return None;
                }

                if pacer.running {
                    // Let the active 33 ms loop pick up the new bytes on its
                    // next wake so bursts never starve or churn timers.
                    return None;
                }

                if pacer.shown == 0 && text.len() > STREAMING_COLD_SEED_BYTES {
                    pacer.record_fingerprint(text, text.len());
                    shown.set(text.len());
                    return None;
                }

                let next = next_paced_boundary(text, pacer.shown);
                pacer.record_fingerprint(text, next);
                shown.set(next);
                if next < text.len() {
                    pacer.generation = pacer.generation.wrapping_add(1);
                    pacer.running = true;
                    return Some(pacer.generation);
                }
                None
            });

            if let Some(generation) = start_generation {
                let state = state.clone();
                component_owner.run(|| {
                    drop(spawn(async move {
                        loop {
                            timer(Duration::from_millis(STREAMING_PACER_TICK_MS)).await;
                            let keep_going = body.with_untracked(|text| {
                                let mut pacer = state.borrow_mut();
                                if pacer.generation != generation {
                                    return false;
                                }
                                if !streaming.get_untracked() || reduce_motion() {
                                    pacer.running = false;
                                    pacer.record_fingerprint(text, text.len());
                                    shown.set(text.len());
                                    return false;
                                }
                                if !pacer.prefix_matches(text) {
                                    pacer.running = false;
                                    pacer.record_fingerprint(text, text.len());
                                    shown.set(text.len());
                                    return false;
                                }
                                if pacer.shown >= text.len() {
                                    pacer.running = false;
                                    return false;
                                }
                                let next = next_paced_boundary(text, pacer.shown);
                                pacer.record_fingerprint(text, next);
                                shown.set(next);
                                if next >= text.len() {
                                    pacer.running = false;
                                    false
                                } else {
                                    true
                                }
                            });
                            if !keep_going {
                                break;
                            }
                        }
                    }));
                });
            }
        });
    }

    computed(move || {
        if !streaming.get() || reduce_motion() {
            return body.get();
        }
        let limit = shown.get();
        body.with(|text| {
            if limit >= text.len() {
                text.clone()
            } else {
                let safe = floor_char_boundary(text, limit);
                text[..safe].to_owned()
            }
        })
    })
}

/// Minimal snapshot descriptor passed to [`LiveRowEntranceTracker`].
pub struct ObservedRow<'a> {
    pub key: &'a str,
    pub turn_id: &'a str,
    pub is_agent: bool,
    pub streaming: bool,
    pub is_generating: bool,
}

#[derive(Default)]
struct LiveRowEntranceState {
    session_id: Option<String>,
    seeded: bool,
    seen_keys: HashSet<String>,
    pending_entrances: HashSet<String>,
    prev_streaming_agent_turns: HashSet<String>,
}

/// Session-scoped tracker that decides which newly arriving transcript rows
/// deserve a one-shot native entrance animation.
///
/// Guarantees:
/// - Initial session open, session switches, older-history prepends, bulk sync
///   catches (`> 4` unseen rows), virtual-list cell recycles, and streaming-to-
///   final Agent message handoffs never replay entrance animations.
/// - Under Reduce Motion, every entrance request returns `false`.
#[derive(Clone, Default)]
pub struct LiveRowEntranceTracker {
    inner: Rc<RefCell<LiveRowEntranceState>>,
}

impl LiveRowEntranceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Observes the visible row keys in display order before the virtual list
    /// mounts any newly added rows.
    pub fn observe_snapshot(&self, session_id: Option<&str>, rows: &[ObservedRow<'_>]) {
        let mut state = self.inner.borrow_mut();

        if state.session_id.as_deref() != session_id {
            state.session_id = session_id.map(str::to_owned);
            state.seeded = false;
            state.seen_keys.clear();
            state.pending_entrances.clear();
            state.prev_streaming_agent_turns.clear();
        }

        let next_streaming_agent_turns: HashSet<String> = rows
            .iter()
            .filter(|row| row.is_agent && row.streaming)
            .map(|row| row.turn_id.to_owned())
            .collect();

        if rows.is_empty() {
            state.pending_entrances.clear();
            state.prev_streaming_agent_turns = next_streaming_agent_turns;
            return;
        }

        if !state.seeded {
            for row in rows {
                state.seen_keys.insert(row.key.to_owned());
            }
            state.seeded = true;
            state.pending_entrances.clear();
            state.prev_streaming_agent_turns = next_streaming_agent_turns;
            return;
        }

        let mut first_seen_pos = None;
        let mut last_seen_pos = None;
        let mut unseen_indices = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            if state.seen_keys.contains(row.key) {
                if first_seen_pos.is_none() {
                    first_seen_pos = Some(idx);
                }
                last_seen_pos = Some(idx);
            } else {
                unseen_indices.push(idx);
            }
        }

        let newest_turn_id = rows.last().map(|row| row.turn_id);
        let allow_batch = !reduce_motion()
            && !unseen_indices.is_empty()
            && unseen_indices.len() <= MAX_LIVE_ENTRANCE_BATCH
            && (first_seen_pos.is_some()
                || (unseen_indices.len() <= 2 && state.seen_keys.len() <= MAX_LIVE_ENTRANCE_BATCH));

        if allow_batch {
            for idx in unseen_indices {
                let row = &rows[idx];
                // Never animate rows prepended above existing history.
                if first_seen_pos.is_some_and(|first| idx < first) {
                    continue;
                }
                // Only animate live rows at the tail or inside the active last
                // turn (including rows inserted directly before the trailing
                // Generating status row).
                let at_tail = last_seen_pos.is_none_or(|last| idx > last);
                let in_newest_turn =
                    newest_turn_id.is_some_and(|turn| !turn.is_empty() && row.turn_id == turn);
                let only_generating_after = rows[idx + 1..]
                    .iter()
                    .all(|after| after.is_generating || !state.seen_keys.contains(after.key));
                if !(at_tail || in_newest_turn || only_generating_after) {
                    continue;
                }
                // Skip streaming-to-final Agent handoff (e.g. `bot-stream` ->
                // `bot-msg`) so settled text never flashes out and back in.
                let is_stream_to_final_handoff = row.is_agent
                    && !row.streaming
                    && state.prev_streaming_agent_turns.contains(row.turn_id);
                if is_stream_to_final_handoff {
                    continue;
                }
                state.pending_entrances.insert(row.key.to_owned());
            }
        }

        for row in rows {
            state.seen_keys.insert(row.key.to_owned());
        }
        let present_keys: HashSet<&str> = rows.iter().map(|row| row.key).collect();
        state
            .pending_entrances
            .retain(|key| present_keys.contains(key.as_str()));
        state.prev_streaming_agent_turns = next_streaming_agent_turns;
    }

    /// Consumes a pending one-shot entrance permission for `key`.
    pub fn take_entrance(&self, key: &str) -> bool {
        let mut state = self.inner.borrow_mut();
        let had = state.pending_entrances.remove(key);
        had && !reduce_motion()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::button;
    use nsh_core::element::Root;

    fn row<'a>(
        key: &'a str,
        turn_id: &'a str,
        is_agent: bool,
        streaming: bool,
        is_generating: bool,
    ) -> ObservedRow<'a> {
        ObservedRow {
            key,
            turn_id,
            is_agent,
            streaming,
            is_generating,
        }
    }

    #[test]
    fn next_paced_boundary_flushes_small_backlogs_and_respects_utf8_and_words() {
        assert_eq!(next_paced_boundary("", 0), 0);
        assert_eq!(next_paced_boundary("Hello world", 0), "Hello world".len());

        // Never splits an ASCII word in the middle.
        let english = "Implementing smooth streaming animations for mobile sessions right now.";
        let step1 = next_paced_boundary(english, 0);
        assert!(step1 > 0 && step1 < english.len());
        assert!(english.is_char_boundary(step1));
        let prefix = &english[..step1];
        assert!(
            prefix.ends_with(' ')
                || !english.as_bytes()[step1..]
                    .first()
                    .is_some_and(|&b| is_ascii_word_byte(b)),
            "should not split inside an ASCII word: prefix={prefix:?}"
        );

        // Handles CJK cleanly and attaches trailing punctuation without panic.
        let cjk = "移动端流式输出效果优化完成，触底跟随滚动现在更加平滑自然。";
        let mut at = 0;
        let mut steps = 0;
        while at < cjk.len() {
            let next = next_paced_boundary(cjk, at);
            assert!(next > at);
            assert!(cjk.is_char_boundary(next));
            at = next;
            steps += 1;
            assert!(steps < 32, "pacer must converge quickly");
        }
        assert_eq!(at, cjk.len());
        assert!(
            steps >= 2,
            "medium CJK burst should reveal over multiple ticks"
        );
    }

    #[test]
    fn next_paced_boundary_closes_same_line_markdown_delimiters() {
        let md_bold = "Check the **smooth_streaming** behavior on mobile devices today.";
        let step = next_paced_boundary(md_bold, 0);
        let revealed = &md_bold[..step];
        assert_eq!(
            revealed.matches("**").count() % 2,
            0,
            "should avoid leaving an unclosed ** on the same line: {revealed:?}"
        );

        let md_code = "Call `follow_end_animated` inside the mobile transcript list view.";
        let step = next_paced_boundary(md_code, 0);
        let revealed = &md_code[..step];
        assert_eq!(
            revealed.bytes().filter(|&b| b == b'`').count() % 2,
            0,
            "should avoid leaving an unclosed backtick on the same line: {revealed:?}"
        );
    }

    #[test]
    fn live_row_entrance_tracker_seeds_initial_and_history_and_dedupes_recycles() {
        let prev_reduce = reduce_motion();
        set_reduce_motion(false);
        let tracker = LiveRowEntranceTracker::new();

        // Initial session open seeds silently.
        tracker.observe_snapshot(
            Some("s1"),
            &[
                row("u1", "t1", false, false, false),
                row("a1", "t1", true, false, false),
            ],
        );
        assert!(!tracker.take_entrance("u1"));
        assert!(!tracker.take_entrance("a1"));

        // Appending a new live turn animates once and never replays on recycle.
        tracker.observe_snapshot(
            Some("s1"),
            &[
                row("u1", "t1", false, false, false),
                row("a1", "t1", true, false, false),
                row("u2", "t2", false, false, false),
                row("gen2", "t2", false, true, true),
            ],
        );
        assert!(tracker.take_entrance("u2"));
        assert!(tracker.take_entrance("gen2"));
        assert!(!tracker.take_entrance("u2"), "must not replay after take");

        // Inserting a tool/agent row right before the trailing Generating row animates.
        tracker.observe_snapshot(
            Some("s1"),
            &[
                row("u1", "t1", false, false, false),
                row("a1", "t1", true, false, false),
                row("u2", "t2", false, false, false),
                row("a2-stream", "t2", true, true, false),
                row("gen2", "t2", false, true, true),
            ],
        );
        assert!(tracker.take_entrance("a2-stream"));

        // Streaming-to-final Agent handoff on the same turn does not flash.
        tracker.observe_snapshot(
            Some("s1"),
            &[
                row("u1", "t1", false, false, false),
                row("a1", "t1", true, false, false),
                row("u2", "t2", false, false, false),
                row("a2-final", "t2", true, false, false),
            ],
        );
        assert!(!tracker.take_entrance("a2-final"));

        // Prepending older history rows at the top never animates.
        tracker.observe_snapshot(
            Some("s1"),
            &[
                row("old1", "t0", false, false, false),
                row("old2", "t0", true, false, false),
                row("u1", "t1", false, false, false),
                row("a1", "t1", true, false, false),
                row("u2", "t2", false, false, false),
                row("a2-final", "t2", true, false, false),
            ],
        );
        assert!(!tracker.take_entrance("old1"));
        assert!(!tracker.take_entrance("old2"));

        // Bulk sync (> 4 unseen rows) never animates.
        tracker.observe_snapshot(
            Some("s1"),
            &[
                row("old1", "t0", false, false, false),
                row("old2", "t0", true, false, false),
                row("u1", "t1", false, false, false),
                row("a1", "t1", true, false, false),
                row("u2", "t2", false, false, false),
                row("a2-final", "t2", true, false, false),
                row("b1", "t3", false, false, false),
                row("b2", "t3", true, false, false),
                row("b3", "t4", false, false, false),
                row("b4", "t4", true, false, false),
                row("b5", "t5", true, false, false),
            ],
        );
        assert!(!tracker.take_entrance("b5"));

        // Session switch resets and seeds silently.
        tracker.observe_snapshot(Some("s2"), &[row("s2-u1", "t1", false, false, false)]);
        assert!(!tracker.take_entrance("s2-u1"));

        // Reduce motion disables entrances completely.
        set_reduce_motion(true);
        tracker.observe_snapshot(
            Some("s2"),
            &[
                row("s2-u1", "t1", false, false, false),
                row("s2-a1", "t1", true, true, false),
            ],
        );
        assert!(!tracker.take_entrance("s2-a1"));

        set_reduce_motion(prev_reduce);
    }

    #[component]
    fn PacedBodyHarness() -> impl IntoElement {
        let row_id = signal(String::from("row-live"));
        let body = signal(String::new());
        let streaming = signal(true);

        let row_id_memo = computed(move || row_id.get());
        let body_memo = computed(move || body.get());
        let streaming_memo = computed(move || streaming.get());
        let paced = paced_streaming_body(row_id_memo, body_memo, streaming_memo);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("paced={}", paced.get())))
            .child(
                button()
                    .accessibility_label("Burst")
                    .h(px(32.0))
                    .child(text("Burst"))
                    .on_press(move || {
                        body.set(
                            "Streaming smooth prose across mobile sessions keeps every line easy to read."
                                .to_owned(),
                        );
                    }),
            )
            .child(
                button()
                    .accessibility_label("ColdSeed")
                    .h(px(32.0))
                    .child(text("ColdSeed"))
                    .on_press(move || {
                        row_id.set(String::from("row-cached"));
                        body.set("A".repeat(140));
                    }),
            )
            .child(
                button()
                    .accessibility_label("Finish")
                    .h(px(32.0))
                    .child(text("Finish"))
                    .on_press(move || {
                        body.set(
                            "Final completed prose that must appear synchronously without any delay."
                                .to_owned(),
                        );
                        streaming.set(false);
                    }),
            )
    }

    #[test]
    fn paced_streaming_body_converges_and_cold_seeds_and_snaps_on_completion() {
        let prev_reduce = reduce_motion();
        set_reduce_motion(false);

        let config = nsh_engine::EngineConfig::new(Root::of::<PacedBodyHarness>());
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("paced=").unwrap();

        // Trigger a 76-byte burst: should converge smoothly to the full string.
        app.press("role:button[Burst]").unwrap();
        app.wait_for(
            "paced=Streaming smooth prose across mobile sessions keeps every line easy to read.",
        )
        .unwrap();

        // Switching to an already-long streaming row (> 96 bytes) cold-seeds immediately.
        app.press("role:button[ColdSeed]").unwrap();
        let expected_cold = format!("paced={}", "A".repeat(140));
        app.wait_for(expected_cold.as_str()).unwrap();

        // Finishing streaming snaps immediately to the final body.
        app.press("role:button[Finish]").unwrap();
        app.wait_for(
            "paced=Final completed prose that must appear synchronously without any delay.",
        )
        .unwrap();

        set_reduce_motion(prev_reduce);
    }
}
