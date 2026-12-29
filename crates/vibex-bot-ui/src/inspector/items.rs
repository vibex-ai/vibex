//! High-density grouped Follow-ups (`bot_items` & live `needs_you`) list for
//! the Right Inspector `Activity` tab:
//! - Fixed ~30px single-line rows on stable alignment spines:
//!   `[16px status icon]` · `[monospace #N]` · `[truncated title]` · `[unread dot + relative time]`
//! - Hover replaces the trailing timestamp in-place with 3 compact 22px icon actions
//!   (`Done`, `Snooze` preset popover, `Cancel`) or `Reopen` for closed items
//! - Semantic groups with disciplined defaults:
//!   `Needs you` (open, approvals pinned & never collapsed, items capped at 5 before expand),
//!   `In Progress` (open), `Waiting`, `Planned`, `Snoozed`, `Stale` (with hover "Cancel all"
//!   and 2-step confirmation), and on-demand `Closed` (`LoadClosedItems`)
//! - Lightweight search & `Needs you only` filter in the section header
//! - Delayed (~300ms) hover quick-preview & quick-answer card for fast decisions

use std::{collections::HashMap, sync::Arc, time::Duration};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_bot::{build_smart_snooze_presets, is_item_stale};
use vibex_core::{
    BotId, BotItem, BotItemId, BotItemStatus, BotNeedsYouEntry, BotStatusSnapshot,
    PermissionResponseKind, VibexSessionId, unix_timestamp_ms,
};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    controls::{
        badge_pill, format_short_relative_time, gradient_button, icon_btn, pill_button,
        section_header,
    },
    icons,
    theme::{BotPalette, SpaceTheme, with_alpha},
};

use super::{
    BotInspectorRoute, BotInspectorSignals,
    home::{
        build_localized_snooze_presets, format_item_number_badge, format_pr_ref_badge,
        format_wait_due_label_with_offset, local_tz_offset_minutes_at,
    },
    primitives::{card_box, expand_list_toggle_btn},
};

const NEEDS_YOU_VISIBLE_LIMIT: usize = 5;
const HOVER_PREVIEW_OPEN_MS: u64 = 300;
const HOVER_PREVIEW_CLOSE_MS: u64 = 150;

/// Partitioned follow-up buckets rendered in the `Activity` tab and used for
/// prev/next stepping in [`super::item_detail`].
#[derive(Debug, Clone, Default)]
pub(crate) struct GroupedBotItems {
    /// Live permission approval requests (always pinned at top, never collapsed).
    pub approvals: Vec<BotNeedsYouEntry>,
    /// Live `needs_you` entries not linked to an open `BotItem`.
    pub unlinked_needs_you: Vec<BotNeedsYouEntry>,
    /// Open `NeedsYou` items (neither snoozed into future nor stale).
    pub needs_you_items: Vec<BotItem>,
    /// Open `Working` items (neither snoozed nor stale).
    pub working_items: Vec<BotItem>,
    /// Open `Waiting` items (neither snoozed nor stale).
    pub waiting_items: Vec<BotItem>,
    /// Open `Planned` items (neither snoozed nor stale).
    pub planned_items: Vec<BotItem>,
    /// Open items actively snoozed into the future (`snoozed_until_ms > now_ms`).
    pub snoozed_items: Vec<BotItem>,
    /// Open items stale for >= 5 days (not snoozed).
    pub stale_items: Vec<BotItem>,
    /// Historical closed (`Done` / `Canceled`) items loaded on demand.
    pub closed_items: Vec<BotItem>,
    /// Ordered IDs across open + closed items for `Prev / Next` in `ItemDetail`.
    pub ordered_item_ids: Vec<BotItemId>,
}

impl GroupedBotItems {
    pub(crate) fn needs_you_total(&self) -> usize {
        self.approvals.len() + self.unlinked_needs_you.len() + self.needs_you_items.len()
    }
}

fn item_matches_query(item: &BotItem, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    let num_str = format!("#{}", item.number);
    if num_str.contains(query_lower) || item.number.to_string().contains(query_lower) {
        return true;
    }
    if item.title.to_ascii_lowercase().contains(query_lower) {
        return true;
    }
    if item
        .summary
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(query_lower))
    {
        return true;
    }
    if item.question.as_ref().is_some_and(|q| {
        q.prompt.to_ascii_lowercase().contains(query_lower)
            || q.detail
                .as_deref()
                .is_some_and(|d| d.to_ascii_lowercase().contains(query_lower))
    }) {
        return true;
    }
    if item.linked_pr_refs.iter().any(|pr| {
        pr.number > 0
            && (format!("pr #{}", pr.number).contains(query_lower)
                || format!("#{}", pr.number).contains(query_lower)
                || pr.repo.to_ascii_lowercase().contains(query_lower))
    }) {
        return true;
    }
    false
}

fn needs_you_entry_matches_query(entry: &BotNeedsYouEntry, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    if entry.title.to_ascii_lowercase().contains(query_lower)
        || entry.detail.to_ascii_lowercase().contains(query_lower)
        || entry
            .question_detail
            .as_deref()
            .is_some_and(|d| d.to_ascii_lowercase().contains(query_lower))
    {
        return true;
    }
    if let Some(num) = entry.item_number
        && (format!("#{num}").contains(query_lower) || num.to_string().contains(query_lower))
    {
        return true;
    }
    false
}

fn sort_bucket(items: &mut [BotItem]) {
    items.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| b.number.cmp(&a.number))
    });
}

/// Groups a Bot's live `needs_you`, `open_items`, and optional loaded
/// `closed_items` into semantic buckets with search and `needs_you_only` filtering.
pub(crate) fn group_bot_items_for_display(
    status: &BotStatusSnapshot,
    closed_items: &[BotItem],
    query_raw: &str,
    needs_you_only: bool,
    now_ms: i64,
) -> GroupedBotItems {
    let query_lower = query_raw.trim().to_ascii_lowercase();
    let mut grouped = GroupedBotItems::default();

    let open_item_ids: HashMap<&BotItemId, &BotItem> =
        status.open_items.iter().map(|i| (&i.id, i)).collect();

    // 1. Live `needs_you` entries: split approvals vs unlinked alerts
    for entry in &status.needs_you {
        if !needs_you_entry_matches_query(entry, &query_lower) {
            continue;
        }
        if entry.approval_request_id.is_some() {
            grouped.approvals.push(entry.clone());
        } else {
            let linked_open = entry
                .item_id
                .as_ref()
                .is_some_and(|id| open_item_ids.contains_key(id));
            if !linked_open {
                grouped.unlinked_needs_you.push(entry.clone());
            }
        }
    }

    // 2. Open BotItems partitioned into semantic buckets
    for item in &status.open_items {
        if !item_matches_query(item, &query_lower) {
            continue;
        }
        let is_snoozed = item.snoozed_until_ms.is_some_and(|until| until > now_ms);
        let is_stale = is_item_stale(item, now_ms);

        if needs_you_only {
            if item.status == BotItemStatus::NeedsYou && !is_snoozed {
                if is_stale {
                    grouped.stale_items.push(item.clone());
                } else {
                    grouped.needs_you_items.push(item.clone());
                }
            }
            continue;
        }

        if is_snoozed {
            grouped.snoozed_items.push(item.clone());
        } else if is_stale {
            grouped.stale_items.push(item.clone());
        } else {
            match item.status {
                BotItemStatus::NeedsYou => grouped.needs_you_items.push(item.clone()),
                BotItemStatus::Working => grouped.working_items.push(item.clone()),
                BotItemStatus::Waiting => grouped.waiting_items.push(item.clone()),
                BotItemStatus::Planned => grouped.planned_items.push(item.clone()),
                BotItemStatus::Done | BotItemStatus::Canceled => {
                    grouped.closed_items.push(item.clone())
                }
            }
        }
    }

    // 3. Loaded closed items (skipped when `needs_you_only` filter is active)
    if !needs_you_only {
        for item in closed_items {
            if !item.status.is_open()
                && item_matches_query(item, &query_lower)
                && !grouped.closed_items.iter().any(|c| c.id == item.id)
            {
                grouped.closed_items.push(item.clone());
            }
        }
    }

    sort_bucket(&mut grouped.needs_you_items);
    sort_bucket(&mut grouped.working_items);
    sort_bucket(&mut grouped.waiting_items);
    sort_bucket(&mut grouped.planned_items);
    grouped.snoozed_items.sort_by(|a, b| {
        a.snoozed_until_ms
            .unwrap_or(i64::MAX)
            .cmp(&b.snoozed_until_ms.unwrap_or(i64::MAX))
            .then_with(|| b.number.cmp(&a.number))
    });
    sort_bucket(&mut grouped.stale_items);
    sort_bucket(&mut grouped.closed_items);

    // Flat visual order for `ItemDetail` Prev / Next stepping
    for item in grouped
        .needs_you_items
        .iter()
        .chain(grouped.working_items.iter())
        .chain(grouped.waiting_items.iter())
        .chain(grouped.planned_items.iter())
        .chain(grouped.snoozed_items.iter())
        .chain(grouped.stale_items.iter())
        .chain(grouped.closed_items.iter())
    {
        grouped.ordered_item_ids.push(item.id.clone());
    }

    grouped
}

/// Validates a PR/Issue URL to allow only safe web links (`http://` / `https://`).
pub(crate) fn validated_web_url(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|u| {
            !u.is_empty()
                && matches!(
                    vibex_ui::markdown::markdown_link_kind(u),
                    vibex_ui::markdown::MarkdownLinkKind::Web
                )
        })
        .map(ToOwned::to_owned)
}

/// Resolves the best target topic session ID when replying to an item from
/// the inspector quick-answer card or `ItemDetail` composer.
pub(crate) fn resolve_item_reply_session_id(
    item: &BotItem,
    linked_needs_you: Option<&BotNeedsYouEntry>,
    active_session_id: Option<&VibexSessionId>,
    home_session_id: Option<&VibexSessionId>,
) -> Option<VibexSessionId> {
    item.question
        .as_ref()
        .and_then(|q| q.session_id.clone())
        .or_else(|| item.origin_session_id.clone())
        .or_else(|| linked_needs_you.map(|e| e.session_id.clone()))
        .or_else(|| active_session_id.cloned())
        .or_else(|| home_session_id.cloned())
}

/// Status icon lane (fixed 16px width) shared by list rows and detail headers.
pub(crate) fn render_item_status_icon(
    status: BotItemStatus,
    pal: BotPalette,
    theme: SpaceTheme,
) -> AnyElement {
    let inner: AnyElement = match status {
        BotItemStatus::NeedsYou => {
            let mut ic = svg(icons::alert_triangle())
                .size(px(12.5))
                .text_color(theme.warning);
            if !crate::effective_reduce_motion() {
                ic = ic.animate_pulse();
            }
            ic.into_element()
        }
        BotItemStatus::Working => {
            let mut dot = view().size(px(7.5)).rounded_full().bg(pal.accent);
            if !crate::effective_reduce_motion() {
                dot = dot.animate_pulse();
            }
            dot.into_element()
        }
        BotItemStatus::Waiting => svg(icons::clock())
            .size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
        BotItemStatus::Planned => view()
            .size(px(8.5))
            .rounded_full()
            .border_1()
            .border_color(with_alpha(theme.fg_muted, 0.72))
            .into_element(),
        BotItemStatus::Done => svg(icons::check())
            .size(px(12.5))
            .text_color(theme.success)
            .into_element(),
        BotItemStatus::Canceled => svg(icons::x_mark())
            .size(px(11.5))
            .text_color(theme.fg_muted)
            .into_element(),
    };
    view()
        .w(px(16.0))
        .h(px(16.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(inner)
        .into_element()
}

pub(crate) fn item_status_label(status: BotItemStatus, locale: BotSpaceLocale) -> &'static str {
    match status {
        BotItemStatus::NeedsYou => locale.tr("Needs you", "待你确认", "待你確認"),
        BotItemStatus::Working => locale.tr("In Progress", "进行中", "進行中"),
        BotItemStatus::Waiting => locale.tr("Waiting", "等待中", "等待中"),
        BotItemStatus::Planned => locale.tr("Planned", "已计划", "已規劃"),
        BotItemStatus::Done => locale.tr("Done", "已完成", "已完成"),
        BotItemStatus::Canceled => locale.tr("Canceled", "已取消", "已取消"),
    }
}

/// Renders the high-density grouped Follow-ups section in the `Activity` tab.
/// Returns `None` only when there are zero open items, zero live `needs_you`
/// entries, zero loaded closed items, and closed items haven't been expanded.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_items_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    code_family: &SharedString,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    now_ms: i64,
    tz_offset_minutes: i32,
    recompute_snooze_on_press: bool,
) -> Option<View> {
    let locale = snap.locale;
    let bot_id = &status.bot.id;
    let has_any_open_or_alert = !status.open_items.is_empty() || !status.needs_you.is_empty();
    let closed_expanded = sig.items_groups_expanded.get().contains("closed");
    let has_any_closed = !snap.direct_closed_items.is_empty() || snap.direct_closed_items_loaded;

    if !has_any_open_or_alert && !has_any_closed && !closed_expanded {
        return None;
    }

    let search_open = sig.items_search_open.get();
    let query_raw = sig.items_search_query.get();
    let needs_you_only = sig.items_needs_you_only.get();
    let grouped = group_bot_items_for_display(
        status,
        &snap.direct_closed_items,
        &query_raw,
        needs_you_only,
        now_ms,
    );

    let needs_you_by_item: HashMap<&BotItemId, &BotNeedsYouEntry> = status
        .needs_you
        .iter()
        .filter_map(|e| e.item_id.as_ref().map(|id| (id, e)))
        .collect();
    let active_session_id = snap.active_session_id_for(bot_id);
    let snooze_presets = build_localized_snooze_presets(now_ms, tz_offset_minutes, locale);

    // Header trailing controls: `Needs you only` filter + `Search` toggle
    let header_controls =
        view()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .child(
                button()
                    .on_press(move || {
                        sig.items_needs_you_only
                            .set(!sig.items_needs_you_only.get_untracked());
                    })
                    .h(px(21.0))
                    .px(px(6.5))
                    .rounded(px(6.0))
                    .bg(if needs_you_only {
                        with_alpha(theme.warning, 0.16)
                    } else {
                        Hsla::transparent_black()
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .cursor_pointer()
                    .transition_colors()
                    .duration(120.0)
                    .hover(move |s| {
                        s.bg(if needs_you_only {
                            with_alpha(theme.warning, 0.22)
                        } else {
                            theme.surface_hover
                        })
                    })
                    .child(svg(icons::alert_triangle()).size(px(10.5)).text_color(
                        if needs_you_only {
                            theme.warning
                        } else {
                            theme.fg_muted
                        },
                    ))
                    .child(
                        text(locale.tr("Needs you", "仅看待确认", "僅看待確認"))
                            .text_size(px(10.5))
                            .font_weight(if needs_you_only {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if needs_you_only {
                                theme.warning
                            } else {
                                theme.fg_muted
                            }),
                    ),
            )
            .child(icon_btn(
                icons::search(),
                22.0,
                11.5,
                if search_open || !query_raw.is_empty() {
                    theme.primary
                } else {
                    theme.fg_muted
                },
                theme.surface_hover,
                (search_open || !query_raw.is_empty()).then_some(theme.surface_active),
                move || {
                    let next = !sig.items_search_open.get_untracked();
                    sig.items_search_open.set(next);
                    if !next {
                        sig.items_search_query.set(String::new());
                    }
                },
            ));

    let total_open =
        status.open_items.len() + grouped.approvals.len() + grouped.unlinked_needs_you.len();
    let reveal_active = sig.reveal_highlight_active.get();
    let mut header_left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(section_header(
            locale.tr("Follow-ups", "跟进事项", "跟進事項"),
            theme,
        ));
    if total_open > 0 {
        header_left = header_left.child(badge_pill(
            total_open.to_string(),
            theme.surface_subtle,
            theme.fg_muted,
        ));
    }
    let mut section = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(header_left)
            .child(header_controls),
    );
    if reveal_active {
        section = section.border_color(with_alpha(theme.primary, 0.55));
    }

    // Inline search input when active
    if search_open || !query_raw.is_empty() {
        section = section.child(
            view()
                .w_full()
                .h(px(26.0))
                .px(px(8.0))
                .mb(px(2.0))
                .rounded(px(7.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::search())
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(move || sig.items_search_query.get())
                        .placeholder(locale.tr("Search items", "搜索事项", "搜尋事項"))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(11.5))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| sig.items_search_query.set(v.to_string()))
                        .on_key_press(move |key: &str| {
                            if key == "Escape" {
                                sig.items_search_query.set(String::new());
                                sig.items_search_open.set(false);
                            }
                        }),
                )
                .child(when(
                    move || !sig.items_search_query.get().is_empty(),
                    move || {
                        icon_btn(
                            icons::x_mark(),
                            18.0,
                            10.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || sig.items_search_query.set(String::new()),
                        )
                    },
                )),
        );
    }

    let expanded_groups = sig.items_groups_expanded.get();
    let force_expand = !query_raw.trim().is_empty();
    let mut rendered_any_row = false;

    // -----------------------------------------------------------------------
    // Group 1: Needs you (expanded by default; approvals NEVER collapsed)
    // -----------------------------------------------------------------------
    if grouped.needs_you_total() > 0 {
        rendered_any_row = true;
        let is_open = force_expand || expanded_groups.contains("needs_you");
        let needs_you_count = grouped.needs_you_total();

        section = section.child(render_item_group_header(
            locale.tr("Needs you", "待你确认", "待你確認"),
            needs_you_count,
            theme.warning,
            is_open,
            move || sig.toggle_items_group("needs_you"),
            None,
            theme,
        ));

        // Permission approvals stay visible even if the user collapses `Needs you`
        for approval in &grouped.approvals {
            section = section.child(render_live_approval_row(
                approval, bot_id, pal, theme, bridge, locale,
            ));
        }

        if is_open {
            for entry in &grouped.unlinked_needs_you {
                section = section.child(render_unlinked_needs_you_row(
                    entry,
                    bot_id,
                    code_family,
                    theme,
                    bridge,
                    locale,
                    now_ms,
                ));
            }

            let show_all_ny = force_expand || sig.items_needs_you_expanded.get();
            let visible_limit = if show_all_ny {
                grouped.needs_you_items.len()
            } else {
                NEEDS_YOU_VISIBLE_LIMIT.min(grouped.needs_you_items.len())
            };
            for item in grouped.needs_you_items.iter().take(visible_limit) {
                let linked_ny = needs_you_by_item.get(&item.id).copied();
                section = section.child(render_dense_item_row(
                    item,
                    linked_ny,
                    active_session_id.as_ref(),
                    status.bot.home_session_id.as_ref(),
                    code_family,
                    pal,
                    theme,
                    bridge,
                    sig,
                    locale,
                    now_ms,
                    tz_offset_minutes,
                    &snooze_presets,
                    recompute_snooze_on_press,
                ));
            }
            if !force_expand && grouped.needs_you_items.len() > NEEDS_YOU_VISIBLE_LIMIT {
                let total_ny = grouped.needs_you_items.len();
                let label = if show_all_ny {
                    locale.tr("Show less", "收起", "收合").to_string()
                } else {
                    locale.tr_fmt(
                        "Show all ({count})",
                        "展开全部（{count}）",
                        "展開全部（{count}）",
                        &[("count", total_ny.to_string())],
                    )
                };
                section = section.child(expand_list_toggle_btn(label, theme, move || {
                    sig.items_needs_you_expanded
                        .set(!sig.items_needs_you_expanded.get_untracked());
                }));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Group 2: In Progress (expanded by default)
    // -----------------------------------------------------------------------
    if !grouped.working_items.is_empty() {
        rendered_any_row = true;
        let is_open = force_expand || expanded_groups.contains("working");
        section = section.child(render_item_group_header(
            locale.tr("In Progress", "进行中", "進行中"),
            grouped.working_items.len(),
            pal.accent,
            is_open,
            move || sig.toggle_items_group("working"),
            None,
            theme,
        ));
        if is_open {
            for item in &grouped.working_items {
                let linked_ny = needs_you_by_item.get(&item.id).copied();
                section = section.child(render_dense_item_row(
                    item,
                    linked_ny,
                    active_session_id.as_ref(),
                    status.bot.home_session_id.as_ref(),
                    code_family,
                    pal,
                    theme,
                    bridge,
                    sig,
                    locale,
                    now_ms,
                    tz_offset_minutes,
                    &snooze_presets,
                    recompute_snooze_on_press,
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Group 3: Waiting (collapsed by default)
    // -----------------------------------------------------------------------
    if !grouped.waiting_items.is_empty() {
        rendered_any_row = true;
        let is_open = force_expand || expanded_groups.contains("waiting");
        section = section.child(render_item_group_header(
            locale.tr("Waiting", "等待中", "等待中"),
            grouped.waiting_items.len(),
            theme.fg_muted,
            is_open,
            move || sig.toggle_items_group("waiting"),
            None,
            theme,
        ));
        if is_open {
            for item in &grouped.waiting_items {
                let linked_ny = needs_you_by_item.get(&item.id).copied();
                section = section.child(render_dense_item_row(
                    item,
                    linked_ny,
                    active_session_id.as_ref(),
                    status.bot.home_session_id.as_ref(),
                    code_family,
                    pal,
                    theme,
                    bridge,
                    sig,
                    locale,
                    now_ms,
                    tz_offset_minutes,
                    &snooze_presets,
                    recompute_snooze_on_press,
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Group 4: Planned (collapsed by default)
    // -----------------------------------------------------------------------
    if !grouped.planned_items.is_empty() {
        rendered_any_row = true;
        let is_open = force_expand || expanded_groups.contains("planned");
        section = section.child(render_item_group_header(
            locale.tr("Planned", "已计划", "已規劃"),
            grouped.planned_items.len(),
            theme.fg_muted,
            is_open,
            move || sig.toggle_items_group("planned"),
            None,
            theme,
        ));
        if is_open {
            for item in &grouped.planned_items {
                let linked_ny = needs_you_by_item.get(&item.id).copied();
                section = section.child(render_dense_item_row(
                    item,
                    linked_ny,
                    active_session_id.as_ref(),
                    status.bot.home_session_id.as_ref(),
                    code_family,
                    pal,
                    theme,
                    bridge,
                    sig,
                    locale,
                    now_ms,
                    tz_offset_minutes,
                    &snooze_presets,
                    recompute_snooze_on_press,
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Group 5: Snoozed (collapsed by default)
    // -----------------------------------------------------------------------
    if !grouped.snoozed_items.is_empty() {
        rendered_any_row = true;
        let is_open = force_expand || expanded_groups.contains("snoozed");
        section = section.child(render_item_group_header(
            locale.tr("Snoozed", "已延后", "已延後"),
            grouped.snoozed_items.len(),
            theme.fg_muted,
            is_open,
            move || sig.toggle_items_group("snoozed"),
            None,
            theme,
        ));
        if is_open {
            for item in &grouped.snoozed_items {
                let linked_ny = needs_you_by_item.get(&item.id).copied();
                section = section.child(render_dense_item_row(
                    item,
                    linked_ny,
                    active_session_id.as_ref(),
                    status.bot.home_session_id.as_ref(),
                    code_family,
                    pal,
                    theme,
                    bridge,
                    sig,
                    locale,
                    now_ms,
                    tz_offset_minutes,
                    &snooze_presets,
                    recompute_snooze_on_press,
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Group 6: Stale >5d (collapsed by default; hover "Cancel all" + confirm)
    // -----------------------------------------------------------------------
    if !grouped.stale_items.is_empty() {
        rendered_any_row = true;
        let is_open = force_expand || expanded_groups.contains("stale");
        let stale_count = grouped.stale_items.len();
        let cancel_armed = sig.items_cancel_stale_armed.get();
        let stale_header_hovered = signal(false);

        let stale_trailing = when(
            move || stale_header_hovered.get() || cancel_armed,
            move || {
                button()
                    .on_press(move || {
                        sig.items_cancel_stale_armed
                            .set(!sig.items_cancel_stale_armed.get_untracked());
                    })
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(if cancel_armed {
                        with_alpha(theme.danger, 0.14)
                    } else {
                        Hsla::transparent_black()
                    })
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(with_alpha(theme.danger, 0.14)))
                    .child(
                        text(locale.tr("Cancel all", "全部取消", "全部取消"))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if cancel_armed {
                                theme.danger
                            } else {
                                theme.fg_muted
                            }),
                    )
            },
        );

        section = section.child(
            view()
                .w_full()
                .on_mouse_enter(move |_ev: &MouseEvent| stale_header_hovered.set(true))
                .on_mouse_leave(move |_ev: &MouseEvent| stale_header_hovered.set(false))
                .child(render_item_group_header(
                    locale.tr("Stale", "已滞留", "已滯留"),
                    stale_count,
                    theme.warning,
                    is_open,
                    move || sig.toggle_items_group("stale"),
                    Some(stale_trailing.into_element()),
                    theme,
                )),
        );

        if cancel_armed {
            let stale_ids: Vec<BotItemId> =
                grouped.stale_items.iter().map(|i| i.id.clone()).collect();
            let bid_cancel_all = bot_id.clone();
            let b_cancel_all = bridge.clone();
            section = section.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(with_alpha(
                        theme.danger,
                        if theme.dark { 0.14 } else { 0.08 },
                    ))
                    .border_1()
                    .border_color(with_alpha(theme.danger, 0.25))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr_fmt(
                            "Cancel all {count} stale items?",
                            "取消全部 {count} 条滞留事项？",
                            "取消全部 {count} 條滯留事項？",
                            &[("count", stale_count.to_string())],
                        ))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger)
                        .truncate(),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(pill_button(
                                locale.tr("Cancel", "取消", "取消"),
                                None,
                                theme.surface_card,
                                theme.surface_hover,
                                theme.fg_secondary,
                                None,
                                move || sig.items_cancel_stale_armed.set(false),
                            ))
                            .child(pill_button(
                                locale.tr("Cancel items", "确认取消", "確認取消"),
                                None,
                                theme.danger,
                                theme.danger,
                                theme.primary_fg,
                                None,
                                move || {
                                    for item_id in &stale_ids {
                                        b_cancel_all.send(BotSpaceCommand::UpdateItemStatus {
                                            bot_id: bid_cancel_all.clone(),
                                            item_id: item_id.clone(),
                                            status: BotItemStatus::Canceled,
                                        });
                                    }
                                    sig.items_cancel_stale_armed.set(false);
                                },
                            )),
                    ),
            );
        }

        if is_open {
            for item in &grouped.stale_items {
                let linked_ny = needs_you_by_item.get(&item.id).copied();
                section = section.child(render_dense_item_row(
                    item,
                    linked_ny,
                    active_session_id.as_ref(),
                    status.bot.home_session_id.as_ref(),
                    code_family,
                    pal,
                    theme,
                    bridge,
                    sig,
                    locale,
                    now_ms,
                    tz_offset_minutes,
                    &snooze_presets,
                    recompute_snooze_on_press,
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Group 7: Closed (on-demand loaded via `LoadClosedItems`)
    // -----------------------------------------------------------------------
    if !needs_you_only {
        let is_open = expanded_groups.contains("closed");
        let closed_loaded = snap.direct_closed_items_loaded;
        let closed_count = grouped.closed_items.len();
        let bid_load = bot_id.clone();
        let b_load = bridge.clone();
        let closed_summary = if closed_loaded {
            Some(closed_count)
        } else {
            None
        };

        section = section.child(render_item_group_header_opt_count(
            locale.tr("Closed", "已关闭", "已關閉"),
            closed_summary,
            theme.fg_muted,
            is_open,
            move || {
                let will_open = !sig.items_groups_expanded.get_untracked().contains("closed");
                sig.toggle_items_group("closed");
                if will_open && !closed_loaded {
                    b_load.send(BotSpaceCommand::LoadClosedItems(bid_load.clone()));
                }
            },
            None,
            theme,
        ));

        if is_open {
            if !closed_loaded {
                section = section.child(
                    view().px(px(10.0)).py(px(6.0)).child(
                        text(locale.tr(
                            "Loading closed items",
                            "正在加载已关闭事项",
                            "正在載入已關閉事項",
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                    ),
                );
            } else if grouped.closed_items.is_empty() {
                section = section.child(
                    view().px(px(10.0)).py(px(6.0)).child(
                        text(locale.tr(
                            "No closed items yet.",
                            "暂无已关闭事项。",
                            "尚無已關閉事項。",
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                    ),
                );
            } else {
                rendered_any_row = true;
                for item in &grouped.closed_items {
                    section = section.child(render_dense_item_row(
                        item,
                        None,
                        active_session_id.as_ref(),
                        status.bot.home_session_id.as_ref(),
                        code_family,
                        pal,
                        theme,
                        bridge,
                        sig,
                        locale,
                        now_ms,
                        tz_offset_minutes,
                        &snooze_presets,
                        recompute_snooze_on_press,
                    ));
                }
            }
        }
    }

    if !rendered_any_row && (!query_raw.trim().is_empty() || needs_you_only) {
        section = section.child(
            view().px(px(8.0)).py(px(10.0)).child(
                text(if !query_raw.trim().is_empty() {
                    locale.tr("No matching items.", "没有匹配的事项。", "沒有符合的事項。")
                } else {
                    locale.tr(
                        "No items waiting on you.",
                        "当前没有待你确认的事项。",
                        "目前沒有待你確認的事項。",
                    )
                })
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
        );
    }

    Some(section)
}

fn render_item_group_header(
    title: &str,
    count: usize,
    tone_color: Hsla,
    expanded: bool,
    on_toggle: impl Fn() + 'static,
    trailing: Option<AnyElement>,
    theme: SpaceTheme,
) -> View {
    render_item_group_header_opt_count(
        title,
        Some(count),
        tone_color,
        expanded,
        on_toggle,
        trailing,
        theme,
    )
}

fn render_item_group_header_opt_count(
    title: &str,
    count: Option<usize>,
    tone_color: Hsla,
    expanded: bool,
    on_toggle: impl Fn() + 'static,
    trailing: Option<AnyElement>,
    theme: SpaceTheme,
) -> View {
    let mut left_btn = button()
        .on_press(on_toggle)
        .flex_1()
        .min_w(px(0.0))
        .h(px(24.0))
        .px(px(4.0))
        .rounded(px(6.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            svg(if expanded {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            })
            .size(px(10.5))
            .flex_shrink_0()
            .text_color(theme.fg_muted),
        )
        .child(
            text(title.to_string())
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone_color)
                .truncate(),
        );

    if let Some(n) = count {
        left_btn = left_btn.child(
            text(n.to_string())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        );
    }

    let mut row = view()
        .w_full()
        .mt(px(2.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(left_btn);
    if let Some(action) = trailing {
        row = row.child(view().flex_shrink_0().child(action));
    }
    row
}

fn render_live_approval_row(
    entry: &BotNeedsYouEntry,
    bot_id: &BotId,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
) -> impl IntoElement {
    let Some(req_id) = entry.approval_request_id.clone() else {
        return view();
    };
    let is_remote = entry.source_instance_id.is_some();
    let sid = entry.session_id.clone();

    let b_deny = bridge.clone();
    let bid_deny = bot_id.clone();
    let sid_deny = sid.clone();
    let rid_deny = req_id.clone();

    let b_always = bridge.clone();
    let bid_always = bot_id.clone();
    let sid_always = sid.clone();
    let rid_always = req_id.clone();

    let b_allow = bridge.clone();
    let bid_allow = bot_id.clone();
    let sid_allow = sid;
    let rid_allow = req_id;

    let mut card = view()
        .w_full()
        .px(px(8.0))
        .py(px(7.0))
        .my(px(2.0))
        .rounded(px(8.0))
        .bg(with_alpha(
            theme.warning,
            if theme.dark { 0.14 } else { 0.08 },
        ))
        .border_1()
        .border_color(with_alpha(theme.warning, 0.28))
        .gap(px(5.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::shield_alert())
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(theme.warning),
                )
                .child(
                    text(entry.title.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );

    if !entry.detail.trim().is_empty() {
        card = card.child(
            text(entry.detail.clone())
                .pl(px(19.0))
                .text_size(px(11.0))
                .text_color(theme.fg_secondary)
                .truncate(),
        );
    }

    card.child(
        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(4.0))
            .child(pill_button(
                locale.tr("Deny", "拒绝", "拒絕"),
                None,
                theme.surface_card,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    if is_remote {
                        b_deny.send(BotSpaceCommand::ResolveRemoteApproval {
                            bot_id: bid_deny.clone(),
                            local_approval_id: rid_deny.clone(),
                            response: PermissionResponseKind::Deny,
                        });
                    } else {
                        b_deny.send(BotSpaceCommand::ResolvePermission {
                            bot_id: bid_deny.clone(),
                            session_id: sid_deny.clone(),
                            request_id: rid_deny.clone(),
                            response: PermissionResponseKind::Deny,
                        });
                    }
                },
            ))
            .child(pill_button(
                locale.tr("Always", "始终允许", "始終允許"),
                None,
                theme.surface_card,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    if is_remote {
                        b_always.send(BotSpaceCommand::ResolveRemoteApproval {
                            bot_id: bid_always.clone(),
                            local_approval_id: rid_always.clone(),
                            response: PermissionResponseKind::AlwaysAllowForSession,
                        });
                    } else {
                        b_always.send(BotSpaceCommand::ResolvePermission {
                            bot_id: bid_always.clone(),
                            session_id: sid_always.clone(),
                            request_id: rid_always.clone(),
                            response: PermissionResponseKind::AlwaysAllowForSession,
                        });
                    }
                },
            ))
            .child(gradient_button(
                locale.tr("Allow", "允许执行", "允許執行"),
                Some(icons::check()),
                pal.grad_from,
                pal.grad_to,
                pal.bubble_fg,
                false,
                move || {
                    if is_remote {
                        b_allow.send(BotSpaceCommand::ResolveRemoteApproval {
                            bot_id: bid_allow.clone(),
                            local_approval_id: rid_allow.clone(),
                            response: PermissionResponseKind::Approve,
                        });
                    } else {
                        b_allow.send(BotSpaceCommand::ResolvePermission {
                            bot_id: bid_allow.clone(),
                            session_id: sid_allow.clone(),
                            request_id: rid_allow.clone(),
                            response: PermissionResponseKind::Approve,
                        });
                    }
                },
            )),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_unlinked_needs_you_row(
    entry: &BotNeedsYouEntry,
    bot_id: &BotId,
    code_family: &SharedString,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
) -> impl IntoElement {
    let time_label = format_short_relative_time(entry.created_at_ms, now_ms, locale);
    let b_jump = bridge.clone();
    let bid_jump = bot_id.clone();
    let sid_jump = entry.session_id.clone();

    let mut row = button()
        .on_press(move || {
            b_jump.send(BotSpaceCommand::SelectBotTopic {
                bot_id: bid_jump.clone(),
                session_id: sid_jump.clone(),
            });
        })
        .w_full()
        .h(px(30.0))
        .px(px(6.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            view()
                .w(px(16.0))
                .h(px(16.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(
                    svg(icons::alert_triangle())
                        .size(px(12.5))
                        .text_color(theme.warning),
                ),
        );

    if let Some(num_lbl) = entry.item_number.and_then(format_item_number_badge) {
        row = row.child(
            view()
                .w(px(28.0))
                .flex_shrink_0()
                .flex_row()
                .justify_end()
                .child(
                    text(num_lbl)
                        .font_family(code_family.clone())
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                ),
        );
    }

    row = row.child(
        text(entry.title.clone())
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    );

    if entry.unread {
        row = row.child(
            view()
                .size(px(6.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(theme.warning),
        );
    }
    if !time_label.is_empty() {
        row = row.child(
            text(time_label)
                .flex_shrink_0()
                .text_size(px(10.5))
                .text_color(theme.fg_muted),
        );
    }

    let mut wrap = view().w_full().gap(px(3.0)).child(row);
    if !entry.options.is_empty()
        && let Some(item_id) = entry.item_id.clone()
    {
        let mut opts = view()
            .w_full()
            .pl(px(28.0))
            .pb(px(3.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0));
        for opt in entry.options.iter().take(3) {
            let b_opt = bridge.clone();
            let bid_opt = bot_id.clone();
            let iid_opt = item_id.clone();
            let sid_opt = entry.session_id.clone();
            let title_opt = entry.title.clone();
            let text_opt = opt.clone();
            opts = opts.child(pill_button(
                opt.clone(),
                None,
                with_alpha(theme.warning, 0.14),
                with_alpha(theme.warning, 0.24),
                theme.warning,
                None,
                move || {
                    b_opt.send(BotSpaceCommand::ReplyNeedsYouItem {
                        bot_id: bid_opt.clone(),
                        item_id: iid_opt.clone(),
                        session_id: sid_opt.clone(),
                        item_title: title_opt.clone(),
                        reply_text: text_opt.clone(),
                    });
                },
            ));
        }
        wrap = wrap.child(opts);
    }
    wrap
}

#[allow(clippy::too_many_arguments)]
fn render_dense_item_row(
    item: &BotItem,
    linked_needs_you: Option<&BotNeedsYouEntry>,
    active_session_id: Option<&VibexSessionId>,
    home_session_id: Option<&VibexSessionId>,
    code_family: &SharedString,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    snooze_presets: &[super::home::LocalizedSnoozePreset],
    recompute_snooze_on_press: bool,
) -> impl IntoElement {
    let is_open = item.status.is_open();
    let is_snoozed = item.snoozed_until_ms.is_some_and(|until| until > now_ms);
    let is_unread = linked_needs_you.is_some_and(|e| e.unread);
    let has_quick_options = item
        .question
        .as_ref()
        .is_some_and(|q| !q.options.is_empty())
        || linked_needs_you.is_some_and(|e| !e.options.is_empty());
    let has_hover_preview = has_quick_options
        || item.question.is_some()
        || item
            .summary
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        || item.title.chars().count() > 28;

    let time_label = if sig.is_narrow() {
        String::new()
    } else if let Some(until_ms) = item.snoozed_until_ms.filter(|&u| u > now_ms) {
        format_wait_due_label_with_offset(until_ms, now_ms, tz_offset_minutes, locale)
    } else {
        format_short_relative_time(item.updated_at_ms, now_ms, locale)
    };

    let row_hovered = signal(false);
    let item_id_snooze_check = item.id.clone();
    let item_id_preview_check = item.id.clone();
    let item_id_enter = item.id.clone();
    let item_id_leave = item.id.clone();
    let item_id_open = item.id.clone();

    let num_col = view()
        .w(px(28.0))
        .flex_shrink_0()
        .flex_row()
        .justify_end()
        .child(
            text(format_item_number_badge(item.number).unwrap_or_else(|| "—".to_string()))
                .font_family(code_family.clone())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        );

    let main_hit = button()
        .on_press(move || {
            sig.items_snooze_picker.set(None);
            sig.items_hover_preview.set(None);
            sig.item_detail_status_menu_open.set(false);
            sig.item_detail_snooze_menu_open.set(false);
            sig.route
                .set(BotInspectorRoute::ItemDetail(item_id_open.clone()));
        })
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .child(render_item_status_icon(item.status, pal, theme))
        .child(num_col)
        .child(
            text(item.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(if item.status == BotItemStatus::NeedsYou {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_open { theme.fg } else { theme.fg_muted })
                .truncate(),
        );

    // Trailing area: defaults to `[unread dot + relative/snooze time]`; swaps
    // in-place on hover to 3 crisp 22px action buttons (`Done`, `Snooze`, `Cancel`)
    // or `Reopen` for closed items.
    let bid_done = item.bot_id.clone();
    let iid_done = item.id.clone();
    let b_done = bridge.clone();

    let iid_snz_toggle = item.id.clone();

    let bid_cancel = item.bot_id.clone();
    let iid_cancel = item.id.clone();
    let b_cancel = bridge.clone();

    let bid_reopen = item.bot_id.clone();
    let iid_reopen = item.id.clone();
    let b_reopen = bridge.clone();

    let snooze_open_id = item_id_snooze_check.clone();
    let trailing_slot = dynamic(move || {
        let snooze_is_open = sig
            .items_snooze_picker
            .get()
            .as_ref()
            .is_some_and(|id| id == &snooze_open_id);
        let show_actions = row_hovered.get() || snooze_is_open;

        if show_actions {
            if is_open {
                let b_d = b_done.clone();
                let bid_d = bid_done.clone();
                let iid_d = iid_done.clone();
                let iid_s = iid_snz_toggle.clone();
                let b_c = b_cancel.clone();
                let bid_c = bid_cancel.clone();
                let iid_c = iid_cancel.clone();
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .child(icon_btn(
                        icons::check(),
                        22.0,
                        12.0,
                        theme.success,
                        with_alpha(theme.success, 0.16),
                        None,
                        move || {
                            sig.items_snooze_picker.set(None);
                            sig.items_hover_preview.set(None);
                            b_d.send(BotSpaceCommand::UpdateItemStatus {
                                bot_id: bid_d.clone(),
                                item_id: iid_d.clone(),
                                status: BotItemStatus::Done,
                            });
                        },
                    ))
                    .child(icon_btn(
                        icons::clock(),
                        22.0,
                        11.5,
                        if snooze_is_open {
                            theme.primary
                        } else {
                            theme.fg_secondary
                        },
                        theme.surface_hover,
                        snooze_is_open.then_some(theme.surface_active),
                        move || {
                            let cur = sig.items_snooze_picker.get_untracked();
                            if cur.as_ref() == Some(&iid_s) {
                                sig.items_snooze_picker.set(None);
                            } else {
                                sig.items_snooze_picker.set(Some(iid_s.clone()));
                            }
                        },
                    ))
                    .child(icon_btn(
                        icons::x_mark(),
                        22.0,
                        11.5,
                        theme.fg_muted,
                        with_alpha(theme.danger, 0.14),
                        None,
                        move || {
                            sig.items_snooze_picker.set(None);
                            sig.items_hover_preview.set(None);
                            b_c.send(BotSpaceCommand::UpdateItemStatus {
                                bot_id: bid_c.clone(),
                                item_id: iid_c.clone(),
                                status: BotItemStatus::Canceled,
                            });
                        },
                    ))
                    .into_element()
            } else {
                let b_r = b_reopen.clone();
                let bid_r = bid_reopen.clone();
                let iid_r = iid_reopen.clone();
                view()
                    .flex_shrink_0()
                    .child(icon_btn(
                        icons::undo_ccw(),
                        22.0,
                        11.5,
                        theme.fg_secondary,
                        theme.surface_hover,
                        None,
                        move || {
                            b_r.send(BotSpaceCommand::UpdateItemStatus {
                                bot_id: bid_r.clone(),
                                item_id: iid_r.clone(),
                                status: BotItemStatus::Working,
                            });
                        },
                    ))
                    .into_element()
            }
        } else {
            let mut meta = view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(5.0));
            if is_unread {
                meta = meta.child(view().size(px(6.0)).rounded_full().bg(theme.warning));
            }
            if !time_label.is_empty() {
                meta = meta.child(text(time_label.clone()).text_size(px(10.5)).text_color(
                    if is_snoozed {
                        theme.fg_secondary
                    } else {
                        theme.fg_muted
                    },
                ));
            }
            meta.into_element()
        }
    });

    let main_row = view()
        .w_full()
        .h(px(30.0))
        .px(px(5.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .transition_colors()
        .duration(110.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .on_mouse_enter(move |_ev: &MouseEvent| {
            row_hovered.set(true);
            if has_hover_preview {
                let next_seq = sig.items_hover_seq.get_untracked().wrapping_add(1);
                sig.items_hover_seq.set(next_seq);
                let target_id = item_id_enter.clone();
                set_timeout(Duration::from_millis(HOVER_PREVIEW_OPEN_MS), move || {
                    if sig.items_hover_seq.get_untracked() == next_seq {
                        sig.items_hover_preview.set(Some(target_id.clone()));
                    }
                });
            }
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            row_hovered.set(false);
            if has_hover_preview {
                let next_seq = sig.items_hover_seq.get_untracked().wrapping_add(1);
                sig.items_hover_seq.set(next_seq);
                let leaving_id = item_id_leave.clone();
                set_timeout(Duration::from_millis(HOVER_PREVIEW_CLOSE_MS), move || {
                    if sig.items_hover_seq.get_untracked() == next_seq
                        && sig.items_hover_preview.get_untracked().as_ref() == Some(&leaving_id)
                    {
                        sig.items_hover_preview.set(None);
                    }
                });
            }
        })
        .child(main_hit)
        .child(trailing_slot);

    // Lightweight inline Snooze preset popover triggered by clicking the clock icon
    let snooze_presets_owned: Vec<super::home::LocalizedSnoozePreset> = snooze_presets.to_vec();
    let bot_id_snz = item.bot_id.clone();
    let item_id_snz = item.id.clone();
    let b_snz_all = bridge.clone();
    let snooze_popover = when(
        move || {
            sig.items_snooze_picker
                .get()
                .as_ref()
                .is_some_and(|id| id == &item_id_snooze_check)
        },
        move || {
            let mut strip = view()
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .mt(px(2.0))
                .rounded(px(8.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Snooze until", "延后提醒至", "延後提醒至"))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted)
                        .pr(px(3.0)),
                );
            for preset in &snooze_presets_owned {
                let b_snz = b_snz_all.clone();
                let bid = bot_id_snz.clone();
                let iid = item_id_snz.clone();
                let preset_key = preset.key.clone();
                let until_ms = preset.until_ms;
                strip = strip.child(pill_button(
                    preset.label.clone(),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || {
                        let effective_until_ms = if recompute_snooze_on_press {
                            let press_now_ms = unix_timestamp_ms();
                            let press_tz = local_tz_offset_minutes_at(press_now_ms);
                            build_smart_snooze_presets(press_now_ms, press_tz)
                                .into_iter()
                                .find(|p| p.key == preset_key)
                                .map(|p| p.until_ms)
                                .unwrap_or_else(|| until_ms.max(press_now_ms + 3 * 3_600_000))
                        } else {
                            until_ms
                        };
                        sig.items_snooze_picker.set(None);
                        b_snz.send(BotSpaceCommand::SnoozeItem {
                            bot_id: bid.clone(),
                            item_id: iid.clone(),
                            until_ms: effective_until_ms,
                        });
                    },
                ));
            }
            strip
        },
    );

    // Delayed (~300ms) quick-preview / quick-answer card directly below the hovered row
    let item_for_preview = item.clone();
    let linked_ny_for_preview = linked_needs_you.cloned();
    let reply_sid =
        resolve_item_reply_session_id(item, linked_needs_you, active_session_id, home_session_id);
    let b_preview = bridge.clone();
    let hover_preview_card = when(
        move || {
            sig.items_hover_preview
                .get()
                .as_ref()
                .is_some_and(|id| id == &item_id_preview_check)
                && sig.items_snooze_picker.get().is_none()
        },
        move || {
            render_hover_quick_preview_card(
                &item_for_preview,
                linked_ny_for_preview.as_ref(),
                reply_sid.as_ref(),
                pal,
                theme,
                &b_preview,
                sig,
                locale,
            )
        },
    );

    view()
        .w_full()
        .child(main_row)
        .child(snooze_popover)
        .child(hover_preview_card)
}

#[allow(clippy::too_many_arguments)]
fn render_hover_quick_preview_card(
    item: &BotItem,
    linked_needs_you: Option<&BotNeedsYouEntry>,
    reply_session_id: Option<&VibexSessionId>,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    locale: BotSpaceLocale,
) -> impl IntoElement + use<> {
    let options: Vec<String> = item
        .question
        .as_ref()
        .filter(|q| !q.options.is_empty())
        .map(|q| q.options.clone())
        .or_else(|| {
            linked_needs_you
                .filter(|e| !e.options.is_empty())
                .map(|e| e.options.clone())
        })
        .unwrap_or_default();

    let question_prompt = item
        .question
        .as_ref()
        .map(|q| q.prompt.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            linked_needs_you
                .and_then(|e| e.question_detail.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        });

    let item_id_keep = item.id.clone();
    let item_id_leave = item.id.clone();
    let item_id_detail = item.id.clone();

    let mut card = view()
        .w_full()
        .mt(px(2.0))
        .mb(px(4.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(9.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(if item.status == BotItemStatus::NeedsYou {
            with_alpha(theme.warning, 0.34)
        } else {
            theme.border_subtle
        })
        .shadow_md()
        .gap(px(5.0))
        .on_mouse_enter(move |_ev: &MouseEvent| {
            // Cancel any pending leave hide while pointer is inside the quick card
            let next_seq = sig.items_hover_seq.get_untracked().wrapping_add(1);
            sig.items_hover_seq.set(next_seq);
            sig.items_hover_preview.set(Some(item_id_keep.clone()));
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            let next_seq = sig.items_hover_seq.get_untracked().wrapping_add(1);
            sig.items_hover_seq.set(next_seq);
            let leaving = item_id_leave.clone();
            set_timeout(Duration::from_millis(HOVER_PREVIEW_CLOSE_MS), move || {
                if sig.items_hover_seq.get_untracked() == next_seq
                    && sig.items_hover_preview.get_untracked().as_ref() == Some(&leaving)
                {
                    sig.items_hover_preview.set(None);
                }
            });
        })
        .child(
            text(item.title.clone())
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );

    if let Some(prompt) = question_prompt {
        card = card.child(
            text(prompt)
                .text_size(px(11.5))
                .text_color(theme.fg_secondary),
        );
    } else if let Some(summary) = item
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clamped: String = if summary.chars().count() > 160 {
            format!("{}…", summary.chars().take(160).collect::<String>())
        } else {
            summary.to_string()
        };
        card = card.child(
            text(clamped)
                .text_size(px(11.5))
                .text_color(theme.fg_secondary),
        );
    }

    // Validated PR chips inside preview
    let valid_prs: Vec<_> = item
        .linked_pr_refs
        .iter()
        .filter(|pr| pr.number > 0)
        .take(3)
        .collect();
    if !valid_prs.is_empty() {
        let mut pr_row = view().flex_row().flex_wrap().items_center().gap(px(4.0));
        for pr in valid_prs {
            let pr_label = format_pr_ref_badge(pr.number);
            if let Some(url) = validated_web_url(pr.url.as_deref()) {
                let b_pr = bridge.clone();
                pr_row = pr_row.child(pill_button(
                    pr_label,
                    Some(icons::external_link()),
                    with_alpha(theme.primary, 0.12),
                    with_alpha(theme.primary, 0.22),
                    theme.primary,
                    None,
                    move || b_pr.send(BotSpaceCommand::OpenExternalUrl(url.clone())),
                ));
            } else {
                pr_row = pr_row.child(badge_pill(
                    pr_label,
                    with_alpha(theme.primary, 0.11),
                    theme.primary,
                ));
            }
        }
        card = card.child(pr_row);
    }

    // Direct quick-answer option buttons when Bot asked a structured question
    if !options.is_empty()
        && let Some(sid) = reply_session_id.cloned()
    {
        let mut opt_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0));
        for (idx, opt) in options.iter().take(4).enumerate() {
            let b_opt = bridge.clone();
            let bid_opt = item.bot_id.clone();
            let iid_opt = item.id.clone();
            let sid_opt = sid.clone();
            let title_opt = item.title.clone();
            let reply_opt = opt.clone();
            let is_primary_opt = idx == 0;
            opt_row = opt_row.child(pill_button(
                opt.clone(),
                None,
                if is_primary_opt {
                    pal.soft_tint
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if is_primary_opt {
                    pal.accent
                } else {
                    theme.fg_secondary
                },
                None,
                move || {
                    sig.items_hover_preview.set(None);
                    b_opt.send(BotSpaceCommand::ReplyNeedsYouItem {
                        bot_id: bid_opt.clone(),
                        item_id: iid_opt.clone(),
                        session_id: sid_opt.clone(),
                        item_title: title_opt.clone(),
                        reply_text: reply_opt.clone(),
                    });
                },
            ));
        }
        card = card.child(opt_row);
    }

    card.child(
        view().w_full().flex_row().justify_end().child(
            button()
                .on_press(move || {
                    sig.items_hover_preview.set(None);
                    sig.route
                        .set(BotInspectorRoute::ItemDetail(item_id_detail.clone()));
                })
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(locale.tr("Open details", "查看详情", "檢視詳情"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.primary),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(11.0))
                        .text_color(theme.primary),
                ),
        ),
    )
}
