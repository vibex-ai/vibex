//! Direct-topic sublist & row rendering for Bots in the left sidebar:
//! - Replaces the ~45px "Main" text badge with a crisp leading house icon
//! - Removes permanent pencil/archive icon buttons in favor of a hover `⋯`
//!   trigger (plus right-click context menu)
//! - Automatically folds older (> 24h inactive) active subtopics beyond the top 4
//!   behind a stable "Show earlier N topics" toggle

use std::{collections::HashSet, sync::Arc};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotHomeSessionSummary, BotId, BotManagedSessionState,
    BotManagedSessionSummary, BotStatusSnapshot, BotWorkerSummary, VibexSessionId,
};

use crate::{
    bridge::{
        BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, OverlayDismissScope,
        RevealInspectorRequest, RevealInspectorTarget,
    },
    controls::{direct_topic_display_title, format_short_relative_time, icon_btn},
    icons,
    theme::{SpaceTheme, contrast_fg, scale_alpha, with_alpha},
};

use super::{
    BotSidebarSignals, BotTopicSort, SidebarContextMenuState, SidebarContextTarget,
    SidebarHoveredRow, partition_bot_topics, sort_bot_topic_refs,
};

pub(crate) const RECENT_ACTIVE_SUBTOPIC_LIMIT: usize = 4;
pub(crate) const OLDER_SUBTOPIC_THRESHOLD_MS: i64 = 24 * 60 * 60 * 1000;
pub(crate) const SIDEBAR_ACTIVE_WORKERS_LIMIT: usize = 3;
pub(crate) const SIDEBAR_MANAGED_SESSIONS_LIMIT: usize = 2;

/// Tree guide geometry aligned to the desktop Projects sidebar (`delegated_tree_guide_line`):
/// trunk centered beneath the 38px Bot avatar (`9px` card inset + `19px` half-avatar = `28px`),
/// soft `scale_alpha(theme.border, 0.70)` stroke, and `├─` / `└─` elbows into each 28px row.
const TREE_TRUNK_LEFT: f32 = 28.0;
const TREE_ELBOW_WIDTH: f32 = 10.0;
const TREE_CHILD_INDENT: f32 = 40.0;
const TREE_ARCHIVED_TRUNK_LEFT: f32 = 52.0;
const TREE_ARCHIVED_ELBOW_WIDTH: f32 = 10.0;
const TREE_ARCHIVED_CHILD_INDENT: f32 = 64.0;
const TREE_ROW_GAP: f32 = 2.0;
const TREE_ROW_HEIGHT: f32 = 28.0;

/// Bounded projection of a Bot's live delegated workers and managed project
/// sessions for the expanded left-sidebar tree, deduplicating any managed
/// session already surfaced as an active worker row.
#[derive(Debug, Clone)]
pub(crate) struct BotSidebarWorkSlice<'a> {
    pub workers: Vec<&'a BotWorkerSummary>,
    pub total_workers: usize,
    pub managed_sessions: Vec<&'a BotManagedSessionSummary>,
    pub total_managed_sessions: usize,
}

pub(crate) fn select_visible_bot_sidebar_work(
    status: &BotStatusSnapshot,
) -> BotSidebarWorkSlice<'_> {
    let total_workers = status.active_workers.len();
    let workers: Vec<&BotWorkerSummary> = status
        .active_workers
        .iter()
        .take(SIDEBAR_ACTIVE_WORKERS_LIMIT)
        .collect();
    let shown_worker_sids: HashSet<&VibexSessionId> = workers
        .iter()
        .filter_map(|worker| worker.child_session_id.as_ref())
        .collect();
    let eligible_managed: Vec<&BotManagedSessionSummary> = status
        .managed_sessions
        .iter()
        .filter(|ms| {
            !shown_worker_sids.contains(&ms.session_id)
                && (ms.custody_state == BotManagedSessionState::Controlled
                    || matches!(
                        ms.session_state,
                        AgentSessionState::Running | AgentSessionState::Initializing
                    ))
        })
        .collect();
    let total_managed_sessions = eligible_managed.len();
    let managed_sessions = eligible_managed
        .into_iter()
        .take(SIDEBAR_MANAGED_SESSIONS_LIMIT)
        .collect();
    BotSidebarWorkSlice {
        workers,
        total_workers,
        managed_sessions,
        total_managed_sessions,
    }
}

pub(crate) fn format_work_section_count(shown: usize, total: usize) -> String {
    if total > shown {
        format!("{shown}/{total}")
    } else {
        total.to_string()
    }
}

fn tree_guide_color(theme: SpaceTheme) -> Hsla {
    // Match GPUI Projects sidebar's `cx.theme().border.opacity(0.70)` using
    // multiplicative `scale_alpha` (never `with_alpha`, which overwrites alpha).
    scale_alpha(theme.border, 0.70)
}

fn wrap_tree_row(
    child: impl IntoElement,
    trunk_left: f32,
    elbow_width: f32,
    child_indent: f32,
    is_first: bool,
    is_last: bool,
    trunk_color: Hsla,
) -> AnyElement {
    let mid_y = TREE_ROW_HEIGHT * 0.5;
    let top_offset = if is_first { 0.0 } else { -TREE_ROW_GAP };
    let trunk_seg = if is_last {
        view()
            .absolute()
            .left(px(trunk_left))
            .top(px(top_offset))
            .w(px(1.0))
            .h(px(mid_y - top_offset + 0.5))
            .bg(trunk_color)
    } else {
        view()
            .absolute()
            .left(px(trunk_left))
            .top(px(top_offset))
            .bottom(px(0.0))
            .w(px(1.0))
            .bg(trunk_color)
    };
    let elbow_seg = view()
        .absolute()
        .left(px(trunk_left))
        .top(px(mid_y))
        .w(px(elbow_width))
        .h(px(1.0))
        .bg(trunk_color);

    view()
        .relative()
        .w_full()
        .pl(px(child_indent))
        .pr(px(4.0))
        .child(trunk_seg)
        .child(elbow_seg)
        .child(child)
        .into_element()
}

fn render_tree_section_header(
    label: impl Into<String>,
    count: impl Into<String>,
    trunk_color: Hsla,
    theme: SpaceTheme,
) -> AnyElement {
    let trunk_seg = view()
        .absolute()
        .left(px(TREE_TRUNK_LEFT))
        .top(px(-TREE_ROW_GAP))
        .bottom(px(0.0))
        .w(px(1.0))
        .bg(trunk_color);

    view()
        .relative()
        .w_full()
        .pl(px(TREE_CHILD_INDENT))
        .pr(px(4.0))
        .child(trunk_seg)
        .child(
            view()
                .w_full()
                .px(px(6.0))
                .pt(px(5.0))
                .pb(px(1.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(label.into())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(scale_alpha(theme.fg_muted, 0.85))
                        .truncate(),
                )
                .child(
                    text(count.into())
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(scale_alpha(theme.fg_muted, 0.70)),
                ),
        )
        .into_element()
}

/// Highest-priority live state among a Bot's non-archived subtopics, surfaced
/// beside the fold chevron when the Bot's topic tree is collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollapsedSubtopicStatus {
    None,
    Running,
    NeedsYou,
}

/// Evaluates whether any non-archived topic under a Bot currently needs user
/// attention or is actively running.
pub(crate) fn collapsed_subtopics_status(
    topics: &[BotHomeSessionSummary],
    is_online: bool,
    snap_sending_check: impl Fn(&VibexSessionId) -> bool,
) -> CollapsedSubtopicStatus {
    if !is_online {
        return CollapsedSubtopicStatus::None;
    }
    let mut has_running = false;
    for topic in topics {
        if topic.archived_at_ms.is_some() {
            continue;
        }
        if topic.pending_attention_count > 0 || matches!(topic.state, AgentSessionState::NeedsInput)
        {
            return CollapsedSubtopicStatus::NeedsYou;
        }
        if matches!(
            topic.state,
            AgentSessionState::Running | AgentSessionState::Initializing
        ) || snap_sending_check(&topic.session_id)
        {
            has_running = true;
        }
    }
    if has_running {
        CollapsedSubtopicStatus::Running
    } else {
        CollapsedSubtopicStatus::None
    }
}

/// Splits active non-home subtopics into `(visible_recent, folded_older)`.
///
/// Keeps up to 4 recent subtopics visible, plus any subtopic that is currently
/// selected, running, needing attention, or updated within the last 24 hours.
/// Remaining older subtopics (> 24h inactive beyond the top 4) fold behind a
/// stable "Show earlier N topics" toggle.
pub fn split_recent_and_older_subtopics<'a>(
    active_subtopics: &[&'a BotHomeSessionSummary],
    active_session_id: Option<&VibexSessionId>,
    now_ms: i64,
) -> (
    Vec<&'a BotHomeSessionSummary>,
    Vec<&'a BotHomeSessionSummary>,
) {
    if active_subtopics.len() <= RECENT_ACTIVE_SUBTOPIC_LIMIT {
        return (active_subtopics.to_vec(), Vec::new());
    }
    let mut recent = Vec::with_capacity(active_subtopics.len());
    let mut older = Vec::new();
    for (idx, &topic) in active_subtopics.iter().enumerate() {
        let is_selected = active_session_id == Some(&topic.session_id);
        let is_urgent = topic.pending_attention_count > 0
            || matches!(
                topic.state,
                AgentSessionState::Running
                    | AgentSessionState::Initializing
                    | AgentSessionState::NeedsInput
            );
        let is_recent_time = topic.updated_at_ms > 0
            && now_ms.saturating_sub(topic.updated_at_ms) <= OLDER_SUBTOPIC_THRESHOLD_MS;
        if idx < RECENT_ACTIVE_SUBTOPIC_LIMIT || is_selected || is_urgent || is_recent_time {
            recent.push(topic);
        } else {
            older.push(topic);
        }
    }
    (recent, older)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_topic_sublist(
    status: &BotStatusSnapshot,
    topics: &[BotHomeSessionSummary],
    active_session_id: Option<&VibexSessionId>,
    bot_is_selected: bool,
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    accent_col: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let (main_topic, mut active_subtopics, mut archived_subtopics) = partition_bot_topics(topics);
    let is_cloud_bot = status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
    let effective_topic_sort = if is_cloud_bot && snap.topic_sort_mode == BotTopicSort::Created {
        BotTopicSort::Updated
    } else {
        snap.topic_sort_mode
    };
    sort_bot_topic_refs(
        &mut active_subtopics,
        &status.bot.name,
        locale,
        effective_topic_sort,
    );
    sort_bot_topic_refs(
        &mut archived_subtopics,
        &status.bot.name,
        locale,
        effective_topic_sort,
    );
    let fallback_main = main_topic
        .is_none()
        .then(|| status.bot.home_session_id.clone())
        .flatten()
        .map(|home_session_id| BotHomeSessionSummary {
            bot_id: status.bot.id.clone(),
            session_id: home_session_id,
            title: String::new(),
            created_at_ms: status.bot.created_at_ms,
            updated_at_ms: status.bot.updated_at_ms,
            is_home: true,
            state: AgentSessionState::Idle,
            unread_count: u32::try_from(status.unread_count).unwrap_or(u32::MAX),
            pending_attention_count: status.needs_you.len() as u32,
            message_count: 0,
            preview: None,
            archived_at_ms: None,
            pending_context_reset_at_ms: None,
        });

    let (recent_subtopics, older_subtopics) =
        split_recent_and_older_subtopics(&active_subtopics, active_session_id, now_ms);
    let older_expanded = signals
        .expanded_older_topics_bots
        .get()
        .contains(&status.bot.id);

    let trunk_color = tree_guide_color(theme);
    let work = select_visible_bot_sidebar_work(status);

    enum TreeEntry {
        Row(AnyElement),
        Header(AnyElement),
    }

    let mut entries: Vec<TreeEntry> = Vec::new();

    if let Some(main) = main_topic.or(fallback_main.as_ref()) {
        entries.push(TreeEntry::Row(
            render_topic_row(
                &status.bot.id,
                main,
                bot_is_selected && active_session_id == Some(&main.session_id),
                snap,
                accent_col,
                locale,
                theme,
                bridge.clone(),
                signals,
            )
            .into_element(),
        ));
    }

    for topic in recent_subtopics {
        entries.push(TreeEntry::Row(
            render_topic_row(
                &status.bot.id,
                topic,
                bot_is_selected && active_session_id == Some(&topic.session_id),
                snap,
                accent_col,
                locale,
                theme,
                bridge.clone(),
                signals,
            )
            .into_element(),
        ));
    }

    if !older_subtopics.is_empty() {
        if older_expanded {
            for topic in &older_subtopics {
                entries.push(TreeEntry::Row(
                    render_topic_row(
                        &status.bot.id,
                        topic,
                        bot_is_selected && active_session_id == Some(&topic.session_id),
                        snap,
                        accent_col,
                        locale,
                        theme,
                        bridge.clone(),
                        signals,
                    )
                    .into_element(),
                ));
            }
        }
        let older_count = older_subtopics.len();
        let bid_older = status.bot.id.clone();
        let toggle_label = if older_expanded {
            locale
                .tr("Hide earlier topics", "收起更早的话题", "收起更早的話題")
                .to_string()
        } else {
            locale.tr_fmt(
                "Show {count} earlier topics",
                "展开更早的 {count} 个话题",
                "展開更早的 {count} 個話題",
                &[("count", older_count.to_string())],
            )
        };
        entries.push(TreeEntry::Row(
            button()
                .on_press(move || signals.toggle_bot_older_topics(&bid_older))
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(
                    svg(if older_expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(10.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(toggle_label)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .into_element(),
        ));
    }

    // Active background workers & managed project sessions appear above Archived
    // under quiet headers along the same soft tree trunk.
    if !work.workers.is_empty() {
        entries.push(TreeEntry::Header(render_tree_section_header(
            locale.tr("Background tasks", "后台任务", "背景任務"),
            format_work_section_count(work.workers.len(), work.total_workers),
            trunk_color,
            theme,
        )));

        for worker in work.workers {
            let title = if worker.title.trim().is_empty() {
                locale
                    .tr("Background worker", "后台任务", "背景任務")
                    .to_string()
            } else {
                worker.title.clone()
            };
            let ts = format_short_relative_time(worker.updated_at_ms, now_ms, locale);
            let b_open = bridge.clone();
            let child_sid = worker.child_session_id.clone();
            let bid_fallback = status.bot.id.clone();
            let worker_color = if worker.needs_attention {
                theme.warning
            } else {
                accent_col
            };
            let mut icon = svg(icons::cpu())
                .size(px(11.0))
                .flex_shrink_0()
                .text_color(worker_color);
            if !worker.human_controlled {
                icon = icon.animate_pulse();
            }

            let mut w_row = button()
                .on_press(move || {
                    signals.close_menus();
                    if let Some(sid) = &child_sid {
                        b_open.send(BotSpaceCommand::OpenWorkerSession(sid.clone()));
                    } else {
                        b_open.send(BotSpaceCommand::SelectBot(bid_fallback.clone()));
                        b_open.reveal_inspector(RevealInspectorRequest {
                            bot_id: bid_fallback.clone(),
                            target: RevealInspectorTarget::Activity,
                        });
                    }
                })
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(
                    view()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if worker.needs_attention {
                            theme.warning
                        } else {
                            theme.fg_secondary
                        })
                        .truncate(),
                );
            if !ts.is_empty() {
                w_row = w_row.child(
                    text(ts)
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .text_color(theme.fg_muted),
                );
            }
            entries.push(TreeEntry::Row(w_row.into_element()));
        }
    }

    if !work.managed_sessions.is_empty() {
        entries.push(TreeEntry::Header(render_tree_section_header(
            locale.tr("Managed sessions", "托管会话", "託管會話"),
            format_work_section_count(work.managed_sessions.len(), work.total_managed_sessions),
            trunk_color,
            theme,
        )));

        for ms in work.managed_sessions {
            let title = if ms.title.trim().is_empty() {
                ms.project_name.clone()
            } else {
                ms.title.clone()
            };
            let ts = format_short_relative_time(ms.updated_at_ms, now_ms, locale);
            let b_open = bridge.clone();
            let sid = ms.session_id.clone();
            let is_running = matches!(
                ms.session_state,
                AgentSessionState::Running | AgentSessionState::Initializing
            );
            let ms_color = if ms.needs_attention {
                theme.warning
            } else if is_running {
                accent_col
            } else {
                theme.fg_muted
            };
            let mut icon = svg(icons::terminal())
                .size(px(11.0))
                .flex_shrink_0()
                .text_color(ms_color);
            if is_running || ms.needs_attention {
                icon = icon.animate_pulse();
            }

            let mut ms_row = button()
                .on_press(move || {
                    signals.close_menus();
                    b_open.send(BotSpaceCommand::OpenWorkerSession(sid.clone()));
                })
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(
                    view()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if ms.needs_attention {
                            theme.warning
                        } else {
                            theme.fg_secondary
                        })
                        .truncate(),
                );
            if !ts.is_empty() {
                ms_row = ms_row.child(
                    text(ts)
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .text_color(theme.fg_muted),
                );
            }
            entries.push(TreeEntry::Row(ms_row.into_element()));
        }
    }

    let archived_expanded = !archived_subtopics.is_empty()
        && signals
            .expanded_archived_bots
            .get()
            .contains(&status.bot.id);
    if !archived_subtopics.is_empty() {
        let archived_count = archived_subtopics.len();
        let bid_arch_toggle = status.bot.id.clone();
        entries.push(TreeEntry::Row(
            button()
                .on_press(move || {
                    signals.expand_bot_topics(&bid_arch_toggle);
                    signals.toggle_bot_archived_topics(&bid_arch_toggle);
                })
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(
                    svg(if archived_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(10.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
                )
                .child(
                    svg(icons::archive())
                        .size(px(11.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr_fmt(
                        "Archived ({count})",
                        "已归档 ({count})",
                        "已封存 ({count})",
                        &[("count", archived_count.to_string())],
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted)
                    .truncate(),
                )
                .into_element(),
        ));
    }

    let total_entries = entries.len();
    let mut tree = view()
        .w_full()
        .pt(px(1.0))
        .pb(px(4.0))
        .gap(px(TREE_ROW_GAP));
    for (idx, entry) in entries.into_iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == total_entries;
        match entry {
            TreeEntry::Row(row_el) => {
                tree = tree.child(wrap_tree_row(
                    row_el,
                    TREE_TRUNK_LEFT,
                    TREE_ELBOW_WIDTH,
                    TREE_CHILD_INDENT,
                    is_first,
                    is_last,
                    trunk_color,
                ));
            }
            TreeEntry::Header(header_el) => {
                tree = tree.child(header_el);
            }
        }
    }

    if archived_expanded {
        let archived_total = archived_subtopics.len();
        for (idx, topic) in archived_subtopics.into_iter().enumerate() {
            let row_el = render_topic_row(
                &status.bot.id,
                topic,
                bot_is_selected && active_session_id == Some(&topic.session_id),
                snap,
                accent_col,
                locale,
                theme,
                bridge.clone(),
                signals,
            );
            tree = tree.child(wrap_tree_row(
                row_el,
                TREE_ARCHIVED_TRUNK_LEFT,
                TREE_ARCHIVED_ELBOW_WIDTH,
                TREE_ARCHIVED_CHILD_INDENT,
                idx == 0,
                idx + 1 == archived_total,
                trunk_color,
            ));
        }
    }

    tree
}

#[allow(clippy::too_many_arguments)]
fn render_topic_row(
    bot_id: &BotId,
    topic: &BotHomeSessionSummary,
    is_selected: bool,
    snap: &BotSpaceSnapshot,
    accent_col: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let is_archived = topic.archived_at_ms.is_some();
    let is_cloud_bot = snap
        .statuses
        .iter()
        .find(|s| &s.bot.id == bot_id)
        .is_some_and(|s| s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant);
    let is_renaming = !is_cloud_bot
        && signals
            .renaming_topic
            .get()
            .as_ref()
            .is_some_and(|(bid, sid)| bid == bot_id && sid == &topic.session_id);

    if is_renaming {
        let bid_submit = bot_id.clone();
        let sid_submit = topic.session_id.clone();
        let bid_save = bot_id.clone();
        let sid_save = topic.session_id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge;
        return view()
            .w_full()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(7.0))
            .bg(theme.sidebar_selected_card())
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(theme.sidebar_subtle_surface())
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(move || signals.renaming_topic_draft.get())
                            .placeholder(locale.tr("Topic name", "话题名称", "話題名稱"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                signals.renaming_topic_draft.set(v.to_string())
                            })
                            .on_key_press(move |key: &str| {
                                if key == "Escape" {
                                    signals.renaming_topic.set(None);
                                }
                            })
                            .on_submit(move |v: &str| {
                                let title = v.trim().to_string();
                                if !title.is_empty() {
                                    b_submit.send(BotSpaceCommand::RenameDirectTopic {
                                        bot_id: bid_submit.clone(),
                                        session_id: sid_submit.clone(),
                                        title,
                                    });
                                }
                                signals.renaming_topic.set(None);
                            }),
                    ),
            )
            .child(icon_btn(
                icons::check(),
                20.0,
                11.0,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let title = signals
                        .renaming_topic_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !title.is_empty() {
                        b_save.send(BotSpaceCommand::RenameDirectTopic {
                            bot_id: bid_save.clone(),
                            session_id: sid_save.clone(),
                            title,
                        });
                    }
                    signals.renaming_topic.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                20.0,
                11.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_topic.set(None),
            ));
    }

    let is_running = matches!(
        topic.state,
        AgentSessionState::Running | AgentSessionState::Initializing
    ) || snap.is_sending_session(&topic.session_id);
    let has_attention =
        topic.pending_attention_count > 0 || matches!(topic.state, AgentSessionState::NeedsInput);
    let bot_name = snap
        .statuses
        .iter()
        .find(|s| &s.bot.id == bot_id)
        .map(|s| s.bot.name.as_str())
        .unwrap_or("");
    let display_title = direct_topic_display_title(topic, bot_name, locale);

    // Fixed 14px leading lane: crisp house icon for Main topic, status dot for subtopics.
    let leading_indicator: AnyElement = if topic.is_home {
        let home_color = if has_attention {
            theme.warning
        } else if is_running {
            accent_col
        } else if is_selected {
            theme.primary
        } else {
            theme.fg_muted
        };
        let mut icon = svg(icons::home()).size(px(11.5)).text_color(home_color);
        if has_attention || is_running {
            icon = icon.animate_pulse();
        }
        view()
            .w(px(14.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(icon)
            .into_element()
    } else {
        let dot_color = if is_archived {
            with_alpha(theme.fg_muted, 0.35)
        } else if has_attention {
            theme.warning
        } else if is_running {
            accent_col
        } else {
            with_alpha(theme.fg_muted, 0.45)
        };
        let mut dot = view()
            .size(px(if is_archived { 5.0 } else { 6.0 }))
            .rounded_full()
            .bg(dot_color);
        if !is_archived && (has_attention || is_running) {
            dot = dot.animate_pulse();
        }
        view()
            .w(px(14.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(dot)
            .into_element()
    };

    let hover_key = SidebarHoveredRow::Topic {
        bot_id: bot_id.clone(),
        session_id: topic.session_id.clone(),
    };
    let hover_key_memo = hover_key.clone();
    let hover_key_enter = hover_key.clone();
    let hover_key_move = hover_key.clone();
    let hover_key_leave = hover_key;
    let row_hovered = computed(move || signals.is_row_hovered(&hover_key_memo));
    let bid_select = bot_id.clone();
    let sid_select = topic.session_id.clone();
    let b_select = bridge.clone();
    let bid_ctx = bot_id.clone();
    let sid_ctx = topic.session_id.clone();
    let bid_ctx_bg = bot_id.clone();
    let sid_ctx_bg = topic.session_id.clone();
    let bid_ctx_vis = bot_id.clone();
    let sid_ctx_vis = topic.session_id.clone();
    let bid_more = bot_id.clone();
    let sid_more = topic.session_id.clone();
    let b_ctx = bridge.clone();
    let b_more = bridge;

    let mut row = view()
        .w_full()
        .h(px(TREE_ROW_HEIGHT))
        .px(px(6.0))
        .rounded(px(7.0))
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Topic { bot_id, session_id },
                        ..
                    }) if bot_id == &bid_ctx_bg && session_id == &sid_ctx_bg
                )
            });
            if is_selected {
                theme.sidebar_control_active()
            } else if is_ctx || row_hovered.get() {
                theme.sidebar_hover_surface()
            } else {
                Hsla::transparent_black()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .on_mouse_enter(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_enter.clone()))
        .on_mouse_move(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_move.clone()))
        .on_mouse_leave(move |_ev: &MouseEvent| signals.clear_hovered_row_if(&hover_key_leave));
    let can_open_topic_menu = !is_cloud_bot || !topic.is_home;
    if can_open_topic_menu {
        row = row.on_context_menu(move |ev: &ContextMenuEvent| {
            signals.cancel_drag();
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
            signals.create_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Topic {
                    bot_id: bid_ctx.clone(),
                    session_id: sid_ctx.clone(),
                },
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        });
    }

    if !is_selected {
        row = row.hover(move |st| st.bg(theme.sidebar_hover_surface()));
    }

    let mut hit = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            signals.expand_bot_topics(&bid_select);
            b_select.send(BotSpaceCommand::SelectBotTopic {
                bot_id: bid_select.clone(),
                session_id: sid_select.clone(),
            });
        })
        .child(leading_indicator)
        .child(
            text(display_title)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_weight(if is_selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_archived {
                    theme.fg_muted
                } else if is_selected {
                    theme.fg
                } else {
                    theme.fg_secondary
                })
                .truncate(),
        );

    if has_attention {
        let badge_text = if topic.pending_attention_count > 0 {
            topic.pending_attention_count.to_string()
        } else {
            "!".to_string()
        };
        hit = hit.child(
            view()
                .flex_shrink_0()
                .min_w(px(15.0))
                .h(px(15.0))
                .px(px(4.0))
                .rounded_full()
                .bg(theme.warning)
                .items_center()
                .justify_center()
                .child(
                    text(badge_text)
                        .text_size(px(8.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.warning)),
                ),
        );
    }

    if topic.unread_count > 0 {
        hit = hit.child(
            view()
                .flex_shrink_0()
                .min_w(px(15.0))
                .h(px(15.0))
                .px(px(4.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(topic.unread_count.to_string())
                        .text_size(px(8.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    let more_trigger = when(
        move || {
            can_open_topic_menu
                && (row_hovered.get()
                    || signals.context_menu.with(|m| {
                        matches!(
                            m,
                            Some(SidebarContextMenuState {
                                target: SidebarContextTarget::Topic { bot_id, session_id },
                                ..
                            }) if bot_id == &bid_ctx_vis && session_id == &sid_ctx_vis
                        )
                    }))
        },
        move || {
            let bid_m = bid_more.clone();
            let sid_m = sid_more.clone();
            let b_m = b_more.clone();
            view()
                .on_press(move |ev: &PressEvent| {
                    signals.cancel_drag();
                    b_m.dismiss_overlays(OverlayDismissScope::Main);
                    signals.filter_menu_open.set(false);
                    signals.create_menu_open.set(false);
                    signals.context_menu.set(Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Topic {
                            bot_id: bid_m.clone(),
                            session_id: sid_m.clone(),
                        },
                        x: ev.page_position.x.0,
                        y: ev.page_position.y.0,
                        delete_armed: false,
                    }));
                })
                .size(px(18.0))
                .flex_shrink_0()
                .rounded(px(5.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(
                    svg(icons::more_horizontal())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                )
        },
    );

    row.child(hit).child(more_trigger)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_mirrored_topic_sublist(
    runtime_id: &str,
    status: &BotStatusSnapshot,
    topics: &[BotHomeSessionSummary],
    active_session_id: Option<&VibexSessionId>,
    topic_sort: BotTopicSort,
    is_online: bool,
    now_ms: i64,
    accent_col: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let (main_topic, mut active_subtopics, _archived) = partition_bot_topics(topics);
    let is_cloud_bot = status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
    let effective_topic_sort = if is_cloud_bot && topic_sort == BotTopicSort::Created {
        BotTopicSort::Updated
    } else {
        topic_sort
    };
    sort_bot_topic_refs(
        &mut active_subtopics,
        &status.bot.name,
        locale,
        effective_topic_sort,
    );
    let (recent_subtopics, older_subtopics) =
        split_recent_and_older_subtopics(&active_subtopics, active_session_id, now_ms);
    let older_expanded = signals
        .expanded_older_topics_bots
        .get()
        .contains(&status.bot.id);

    let trunk_color = tree_guide_color(theme);
    let visible_topics: Vec<&BotHomeSessionSummary> = main_topic
        .into_iter()
        .chain(recent_subtopics)
        .chain(if older_expanded {
            older_subtopics.clone()
        } else {
            Vec::new()
        })
        .collect();

    let mut rows: Vec<AnyElement> = Vec::with_capacity(visible_topics.len() + 1);
    for topic in visible_topics {
        let display_title = direct_topic_display_title(topic, &status.bot.name, locale);
        let is_running = is_online
            && matches!(
                topic.state,
                AgentSessionState::Running | AgentSessionState::Initializing
            );
        let has_attention = is_online
            && (topic.pending_attention_count > 0
                || matches!(topic.state, AgentSessionState::NeedsInput));
        let leading: AnyElement = if topic.is_home {
            let color = if has_attention {
                theme.warning
            } else if is_running {
                accent_col
            } else {
                theme.fg_muted
            };
            view()
                .w(px(14.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(svg(icons::home()).size(px(11.5)).text_color(color))
                .into_element()
        } else {
            let dot_color = if has_attention {
                theme.warning
            } else if is_running {
                accent_col
            } else {
                with_alpha(theme.fg_muted, 0.45)
            };
            view()
                .w(px(14.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(view().size(px(5.5)).rounded_full().bg(dot_color))
                .into_element()
        };

        let rt_topic = runtime_id.to_string();
        let bid_topic = status.bot.id.clone();
        let sid_topic = topic.session_id.clone();
        let b_topic = bridge.clone();
        rows.push(
            button()
                .on_press(move || {
                    signals.close_menus();
                    b_topic.send(BotSpaceCommand::SelectScopedBotTopic {
                        runtime_id: rt_topic.clone(),
                        bot_id: bid_topic.clone(),
                        session_id: sid_topic.clone(),
                    });
                })
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(leading)
                .child(
                    text(display_title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                )
                .into_element(),
        );
    }

    if !older_subtopics.is_empty() {
        let older_count = older_subtopics.len();
        let bid_older = status.bot.id.clone();
        let toggle_label = if older_expanded {
            locale
                .tr("Hide earlier topics", "收起更早的话题", "收起更早的話題")
                .to_string()
        } else {
            locale.tr_fmt(
                "Show {count} earlier topics",
                "展开更早的 {count} 个话题",
                "展開更早的 {count} 個話題",
                &[("count", older_count.to_string())],
            )
        };
        rows.push(
            button()
                .on_press(move || signals.toggle_bot_older_topics(&bid_older))
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(
                    svg(if older_expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(10.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(toggle_label)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .into_element(),
        );
    }

    let total_rows = rows.len();
    let mut sublist = view()
        .w_full()
        .pt(px(1.0))
        .pb(px(4.0))
        .gap(px(TREE_ROW_GAP));
    for (idx, row_el) in rows.into_iter().enumerate() {
        sublist = sublist.child(wrap_tree_row(
            row_el,
            TREE_TRUNK_LEFT,
            TREE_ELBOW_WIDTH,
            TREE_CHILD_INDENT,
            idx == 0,
            idx + 1 == total_rows,
            trunk_color,
        ));
    }

    sublist
}
