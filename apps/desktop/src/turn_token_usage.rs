//! Per-turn and live-running token usage projection and desktop UI rendering.
//!
//! Binds persisted per-turn usage facts (`AgentSessionTurnTokenUsage`) to
//! projected conversation turns (`TimelineConversationTurn`), resolves live
//! token counters for an actively running turn (combining authoritative step
//! usage, context-window growth, and in-flight streamed output estimates), and
//! renders the completed-turn bottom usage trigger and breakdown popover.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement, SharedString, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use vibex_core::{AgentSessionTurnTokenUsage, AgentTokenUsage, AgentUsageCounterScope};
use vibex_desktop_model::TimelineConversationTurn;

use crate::locale::{self, ResolvedLocale};
use crate::typography::tabular_numerals;

fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}m", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn token_usage_percent(fraction: f32) -> u32 {
    (fraction.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// Snapshot of turn-local generation counters passed from the workbench into
/// [`resolve_live_turn_token_display`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LiveTurnGenerationInputs {
    pub input_token_baseline: Option<u64>,
    pub output_token_baseline: Option<u64>,
    pub total_token_baseline: Option<u64>,
    pub context_used_baseline: Option<u64>,
    pub estimated_output_chars: Option<usize>,
    pub in_flight_estimated_output_tokens: u64,
}

/// Time tolerance when matching legacy or continuation usage facts without a
/// `user_message_timeline_item_id` against a turn's start/end span.
const TURN_TIME_MATCH_LEAD_MS: i64 = 5_000;
const TURN_TIME_MATCH_TAIL_MS: i64 = 30_000;

/// Aggregated per-turn token usage bound to one [`TimelineConversationTurn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedTurnTokenUsage {
    /// Uncached input tokens (exclusive of cache read and cache write).
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    /// Context-window occupancy delta (`used - prev_used`) used when an adapter
    /// only emitted `usage_update { used, size }` without per-turn counters.
    pub context_delta_tokens: Option<u64>,
    pub context_window_used_tokens: Option<u64>,
    pub context_window_size_tokens: Option<u64>,
    pub api_requests: Option<u64>,
    pub model_id: Option<String>,
    pub counter_scope: AgentUsageCounterScope,
}

impl ResolvedTurnTokenUsage {
    pub(crate) fn visible_output_tokens(&self) -> u64 {
        crate::usage::visible_output_tokens_without_thought_double_count(
            self.input_tokens.unwrap_or(0),
            self.cached_read_tokens.unwrap_or(0),
            self.cached_write_tokens.unwrap_or(0),
            self.output_tokens.unwrap_or(0),
            self.thought_tokens.unwrap_or(0),
            self.total_tokens,
        )
    }

    pub(crate) fn effective_total_tokens(&self) -> Option<u64> {
        let visible_output = self.visible_output_tokens();
        let thought = self.thought_tokens.unwrap_or(0);
        let parts = self
            .input_tokens
            .unwrap_or(0)
            .saturating_add(self.cached_read_tokens.unwrap_or(0))
            .saturating_add(self.cached_write_tokens.unwrap_or(0))
            .saturating_add(visible_output)
            .saturating_add(thought);
        let combined = self.total_tokens.unwrap_or(0).max(parts);
        (combined > 0).then_some(combined)
    }

    pub(crate) fn display_total_tokens(&self) -> Option<u64> {
        self.effective_total_tokens()
            .or(self.context_delta_tokens.filter(|&v| v > 0))
            .or(self.context_window_used_tokens.filter(|&v| v > 0))
    }

    pub(crate) fn is_context_only(&self) -> bool {
        self.effective_total_tokens().is_none()
    }

    pub(crate) fn cache_hit_fraction(&self) -> Option<f32> {
        let cached = self.cached_read_tokens?;
        let uncached = self.input_tokens.unwrap_or(0);
        let denom = uncached.saturating_add(cached);
        if denom == 0 {
            return None;
        }
        Some(((cached as f64 / denom as f64).clamp(0.0, 1.0)) as f32)
    }

    pub(crate) fn has_displayable_usage(&self) -> bool {
        self.display_total_tokens().is_some()
    }
}

/// Live token metrics projected for the currently running turn's status bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LiveTurnTokenDisplay {
    /// Total input tokens processed so far in this turn (uncached + cache read + cache write).
    pub input_tokens: Option<u64>,
    /// Uncached input tokens so far in this turn (for detailed tooltip).
    pub uncached_input_tokens: Option<u64>,
    /// Output tokens so far in this turn (authoritative + live in-flight delta, or estimate).
    pub output_tokens: Option<u64>,
    /// Whether `output_tokens` is purely estimated from streamed text/thoughts.
    pub output_is_estimated: bool,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
    /// Prompt cache hit percentage (`0..=100`).
    pub cache_rate_pct: Option<u32>,
    /// Turn total shown when an adapter reports request totals or context growth without a split.
    pub total_only_tokens: Option<u64>,
    pub total_is_context_delta: bool,
    pub total_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
    pub context_window: Option<(u64, Option<u64>)>,
}

impl LiveTurnTokenDisplay {
    pub(crate) fn has_any_metric(&self) -> bool {
        self.input_tokens.is_some()
            || self.output_tokens.is_some()
            || self.total_only_tokens.is_some()
            || self.cache_rate_pct.is_some()
    }
}

fn add_opt_u64(target: &mut Option<u64>, incoming: Option<u64>) {
    if let Some(value) = incoming {
        *target = Some(target.unwrap_or(0).saturating_add(value));
    }
}

/// Binds chronologically ordered per-turn usage facts to rendered conversation turns.
pub(crate) fn build_turn_token_usage_map(
    turns: &[Rc<TimelineConversationTurn>],
    records: &[AgentSessionTurnTokenUsage],
) -> HashMap<String, ResolvedTurnTokenUsage> {
    if turns.is_empty() || records.is_empty() {
        return HashMap::new();
    }

    let mut user_item_to_turn_index: HashMap<&str, usize> = HashMap::new();
    for (idx, turn) in turns.iter().enumerate() {
        if let Some(user_row) = turn.user_row.as_ref() {
            for item_id in &user_row.item_ids {
                user_item_to_turn_index.insert(item_id.as_str(), idx);
            }
        }
        if let Some(raw_id) = turn.id.strip_prefix("turn:")
            && !raw_id.starts_with("pending:")
        {
            user_item_to_turn_index.entry(raw_id).or_insert(idx);
        }
    }

    // Track each record's preceding context window occupancy so context-only
    // adapters can compute per-turn growth.
    let mut prev_context_used_by_record: Vec<Option<u64>> = Vec::with_capacity(records.len());
    let mut running_prev_context: Option<u64> = Some(0);
    for record in records {
        prev_context_used_by_record.push(running_prev_context);
        if let Some(used) = record.context_window_used_tokens {
            running_prev_context = Some(used);
        }
    }

    let mut grouped: HashMap<usize, Vec<usize>> = HashMap::new();
    for (record_idx, record) in records.iter().enumerate() {
        let matched_turn = record
            .user_message_timeline_item_id
            .as_ref()
            .and_then(|item_id| user_item_to_turn_index.get(item_id.as_str()).copied())
            .or_else(|| match_turn_by_dispatch_time(turns, record.dispatched_at_ms));
        if let Some(turn_idx) = matched_turn {
            grouped.entry(turn_idx).or_default().push(record_idx);
        }
    }

    let mut resolved = HashMap::with_capacity(grouped.len());
    for (turn_idx, record_indices) in grouped {
        let Some(turn) = turns.get(turn_idx) else {
            continue;
        };
        let mut agg = ResolvedTurnTokenUsage {
            input_tokens: None,
            output_tokens: None,
            thought_tokens: None,
            cached_read_tokens: None,
            cached_write_tokens: None,
            total_tokens: None,
            context_delta_tokens: None,
            context_window_used_tokens: None,
            context_window_size_tokens: None,
            api_requests: None,
            model_id: None,
            counter_scope: AgentUsageCounterScope::Session,
        };
        let mut first_prev_context: Option<u64> = None;
        for (pos, &record_idx) in record_indices.iter().enumerate() {
            let record = &records[record_idx];
            if pos == 0 {
                first_prev_context = prev_context_used_by_record[record_idx];
            }
            add_opt_u64(&mut agg.input_tokens, record.input_tokens);
            add_opt_u64(&mut agg.output_tokens, record.output_tokens);
            add_opt_u64(&mut agg.thought_tokens, record.thought_tokens);
            add_opt_u64(&mut agg.cached_read_tokens, record.cached_read_tokens);
            add_opt_u64(&mut agg.cached_write_tokens, record.cached_write_tokens);
            add_opt_u64(&mut agg.total_tokens, record.total_tokens);
            add_opt_u64(&mut agg.api_requests, record.api_requests);
            if record.context_window_used_tokens.is_some() {
                agg.context_window_used_tokens = record.context_window_used_tokens;
            }
            if record.context_window_size_tokens.is_some() {
                agg.context_window_size_tokens = record.context_window_size_tokens;
            }
            if record.model_id.is_some() {
                agg.model_id = record.model_id.clone();
            }
            agg.counter_scope = record.counter_scope;
        }
        if agg.effective_total_tokens().is_none()
            && let (Some(used), Some(prev)) = (agg.context_window_used_tokens, first_prev_context)
            && used > prev
        {
            agg.context_delta_tokens = Some(used - prev);
        }
        if agg.has_displayable_usage() {
            resolved.insert(turn.id.clone(), agg);
        }
    }
    resolved
}

fn match_turn_by_dispatch_time(
    turns: &[Rc<TimelineConversationTurn>],
    dispatched_at_ms: i64,
) -> Option<usize> {
    if dispatched_at_ms <= 0 {
        return None;
    }
    let mut candidate: Option<usize> = None;
    for (idx, turn) in turns.iter().enumerate() {
        if turn.started_at_ms <= 0 {
            continue;
        }
        let next_start = turns
            .get(idx + 1)
            .map(|next| next.started_at_ms)
            .filter(|&ts| ts > turn.started_at_ms);
        let after_start =
            dispatched_at_ms >= turn.started_at_ms.saturating_sub(TURN_TIME_MATCH_LEAD_MS);
        let before_next = next_start.is_none_or(|next_ts| dispatched_at_ms < next_ts);
        if after_start && before_next {
            let within_tail = match (next_start, turn.ended_at_ms) {
                (Some(_), _) => true,
                (None, Some(ended)) => {
                    dispatched_at_ms <= ended.saturating_add(TURN_TIME_MATCH_TAIL_MS)
                }
                (None, None) => true,
            };
            if within_tail {
                candidate = Some(idx);
            }
        }
    }
    candidate
}

/// Projects the currently running turn's live token usage for the status bar
/// above the composer.
pub(crate) fn resolve_live_turn_token_display(
    usage: Option<&AgentTokenUsage>,
    stats: Option<LiveTurnGenerationInputs>,
) -> LiveTurnTokenDisplay {
    let estimated_total_output = stats
        .and_then(|s| s.estimated_output_chars)
        .filter(|&chars| chars > 0)
        .map(|chars| (chars as u64).saturating_add(3) / 4);
    let in_flight_output_delta = stats
        .map(|s| s.in_flight_estimated_output_tokens)
        .unwrap_or(0);

    let (
        raw_input,
        cached_read,
        cached_write,
        reported_output,
        thought,
        reported_total,
        context_delta,
        context_window,
    ) = if let Some(active) = usage.and_then(|u| u.active_turn.as_deref()) {
        let context_used = active
            .context_used_tokens
            .or_else(|| usage.and_then(|u| u.context_window_used_tokens));
        let context_size = active
            .context_size_tokens
            .or_else(|| usage.and_then(|u| u.context_window_size_tokens));
        let context_delta = active.context_delta_tokens().or_else(|| {
            if active.context_start_used_tokens.is_some() && active.context_used_tokens.is_some() {
                return None;
            }
            let start = stats.and_then(|s| s.context_used_baseline)?;
            let used = context_used?;
            used.checked_sub(start).filter(|&delta| delta > 0)
        });
        (
            active.input_tokens,
            active.cached_read_tokens,
            active.cached_write_tokens,
            active.output_tokens,
            active.thought_tokens,
            active.total_tokens,
            context_delta,
            context_used.map(|used| (used, context_size)),
        )
    } else if let Some(u) = usage {
        // Fallback for authorities that do not populate `active_turn`: only
        // report counters that moved past the turn-start baseline so a new
        // turn never displays the previous turn's frozen numbers.
        let delta_or_fresh = |current: Option<u64>, baseline: Option<u64>| match (current, baseline)
        {
            (Some(curr), Some(base)) if curr > base => Some(curr - base),
            (Some(_), Some(_)) => None,
            (Some(curr), None) if curr > 0 => Some(curr),
            _ => None,
        };
        let input = delta_or_fresh(u.input_tokens, stats.and_then(|s| s.input_token_baseline));
        let output = delta_or_fresh(u.output_tokens, stats.and_then(|s| s.output_token_baseline));
        let total = delta_or_fresh(u.total_tokens, stats.and_then(|s| s.total_token_baseline));
        let context_delta = delta_or_fresh(
            u.context_window_used_tokens,
            stats.and_then(|s| s.context_used_baseline),
        );
        let cache_read = (input.is_some() || output.is_some())
            .then_some(u.cached_read_tokens)
            .flatten();
        let cache_write = (input.is_some() || output.is_some())
            .then_some(u.cached_write_tokens)
            .flatten();
        let thought = output.and(u.thought_tokens);
        (
            input,
            cache_read,
            cache_write,
            output,
            thought,
            total,
            context_delta,
            u.context_window_used_tokens
                .map(|used| (used, u.context_window_size_tokens)),
        )
    } else {
        (None, None, None, None, None, None, None, None)
    };

    let uncached_input = raw_input.map(|raw| {
        crate::usage::uncached_input_tokens_without_cache_double_count(
            raw,
            cached_read.unwrap_or(0),
            cached_write.unwrap_or(0),
            reported_output.unwrap_or(0),
            reported_total,
        )
    });
    let total_input = if uncached_input.is_some() || cached_read.is_some() || cached_write.is_some()
    {
        let sum = uncached_input
            .unwrap_or(0)
            .saturating_add(cached_read.unwrap_or(0))
            .saturating_add(cached_write.unwrap_or(0));
        (sum > 0 || uncached_input.is_some()).then_some(sum)
    } else {
        None
    };

    let cache_rate_pct = cached_read.and_then(|cached| {
        let denom = uncached_input.unwrap_or(0).saturating_add(cached);
        (denom > 0)
            .then(|| token_usage_percent(((cached as f64 / denom as f64).clamp(0.0, 1.0)) as f32))
    });

    let (output_tokens, output_is_estimated) = match reported_output {
        Some(reported) if reported > 0 || total_input.is_some() => {
            (Some(reported.saturating_add(in_flight_output_delta)), false)
        }
        _ => match estimated_total_output {
            Some(est) => (Some(est), true),
            None => (None, false),
        },
    };

    let (total_only_tokens, total_is_context_delta) = if total_input.is_some() {
        (None, false)
    } else if let Some(total) = reported_total.filter(|&t| t > 0) {
        (Some(total.saturating_add(in_flight_output_delta)), false)
    } else if let Some(delta) = context_delta.filter(|&d| d > 0) {
        (Some(delta.saturating_add(in_flight_output_delta)), true)
    } else {
        (None, false)
    };

    let total_tokens = reported_total
        .map(|t| t.saturating_add(in_flight_output_delta))
        .or_else(|| {
            let parts = total_input
                .unwrap_or(0)
                .saturating_add(output_tokens.unwrap_or(0));
            (parts > 0).then_some(parts)
        })
        .or(total_only_tokens);

    LiveTurnTokenDisplay {
        input_tokens: total_input,
        uncached_input_tokens: uncached_input,
        output_tokens,
        output_is_estimated,
        cached_read_tokens: cached_read,
        cached_write_tokens: cached_write,
        cache_rate_pct,
        total_only_tokens,
        total_is_context_delta,
        total_tokens,
        thought_tokens: thought,
        context_window,
    }
}

/// Formats an integer with ASCII thousands separators (`121,600`).
pub(crate) fn format_exact_count(value: u64) -> String {
    let digits = value.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn format_tokens_short(tokens: u64) -> String {
    if tokens == 1 {
        "1 token".to_string()
    } else {
        format!("{} tokens", format_compact_tokens(tokens))
    }
}

/// Tooltip text summarizing the running turn's live token usage.
pub(crate) fn format_live_turn_token_tooltip(
    display: &LiveTurnTokenDisplay,
    locale: ResolvedLocale,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(total) = display.total_tokens {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Turn total", "本轮总计", "本輪總計"),
            format_exact_count(total)
        ));
    }
    if let Some(uncached) = display.uncached_input_tokens {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Input", "新输入", "新輸入"),
            format_compact_tokens(uncached)
        ));
    }
    if let Some(cached) = display.cached_read_tokens.filter(|&v| v > 0) {
        let rate_suffix = display
            .cache_rate_pct
            .map(|r| format!(" ({r}%)"))
            .unwrap_or_default();
        parts.push(format!(
            "{} {}{rate_suffix}",
            locale::text_for(locale, "Cache read", "缓存读取", "快取讀取"),
            format_compact_tokens(cached)
        ));
    }
    if let Some(cached_write) = display.cached_write_tokens.filter(|&v| v > 0) {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Cache write", "缓存写入", "快取寫入"),
            format_compact_tokens(cached_write)
        ));
    }
    if let Some(out) = display.output_tokens {
        let prefix = if display.output_is_estimated { "~" } else { "" };
        parts.push(format!(
            "{} {prefix}{}",
            locale::text_for(locale, "Output", "输出", "輸出"),
            format_compact_tokens(out)
        ));
    }
    if let Some(thought) = display.thought_tokens.filter(|&v| v > 0) {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Thought", "思考", "思考"),
            format_compact_tokens(thought)
        ));
    }
    if let Some((used, size)) = display.context_window {
        let ctx = match size.filter(|&s| s > 0) {
            Some(s) => format!(
                "{} / {}",
                format_compact_tokens(used),
                format_compact_tokens(s)
            ),
            None => format_compact_tokens(used),
        };
        parts.push(format!(
            "{} {ctx}",
            locale::text_for(locale, "Context", "上下文", "上下文")
        ));
    }
    if display.output_is_estimated
        && display.input_tokens.is_none()
        && display.total_only_tokens.is_none()
    {
        parts.push(
            locale::text_for(
                locale,
                "Live output estimate",
                "实时输出估算",
                "即時輸出估算",
            )
            .to_string(),
        );
    } else if display.total_is_context_delta {
        parts.push(
            locale::text_for(
                locale,
                "From context growth",
                "基于上下文增量",
                "基於上下文增量",
            )
            .to_string(),
        );
    }
    parts.join(" · ")
}

/// Tooltip text summarizing a completed turn's token usage on hover.
pub(crate) fn format_completed_turn_token_tooltip(
    usage: &ResolvedTurnTokenUsage,
    locale: ResolvedLocale,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(total) = usage.display_total_tokens() {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Total", "总计", "總計"),
            format_exact_count(total)
        ));
    }
    if let Some(input) = usage.input_tokens {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Input", "输入", "輸入"),
            format_compact_tokens(input)
        ));
    }
    if let Some(cached) = usage.cached_read_tokens.filter(|&v| v > 0) {
        let pct = usage
            .cache_hit_fraction()
            .map(|f| format!(" ({}%)", token_usage_percent(f)))
            .unwrap_or_default();
        parts.push(format!(
            "{} {}{pct}",
            locale::text_for(locale, "Cache", "缓存", "快取"),
            format_compact_tokens(cached)
        ));
    }
    if let Some(output) = usage.output_tokens {
        parts.push(format!(
            "{} {}",
            locale::text_for(locale, "Output", "输出", "輸出"),
            format_compact_tokens(output)
        ));
    }
    parts.join(" · ")
}

/// Renders the completed-turn bottom token trigger and click breakdown popover.
pub(crate) fn render_completed_turn_token_usage(
    row_id: &str,
    usage: &ResolvedTurnTokenUsage,
    locale: ResolvedLocale,
    cx: &App,
) -> Option<AnyElement> {
    let total = usage.display_total_tokens()?;
    let muted_foreground = cx.theme().muted_foreground;
    let trigger_label = format_tokens_short(total);
    let hover_summary = format_completed_turn_token_tooltip(usage, locale);
    let popover_usage = usage.clone();
    let trigger_id = SharedString::from(format!("turn-token-usage-trigger:{row_id}"));
    let popover_id = SharedString::from(format!("turn-token-usage-popover:{row_id}"));

    let trigger = Button::new(trigger_id)
        .xsmall()
        .ghost()
        .compact()
        .h(px(20.0))
        .px_1p5()
        .text_color(muted_foreground)
        .font_features(tabular_numerals())
        .accessibility_label(format!(
            "{}: {trigger_label}",
            locale::text_for(
                locale,
                "Turn token usage",
                "本轮 Token 用量",
                "本輪 Token 用量"
            )
        ))
        .tooltip(hover_summary)
        .child(
            div()
                .text_xs()
                .font_features(tabular_numerals())
                .child(trigger_label),
        );

    Some(
        h_flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex_none()
                    .text_color(muted_foreground.opacity(0.72))
                    .child("·"),
            )
            .child(
                div()
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Popover::new(popover_id)
                            .anchor(Anchor::BottomLeft)
                            .trigger(trigger)
                            .content(move |_, _window, cx| {
                                render_turn_token_usage_breakdown(&popover_usage, locale, cx)
                            }),
                    ),
            )
            .into_any_element(),
    )
}

fn render_turn_token_usage_breakdown(
    usage: &ResolvedTurnTokenUsage,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let muted_fg = theme.muted_foreground;
    let border = theme.border;
    let total = usage.display_total_tokens().unwrap_or(0);
    let cache_hit_pct = usage
        .cache_hit_fraction()
        .map(|f| (f * 100.0).clamp(0.0, 100.0));

    let uncached_input = usage.input_tokens.unwrap_or(0);
    let cache_read = usage.cached_read_tokens.unwrap_or(0);
    let cache_write = usage.cached_write_tokens.unwrap_or(0);
    let visible_output = usage.visible_output_tokens();
    let thought = usage.thought_tokens.unwrap_or(0);
    let parts_sum = uncached_input
        .saturating_add(cache_read)
        .saturating_add(cache_write)
        .saturating_add(visible_output)
        .saturating_add(thought);

    let segments: Vec<(&'static str, u64, Hsla)> = [
        (
            locale::text_for(locale, "Input", "新输入", "新輸入"),
            uncached_input,
            theme.chart_1,
        ),
        (
            locale::text_for(locale, "Cache read", "缓存读取", "快取讀取"),
            cache_read,
            theme.chart_2,
        ),
        (
            locale::text_for(locale, "Cache write", "缓存写入", "快取寫入"),
            cache_write,
            theme.chart_4,
        ),
        (
            locale::text_for(locale, "Output", "输出", "輸出"),
            visible_output,
            theme.chart_3,
        ),
        (
            locale::text_for(locale, "Thought", "思考", "思考"),
            thought,
            theme.chart_5,
        ),
    ]
    .into_iter()
    .filter(|(_, value, _)| *value > 0)
    .collect();

    let cache_hit_color = match cache_hit_pct {
        Some(pct) if pct >= 50.0 => theme.success,
        Some(pct) if pct >= 15.0 => theme.warning,
        _ => muted_fg,
    };

    let mut card = v_flex()
        .w(px(304.0))
        .gap_2p5()
        .p_3()
        .text_color(theme.foreground)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(div().text_xs().font_semibold().child(locale::text_for(
                            locale,
                            "Turn token usage",
                            "本轮 Token 用量",
                            "本輪 Token 用量",
                        )))
                        .when_some(
                            usage.model_id.as_ref().filter(|m| !m.trim().is_empty()),
                            |this, model| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(muted_fg)
                                        .child(model.clone()),
                                )
                            },
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_sm()
                        .font_semibold()
                        .font_features(tabular_numerals())
                        .child(format_compact_tokens(total)),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(2.0))
                        .p_2()
                        .rounded(px(8.0))
                        .bg(theme.muted.opacity(0.35))
                        .border_1()
                        .border_color(border.opacity(0.55))
                        .child(div().text_size(px(11.0)).text_color(muted_fg).child(
                            locale::text_for(locale, "Total tokens", "总 Token", "總 Token"),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .font_features(tabular_numerals())
                                .child(format_exact_count(total)),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(2.0))
                        .p_2()
                        .rounded(px(8.0))
                        .bg(theme.muted.opacity(0.35))
                        .border_1()
                        .border_color(border.opacity(0.55))
                        .child(div().text_size(px(11.0)).text_color(muted_fg).child(
                            locale::text_for(locale, "Cache hit", "缓存命中率", "快取命中率"),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cache_hit_color)
                                .font_features(tabular_numerals())
                                .child(match cache_hit_pct {
                                    Some(pct) => format!("{pct:.1}%"),
                                    None => "—".to_string(),
                                }),
                        ),
                ),
        );

    if parts_sum > 0 && !segments.is_empty() {
        let mut bar = h_flex()
            .w_full()
            .h(px(6.0))
            .rounded_full()
            .overflow_hidden()
            .bg(theme.muted.opacity(0.55))
            .gap(px(1.0));
        for (_, value, color) in &segments {
            let weight = (*value as f32 / parts_sum as f32).max(0.02);
            bar = bar.child(
                div()
                    .h_full()
                    .bg(*color)
                    .flex_grow(weight)
                    .flex_basis(px(0.0)),
            );
        }

        let mut rows = v_flex().w_full().gap(px(4.0));
        for (label, value, color) in &segments {
            let share = (*value as f64 / parts_sum as f64) * 100.0;
            rows = rows.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().size(px(7.0)).rounded_full().bg(*color))
                            .child(div().text_color(muted_fg).child(*label)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .font_features(tabular_numerals())
                            .child(div().font_medium().child(format_exact_count(*value)))
                            .child(
                                div()
                                    .w(px(38.0))
                                    .text_right()
                                    .text_color(muted_fg)
                                    .child(format!("{share:.1}%")),
                            ),
                    ),
            );
        }

        card = card.child(v_flex().w_full().gap_2().child(bar).child(rows));
    }

    let has_meta_footer =
        usage.api_requests.is_some() || usage.context_window_used_tokens.is_some();
    if has_meta_footer {
        let mut meta = v_flex()
            .w_full()
            .gap(px(4.0))
            .pt_2()
            .border_t_1()
            .border_color(border.opacity(0.55));
        if let Some(requests) = usage.api_requests {
            meta = meta.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .child(div().text_color(muted_fg).child(locale::text_for(
                        locale,
                        "API requests",
                        "API 请求次数",
                        "API 請求次數",
                    )))
                    .child(
                        div()
                            .font_medium()
                            .font_features(tabular_numerals())
                            .child(requests.to_string()),
                    ),
            );
        }
        if let Some(used) = usage.context_window_used_tokens {
            let ctx_text = match usage.context_window_size_tokens.filter(|&s| s > 0) {
                Some(size) => {
                    let pct = ((used as f64 / size as f64) * 100.0).clamp(0.0, 100.0);
                    format!(
                        "{} / {} ({pct:.0}%)",
                        format_compact_tokens(used),
                        format_compact_tokens(size)
                    )
                }
                None => format_compact_tokens(used),
            };
            meta = meta.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .child(div().text_color(muted_fg).child(locale::text_for(
                        locale,
                        "Context window",
                        "上下文窗口",
                        "上下文視窗",
                    )))
                    .child(
                        div()
                            .font_medium()
                            .font_features(tabular_numerals())
                            .child(ctx_text),
                    ),
            );
        }
        card = card.child(meta);
    }

    let note = if usage.is_context_only() {
        Some(locale::text_for(
            locale,
            "Estimated from context window usage reported for this turn.",
            "基于本轮上报的上下文窗口用量估算。",
            "基於本輪回報的上下文視窗用量估算。",
        ))
    } else if usage.counter_scope.is_lower_bound() {
        Some(locale::text_for(
            locale,
            "Breakdown reflects the final API request of this turn.",
            "明细来自本轮最后一次 API 请求上报。",
            "明細來自本輪最後一次 API 請求回報。",
        ))
    } else {
        None
    };

    if let Some(note) = note {
        card = card.child(
            div()
                .pt_1p5()
                .border_t_1()
                .border_color(border.opacity(0.45))
                .text_size(px(11.0))
                .text_color(muted_fg)
                .child(note),
        );
    }

    card.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentActiveTurnTokenUsage, AgentId, AgentUsageExecutionStatus, TimelineItemId,
        UsageExecutionId,
    };
    use vibex_desktop_model::{TimelineRow, TimelineRowKind};

    fn test_turn(
        id: &str,
        user_item_id: Option<&str>,
        started_at_ms: i64,
        ended_at_ms: Option<i64>,
    ) -> Rc<TimelineConversationTurn> {
        let user_row = user_item_id.map(|item_id| TimelineRow {
            id: item_id.to_string(),
            kind: TimelineRowKind::UserMessage,
            item_ids: vec![item_id.to_string()],
            turn_id: Some(id.to_string()),
            turn_item_count: 2,
            turn_failed: false,
            turn_pending_permission: false,
            conclusion: false,
            first_sequence: 1,
            last_sequence: 1,
            timestamp_ms: started_at_ms,
            title: String::new(),
            body: "hello".to_string(),
            streaming: false,
            collapsible: false,
            pending_permission: false,
            failed: false,
            runtime_attribution: None,
            file_path: None,
            subagent_parent_ref: None,
            subagent_ref: None,
        });
        Rc::new(TimelineConversationTurn {
            id: id.to_string(),
            user_row,
            process_rows: Vec::new(),
            process_activity_groups: Vec::new(),
            process_activity_groups_with_commands: Vec::new(),
            process_activity_groups_with_file_operations: Vec::new(),
            process_activity_groups_with_commands_and_file_operations: Vec::new(),
            live_status: None,
            conclusion_row: None,
            runtime_attribution: None,
            complete: ended_at_ms.is_some(),
            superseded: false,
            failed: false,
            pending_permission: false,
            item_count: 2,
            started_at_ms,
            ended_at_ms,
            subagent_rows: Default::default(),
        })
    }

    fn test_fact(
        user_item_id: Option<&str>,
        dispatched_at_ms: i64,
        input: Option<u64>,
        output: Option<u64>,
        cached_read: Option<u64>,
        total: Option<u64>,
        context_used: Option<u64>,
    ) -> AgentSessionTurnTokenUsage {
        AgentSessionTurnTokenUsage {
            usage_execution_id: UsageExecutionId::new(),
            message_submission_id: None,
            user_message_timeline_item_id: user_item_id
                .map(|id| TimelineItemId::parse(id.to_string()).unwrap()),
            agent_id: AgentId::parse("antigravity").unwrap(),
            model_id: Some("gemini-3.1-pro".to_string()),
            execution_status: AgentUsageExecutionStatus::Completed,
            counter_scope: AgentUsageCounterScope::Turn,
            api_requests: Some(4),
            input_tokens: input,
            output_tokens: output,
            thought_tokens: None,
            cached_read_tokens: cached_read,
            cached_write_tokens: None,
            total_tokens: total,
            context_window_used_tokens: context_used,
            context_window_size_tokens: context_used.map(|_| 200_000),
            dispatched_at_ms,
            completed_at_ms: Some(dispatched_at_ms + 4_000),
        }
    }

    #[test]
    fn matches_turn_usage_by_user_item_id_and_aggregates_retries() {
        let item_1 = TimelineItemId::new();
        let item_2 = TimelineItemId::new();
        let turn_1_id = format!("turn:{}", item_1.as_str());
        let turn_2_id = format!("turn:{}", item_2.as_str());
        let turns = vec![
            test_turn(&turn_1_id, Some(item_1.as_str()), 10_000, Some(20_000)),
            test_turn(&turn_2_id, Some(item_2.as_str()), 30_000, Some(45_000)),
        ];
        let records = vec![
            test_fact(
                Some(item_1.as_str()),
                10_100,
                Some(1_000),
                Some(300),
                Some(9_000),
                Some(10_300),
                Some(12_000),
            ),
            // Retry on turn 1 sums cleanly into turn 1.
            test_fact(
                Some(item_1.as_str()),
                15_000,
                Some(500),
                Some(200),
                Some(10_000),
                Some(10_700),
                Some(14_000),
            ),
            // Legacy/unlinked record falls back to chronological time window for turn 2.
            test_fact(
                None,
                30_500,
                Some(800),
                Some(450),
                Some(18_000),
                Some(19_250),
                Some(25_000),
            ),
        ];

        let map = build_turn_token_usage_map(&turns, &records);
        let first = map.get(&turn_1_id).expect("turn 1 usage should match");
        assert_eq!(first.input_tokens, Some(1_500));
        assert_eq!(first.output_tokens, Some(500));
        assert_eq!(first.cached_read_tokens, Some(19_000));
        assert_eq!(first.total_tokens, Some(21_000));
        assert_eq!(first.context_window_used_tokens, Some(14_000));

        let second = map
            .get(&turn_2_id)
            .expect("turn 2 usage should match by time");
        assert_eq!(second.effective_total_tokens(), Some(19_250));
        assert!((second.cache_hit_fraction().unwrap() - (18_000.0 / 18_800.0)).abs() < 0.001);
    }

    #[test]
    fn context_only_turns_fall_back_to_context_growth() {
        let item_1 = TimelineItemId::new();
        let item_2 = TimelineItemId::new();
        let t1 = format!("turn:{}", item_1.as_str());
        let t2 = format!("turn:{}", item_2.as_str());
        let turns = vec![
            test_turn(&t1, Some(item_1.as_str()), 10_000, Some(15_000)),
            test_turn(&t2, Some(item_2.as_str()), 20_000, Some(25_000)),
        ];
        let records = vec![
            test_fact(
                Some(item_1.as_str()),
                10_100,
                None,
                None,
                None,
                None,
                Some(4_200),
            ),
            test_fact(
                Some(item_2.as_str()),
                20_100,
                None,
                None,
                None,
                None,
                Some(10_500),
            ),
        ];
        let map = build_turn_token_usage_map(&turns, &records);
        assert_eq!(map[&t1].display_total_tokens(), Some(4_200));
        assert!(map[&t1].is_context_only());
        assert_eq!(map[&t2].display_total_tokens(), Some(6_300));
        assert!(map[&t2].is_context_only());
    }

    #[test]
    fn live_display_combines_active_turn_breakdown_and_in_flight_streaming_delta() {
        let stats = LiveTurnGenerationInputs {
            estimated_output_chars: Some(400),
            in_flight_estimated_output_tokens: 50, // +200 chars = +50 tokens in-flight
            ..LiveTurnGenerationInputs::default()
        };

        let usage = AgentTokenUsage {
            input_tokens: Some(99_999), // stale prior turn on session snapshot
            output_tokens: Some(88_888),
            active_turn: Some(Box::new(AgentActiveTurnTokenUsage {
                input_tokens: Some(1_200),
                cached_read_tokens: Some(118_000),
                output_tokens: Some(1_000),
                total_tokens: Some(120_200),
                context_start_used_tokens: Some(40_000),
                context_used_tokens: Some(55_000),
                context_size_tokens: Some(200_000),
                ..AgentActiveTurnTokenUsage::default()
            })),
            ..AgentTokenUsage::default()
        };

        let display = resolve_live_turn_token_display(Some(&usage), Some(stats));
        assert_eq!(display.input_tokens, Some(119_200));
        assert_eq!(display.uncached_input_tokens, Some(1_200));
        assert_eq!(display.output_tokens, Some(1_050));
        assert!(!display.output_is_estimated);
        assert_eq!(display.cache_rate_pct, Some(99));
        assert_eq!(display.total_only_tokens, None);
    }

    #[test]
    fn live_display_uses_context_delta_and_streaming_estimate_when_no_breakdown() {
        let stats = LiveTurnGenerationInputs {
            estimated_output_chars: Some(800), // ~200 tokens
            in_flight_estimated_output_tokens: 200,
            ..LiveTurnGenerationInputs::default()
        };

        let usage = AgentTokenUsage {
            active_turn: Some(Box::new(AgentActiveTurnTokenUsage {
                context_start_used_tokens: Some(10_000),
                context_used_tokens: Some(14_200),
                context_size_tokens: Some(200_000),
                ..AgentActiveTurnTokenUsage::default()
            })),
            ..AgentTokenUsage::default()
        };

        let display = resolve_live_turn_token_display(Some(&usage), Some(stats));
        assert_eq!(display.input_tokens, None);
        assert_eq!(display.total_only_tokens, Some(4_400));
        assert!(display.total_is_context_delta);
        assert_eq!(display.output_tokens, Some(200));
        assert!(display.output_is_estimated);
    }

    #[test]
    fn live_display_streams_estimate_before_first_usage_update() {
        let stats = LiveTurnGenerationInputs {
            estimated_output_chars: Some(480), // 120 tokens
            in_flight_estimated_output_tokens: 120,
            ..LiveTurnGenerationInputs::default()
        };

        let display = resolve_live_turn_token_display(None, Some(stats));
        assert_eq!(display.input_tokens, None);
        assert_eq!(display.total_only_tokens, None);
        assert_eq!(display.output_tokens, Some(120));
        assert!(display.output_is_estimated);
    }

    #[test]
    fn live_display_handles_shrunk_context_without_underflow() {
        let stats = LiveTurnGenerationInputs {
            context_used_baseline: Some(50_000),
            ..LiveTurnGenerationInputs::default()
        };

        // Active turn reports a smaller context occupancy than at turn start
        // (e.g. after compaction), both directly and via the baseline fallback.
        let usage = AgentTokenUsage {
            active_turn: Some(Box::new(AgentActiveTurnTokenUsage {
                context_start_used_tokens: Some(60_000),
                context_used_tokens: Some(15_000),
                context_size_tokens: Some(200_000),
                ..AgentActiveTurnTokenUsage::default()
            })),
            ..AgentTokenUsage::default()
        };
        let display = resolve_live_turn_token_display(Some(&usage), Some(stats));
        assert_eq!(display.total_only_tokens, None);
        assert!(!display.total_is_context_delta);
        assert_eq!(display.context_window, Some((15_000, Some(200_000))));

        // Even when `context_start_used_tokens` is absent and we fall back to
        // `stats.context_used_baseline`, `used < baseline` must not underflow.
        let fallback_usage = AgentTokenUsage {
            active_turn: Some(Box::new(AgentActiveTurnTokenUsage {
                context_start_used_tokens: None,
                context_used_tokens: Some(15_000),
                context_size_tokens: Some(200_000),
                ..AgentActiveTurnTokenUsage::default()
            })),
            ..AgentTokenUsage::default()
        };
        let fallback_display = resolve_live_turn_token_display(Some(&fallback_usage), Some(stats));
        assert_eq!(fallback_display.total_only_tokens, None);
        assert!(!fallback_display.total_is_context_delta);
        assert_eq!(
            fallback_display.context_window,
            Some((15_000, Some(200_000)))
        );

        // Authoritative shrunk active_turn must not fabricate a delta from an
        // older/smaller client baseline.
        let stale_stats = LiveTurnGenerationInputs {
            context_used_baseline: Some(5_000),
            ..LiveTurnGenerationInputs::default()
        };
        let stale_display = resolve_live_turn_token_display(Some(&usage), Some(stale_stats));
        assert_eq!(stale_display.total_only_tokens, None);
        assert!(!stale_display.total_is_context_delta);
    }

    #[test]
    fn formats_exact_counts_and_short_labels() {
        assert_eq!(format_exact_count(0), "0");
        assert_eq!(format_exact_count(999), "999");
        assert_eq!(format_exact_count(1_000), "1,000");
        assert_eq!(format_exact_count(1_234_567), "1,234,567");
        assert_eq!(format_tokens_short(1), "1 token");
        assert_eq!(format_tokens_short(420), "420 tokens");
        assert_eq!(format_tokens_short(12_500), "12.5k tokens");
    }
}
