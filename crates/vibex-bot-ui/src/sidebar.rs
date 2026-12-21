//! Left IM-first Bot & Group Room sidebar rendered in Native Shell (`nsh`).

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotAvatar, BotExecutionPolicy, BotExpressionState, BotHomeSessionSummary,
    BotId, BotRoomRecord, BotStatusSnapshot, VibexSessionId,
};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live_passive, bot_group_avatar},
    bridge::{
        BotRuntimeHealthTone, BotRuntimeSectionSnapshot, BotSidebarGroup,
        BotSidebarMultiInstanceMode, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale,
        BotSpaceSnapshot, BotSpaceViewTarget, OverlayDismissScope,
    },
    controls::{
        direct_topic_display_title, format_time_hm, icon_btn, is_default_bot_home_title,
        pill_button,
    },
    icons,
    theme::{SpaceTheme, bot_palette, contrast_fg, mix_hsla, scale_alpha, with_alpha},
};

const DRAG_ACTIVATION_PX: f32 = 6.0;

/// Sort mode for the Bot left sidebar (defaults to latest update / activity time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSidebarSort {
    #[default]
    Updated,
    Name,
}

/// Active pointer drag payload for moving one or more Bots between groups.
#[derive(Debug, Clone, PartialEq)]
pub struct BotDragPayload {
    pub bot_ids: Vec<BotId>,
    pub label: String,
    pub start_x: f32,
    pub start_y: f32,
    pub has_grouped_bot: bool,
}

/// Drop zone targeted during a Bot sidebar drag operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarDropTarget {
    Group(String),
    Ungrouped,
}

/// Active pointer drag payload for reordering multi-instance runtime sections
/// in the grouped Bots sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeSectionDragPayload {
    pub runtime_id: String,
    pub label: String,
    pub is_local: bool,
    pub is_online: bool,
    pub start_x: f32,
    pub start_y: f32,
}

/// Drop slot targeted while dragging a multi-instance runtime section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSectionDropTarget {
    pub runtime_id: String,
    pub after: bool,
}

/// Target of a right-click context menu in the Bot sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarContextTarget {
    Bot(BotId),
    Topic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    Room(String),
    Group(String),
    RuntimeSection(String),
    BlankArea,
}

/// Floating context menu placement and confirmation state.
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarContextMenuState {
    pub target: SidebarContextTarget,
    pub x: f32,
    pub y: f32,
    pub delete_armed: bool,
}

/// Persistent UI state owned by [`crate::BotSidebarRoot`] so search, filters,
/// sorting, drag-and-drop, context menus, multi-select, and inline
/// create/rename inputs stay intact across snapshot updates.
#[derive(Clone, Copy)]
pub struct BotSidebarSignals {
    pub search_query: Signal<String>,
    /// `0` = All, `1` = Direct Bots, `2` = Group Rooms.
    pub filter_tab: Signal<usize>,
    pub sort_mode: Signal<BotSidebarSort>,
    pub filter_menu_open: Signal<bool>,
    pub new_group_open: Signal<bool>,
    pub new_group_draft: Signal<String>,
    pub renaming_group_id: Signal<Option<String>>,
    pub renaming_group_draft: Signal<String>,
    pub renaming_bot_id: Signal<Option<BotId>>,
    pub renaming_bot_draft: Signal<String>,
    pub renaming_room_id: Signal<Option<String>>,
    pub renaming_room_draft: Signal<String>,
    pub renaming_topic: Signal<Option<(BotId, VibexSessionId)>>,
    pub renaming_topic_draft: Signal<String>,
    pub expanded_bots: Signal<HashSet<BotId>>,
    pub collapsed_bots: Signal<HashSet<BotId>>,
    pub expanded_archived_bots: Signal<HashSet<BotId>>,
    pub multi_select_mode: Signal<bool>,
    pub selected_bot_ids: Signal<Vec<BotId>>,
    pub selection_anchor: Signal<Option<BotId>>,
    pub batch_group_picker_open: Signal<bool>,
    pub batch_delete_armed: Signal<bool>,
    pub drag_payload: Signal<Option<BotDragPayload>>,
    pub drag_active: Signal<bool>,
    pub drag_cursor: Signal<(f32, f32)>,
    pub drop_target: Signal<Option<SidebarDropTarget>>,
    pub runtime_drag_payload: Signal<Option<RuntimeSectionDragPayload>>,
    pub runtime_drag_active: Signal<bool>,
    pub runtime_drop_target: Signal<Option<RuntimeSectionDropTarget>>,
    pub suppress_next_click: Signal<bool>,
    pub context_menu: Signal<Option<SidebarContextMenuState>>,
    pub sidebar_size: Signal<(f32, f32)>,
}

impl Default for BotSidebarSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl BotSidebarSignals {
    pub fn new() -> Self {
        Self {
            search_query: signal(String::new()),
            filter_tab: signal(0usize),
            sort_mode: signal(BotSidebarSort::Updated),
            filter_menu_open: signal(false),
            new_group_open: signal(false),
            new_group_draft: signal(String::new()),
            renaming_group_id: signal(None),
            renaming_group_draft: signal(String::new()),
            renaming_bot_id: signal(None),
            renaming_bot_draft: signal(String::new()),
            renaming_room_id: signal(None),
            renaming_room_draft: signal(String::new()),
            renaming_topic: signal(None),
            renaming_topic_draft: signal(String::new()),
            expanded_bots: signal(HashSet::new()),
            collapsed_bots: signal(HashSet::new()),
            expanded_archived_bots: signal(HashSet::new()),
            multi_select_mode: signal(false),
            selected_bot_ids: signal(Vec::new()),
            selection_anchor: signal(None),
            batch_group_picker_open: signal(false),
            batch_delete_armed: signal(false),
            drag_payload: signal(None),
            drag_active: signal(false),
            drag_cursor: signal((0.0_f32, 0.0_f32)),
            drop_target: signal(None),
            runtime_drag_payload: signal(None),
            runtime_drag_active: signal(false),
            runtime_drop_target: signal(None),
            suppress_next_click: signal(false),
            context_menu: signal(None),
            sidebar_size: signal((260.0_f32, 680.0_f32)),
        }
    }

    pub(crate) fn close_menus(&self) {
        if self.filter_menu_open.get_untracked() {
            self.filter_menu_open.set(false);
        }
        if self.context_menu.get_untracked().is_some() {
            self.context_menu.set(None);
        }
    }

    pub(crate) fn clear_renames(&self) {
        if self.renaming_group_id.get_untracked().is_some() {
            self.renaming_group_id.set(None);
        }
        if self.renaming_bot_id.get_untracked().is_some() {
            self.renaming_bot_id.set(None);
        }
        if self.renaming_room_id.get_untracked().is_some() {
            self.renaming_room_id.set(None);
        }
        if self.renaming_topic.get_untracked().is_some() {
            self.renaming_topic.set(None);
        }
    }

    fn expand_bot_topics(&self, bot_id: &BotId) {
        let mut collapsed = self.collapsed_bots.get_untracked();
        if collapsed.remove(bot_id) {
            self.collapsed_bots.set(collapsed);
        }
        let mut expanded = self.expanded_bots.get_untracked();
        if expanded.insert(bot_id.clone()) {
            self.expanded_bots.set(expanded);
        }
    }

    fn toggle_bot_topics(&self, bot_id: &BotId, currently_expanded: bool) {
        let mut expanded = self.expanded_bots.get_untracked();
        let mut collapsed = self.collapsed_bots.get_untracked();
        if currently_expanded {
            expanded.remove(bot_id);
            collapsed.insert(bot_id.clone());
        } else {
            collapsed.remove(bot_id);
            expanded.insert(bot_id.clone());
        }
        self.expanded_bots.set(expanded);
        self.collapsed_bots.set(collapsed);
    }

    fn toggle_bot_archived_topics(&self, bot_id: &BotId) {
        let mut set = self.expanded_archived_bots.get_untracked();
        if !set.remove(bot_id) {
            set.insert(bot_id.clone());
        }
        self.expanded_archived_bots.set(set);
    }

    fn exit_multi_select(&self) {
        self.multi_select_mode.set(false);
        self.selected_bot_ids.set(Vec::new());
        self.batch_group_picker_open.set(false);
        self.batch_delete_armed.set(false);
    }

    fn cancel_drag(&self) {
        if self.drag_payload.get_untracked().is_some() {
            self.drag_payload.set(None);
        }
        if self.drag_active.get_untracked() {
            self.drag_active.set(false);
        }
        if self.drop_target.get_untracked().is_some() {
            self.drop_target.set(None);
        }
        if self.runtime_drag_payload.get_untracked().is_some() {
            self.runtime_drag_payload.set(None);
        }
        if self.runtime_drag_active.get_untracked() {
            self.runtime_drag_active.set(false);
        }
        if self.runtime_drop_target.get_untracked().is_some() {
            self.runtime_drop_target.set(None);
        }
    }
}

/// Resolves the ordered insertion slot when dragging `dragged_id` over
/// `target_id` in the multi-instance grouped Bots sidebar. Matches the desktop
/// Projects sidebar's `resolve_runtime_drop_target` rules so adjacent-neighbor
/// drags flip cleanly and no-op moves return `None`.
pub fn resolve_runtime_section_drop_target(
    visible_order: &[String],
    dragged_id: &str,
    target_id: &str,
    prefer_after: bool,
    allow_flip: bool,
) -> Option<RuntimeSectionDropTarget> {
    if dragged_id == target_id {
        return None;
    }
    let from = visible_order.iter().position(|id| id == dragged_id)?;
    let target = visible_order.iter().position(|id| id == target_id)?;
    let slot_is_noop = |after: bool| {
        let insert_at = if after { target + 1 } else { target };
        insert_at == from || insert_at == from + 1
    };
    if !slot_is_noop(prefer_after) {
        return Some(RuntimeSectionDropTarget {
            runtime_id: target_id.to_string(),
            after: prefer_after,
        });
    }
    if allow_flip && !slot_is_noop(!prefer_after) {
        return Some(RuntimeSectionDropTarget {
            runtime_id: target_id.to_string(),
            after: !prefer_after,
        });
    }
    None
}

/// Splits a Bot's direct topic summaries into `(pinned_main_topic, active_subtopics, archived_subtopics)`.
pub fn partition_bot_topics(
    topics: &[BotHomeSessionSummary],
) -> (
    Option<&BotHomeSessionSummary>,
    Vec<&BotHomeSessionSummary>,
    Vec<&BotHomeSessionSummary>,
) {
    let mut main_topic: Option<&BotHomeSessionSummary> = None;
    let mut active_subtopics: Vec<&BotHomeSessionSummary> = Vec::new();
    let mut archived_subtopics: Vec<&BotHomeSessionSummary> = Vec::new();
    for topic in topics {
        if topic.is_home {
            main_topic = Some(topic);
        } else if topic.archived_at_ms.is_some() {
            archived_subtopics.push(topic);
        } else {
            active_subtopics.push(topic);
        }
    }
    (main_topic, active_subtopics, archived_subtopics)
}

/// Determines whether a Bot's direct-topic tree is expanded in the left sidebar.
pub fn is_bot_topics_expanded(
    bot_id: &BotId,
    topics: &[BotHomeSessionSummary],
    active_session_id: Option<&VibexSessionId>,
    expanded: &HashSet<BotId>,
    collapsed: &HashSet<BotId>,
) -> bool {
    if collapsed.contains(bot_id) {
        return false;
    }
    if expanded.contains(bot_id) {
        return true;
    }
    let active_count = topics.iter().filter(|t| t.archived_at_ms.is_none()).count();
    active_count > 1
        || active_session_id
            .is_some_and(|sid| topics.iter().any(|t| &t.session_id == sid && !t.is_home))
}

/// Resolves the effective update/activity timestamp used to sort and display a Bot.
pub fn bot_activity_timestamp_ms(s: &BotStatusSnapshot, snap: &BotSpaceSnapshot) -> i64 {
    snap.bot_last_activity_ms
        .get(&s.bot.id)
        .copied()
        .unwrap_or(0)
        .max(s.bot.updated_at_ms)
}

/// Sorts Bot rows according to the active sidebar sort mode (defaults to latest activity).
pub fn sort_bots(bots: &mut [&BotStatusSnapshot], snap: &BotSpaceSnapshot, sort: BotSidebarSort) {
    match sort {
        BotSidebarSort::Updated => {
            bots.sort_by(|a, b| {
                bot_activity_timestamp_ms(b, snap)
                    .cmp(&bot_activity_timestamp_ms(a, snap))
                    .then_with(|| {
                        a.bot
                            .name
                            .to_ascii_lowercase()
                            .cmp(&b.bot.name.to_ascii_lowercase())
                    })
                    .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
            });
        }
        BotSidebarSort::Name => {
            bots.sort_by(|a, b| {
                a.bot
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.bot.name.to_ascii_lowercase())
                    .then_with(|| {
                        bot_activity_timestamp_ms(b, snap).cmp(&bot_activity_timestamp_ms(a, snap))
                    })
                    .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
            });
        }
    }
}

/// Sorts Group Rooms according to the active sidebar sort mode.
pub fn sort_rooms(rooms: &mut [&BotRoomRecord], sort: BotSidebarSort) {
    match sort {
        BotSidebarSort::Updated => {
            rooms.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| {
                        a.title
                            .to_ascii_lowercase()
                            .cmp(&b.title.to_ascii_lowercase())
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        BotSidebarSort::Name => {
            rooms.sort_by(|a, b| {
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
                    .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }
}

/// Maps a drop zone target to the `group_id` payload for [`BotSpaceCommand::AssignBotGroup`].
pub fn resolve_drop_group_id(target: &SidebarDropTarget) -> Option<String> {
    match target {
        SidebarDropTarget::Group(gid) => Some(gid.clone()),
        SidebarDropTarget::Ungrouped => None,
    }
}

/// Toggles `bot_id` inside a multi-select Bot ID list.
pub fn toggle_bot_selection(selected: &[BotId], bot_id: &BotId) -> Vec<BotId> {
    let mut next = selected.to_vec();
    if let Some(pos) = next.iter().position(|id| id == bot_id) {
        next.remove(pos);
    } else {
        next.push(bot_id.clone());
    }
    next
}

/// Selects the contiguous visible range between `anchor` and `target` inclusive.
pub fn select_bot_range(visible_order: &[BotId], anchor: &BotId, target: &BotId) -> Vec<BotId> {
    let Some(start) = visible_order.iter().position(|id| id == anchor) else {
        return vec![target.clone()];
    };
    let Some(end) = visible_order.iter().position(|id| id == target) else {
        return vec![target.clone()];
    };
    let (lo, hi) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    visible_order[lo..=hi].to_vec()
}

/// Resolves which Bot IDs are carried when starting a drag on `bot_id`.
pub fn drag_payload_bot_ids(bot_id: &BotId, multi_select: bool, selected: &[BotId]) -> Vec<BotId> {
    if multi_select && selected.len() > 1 && selected.iter().any(|id| id == bot_id) {
        selected.to_vec()
    } else {
        vec![bot_id.clone()]
    }
}

/// Clamps a floating context menu inside the sidebar surface bounds.
pub fn clamp_menu_position(
    x: f32,
    y: f32,
    menu_w: f32,
    menu_h: f32,
    surface_w: f32,
    surface_h: f32,
) -> (f32, f32) {
    let margin = 8.0_f32;
    let max_x = (surface_w - menu_w - margin).max(margin);
    let max_y = (surface_h - menu_h - margin).max(margin);
    (x.clamp(margin, max_x), y.clamp(margin, max_y))
}

enum FavoriteEntry<'a> {
    Bot(&'a BotStatusSnapshot),
    Room(&'a BotRoomRecord),
}

impl<'a> FavoriteEntry<'a> {
    fn name(&self) -> &str {
        match self {
            Self::Bot(s) => &s.bot.name,
            Self::Room(r) => &r.title,
        }
    }
}

fn render_inline_tag_pill(tag: &str, theme: SpaceTheme, compact: bool) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .max_w(px(if compact { 82.0 } else { 96.0 }))
        .px(px(if compact { 5.5 } else { 6.0 }))
        .py(px(if compact { 1.0 } else { 1.5 }))
        .rounded(px(5.0))
        .bg(theme.surface_subtle)
        .child(
            text(tag.to_string())
                .text_size(px(if compact { 10.0 } else { 10.5 }))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
}

fn render_section_label(label: &str, theme: SpaceTheme) -> impl IntoElement {
    view().w_full().px(px(8.0)).pt(px(8.0)).pb(px(3.0)).child(
        text(label.to_string())
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_muted),
    )
}

fn render_menu_divider(theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .h(px(1.0))
        .my(px(4.0))
        .bg(theme.border_subtle)
}

#[allow(clippy::too_many_arguments)]
fn render_menu_row(
    label: impl Into<String>,
    icon: Option<nsh_core::element::ImageSrc>,
    checked: bool,
    danger: bool,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let fg = if danger { theme.danger } else { theme.fg };
    let hover_bg = if danger {
        with_alpha(theme.danger, 0.12)
    } else {
        theme.surface_hover
    };
    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg));

    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(7.0));
    if let Some(ic) = icon {
        left = left.child(
            svg(ic)
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(if danger {
                    theme.danger
                } else if checked {
                    theme.primary
                } else {
                    theme.fg_muted
                }),
        );
    }
    left = left.child(
        text(label.into())
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(12.0))
            .font_weight(if checked {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate(),
    );

    row = row.child(left);
    if checked {
        row = row.child(
            svg(icons::check())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.primary),
        );
    }
    row
}

#[allow(clippy::too_many_arguments)]
fn render_favorite_tile(
    entry: &FavoriteEntry<'_>,
    snap: &BotSpaceSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
    single_hero: bool,
) -> impl IntoElement {
    let is_selected = match (entry, &snap.target) {
        (FavoriteEntry::Bot(s), BotSpaceViewTarget::Bot(id)) => &s.bot.id == id,
        (FavoriteEntry::Room(r), BotSpaceViewTarget::Room(id)) => &r.id == id,
        _ => false,
    };
    let cmd = match entry {
        FavoriteEntry::Bot(s) => BotSpaceCommand::SelectBot(s.bot.id.clone()),
        FavoriteEntry::Room(r) => BotSpaceCommand::SelectRoom(r.id.clone()),
    };
    let ctx_target = match entry {
        FavoriteEntry::Bot(s) => SidebarContextTarget::Bot(s.bot.id.clone()),
        FavoriteEntry::Room(r) => SidebarContextTarget::Room(r.id.clone()),
    };

    let (unread, is_working, needs_attention, ring_col, soft_tint, tag_label) = match entry {
        FavoriteEntry::Bot(s) => {
            let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
            (
                s.unread_count,
                matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty(),
                !s.needs_you.is_empty(),
                pal.accent,
                pal.soft_tint,
                snap.bot_tags.get(&s.bot.id).cloned(),
            )
        }
        FavoriteEntry::Room(r) => (
            snap.room_unread_counts.get(&r.id).copied().unwrap_or(0),
            false,
            false,
            theme.primary,
            theme.surface_active,
            None,
        ),
    };

    let tile_bg = if is_selected {
        soft_tint
    } else {
        theme.sidebar_bg
    };

    let bot_av_size = if single_hero { 58.0 } else { 48.0 };
    let room_av_size = if single_hero { 52.0 } else { 44.0 };

    let avatar_node = match entry {
        FavoriteEntry::Bot(s) => view().child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            s.expression,
            bot_av_size,
            theme.dark,
            false,
            avatar_clock,
        )),
        FavoriteEntry::Room(r) => {
            let members: Vec<(BotAvatar, BotExpressionState)> = r
                .member_bot_ids
                .iter()
                .filter_map(|id| status_by_id.get(id))
                .take(3)
                .map(|s| (s.bot.avatar.clone(), s.expression))
                .collect();
            view().child(bot_group_avatar(
                &members,
                room_av_size,
                tile_bg,
                theme.dark,
            ))
        }
    };

    let mut avatar_frame = view().relative().child(avatar_node);
    if unread > 0 {
        avatar_frame = avatar_frame.child(
            view()
                .absolute()
                .top(px(0.0))
                .right(px(0.0))
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(4.0))
                .rounded_full()
                .bg(theme.success)
                .border(px(1.5))
                .border_color(tile_bg)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    } else if is_working || needs_attention {
        let dot_col = if needs_attention {
            theme.warning
        } else {
            ring_col
        };
        avatar_frame = avatar_frame.child(
            view()
                .absolute()
                .bottom(px(2.0))
                .right(px(2.0))
                .size(px(10.0))
                .rounded_full()
                .bg(dot_col)
                .border(px(2.0))
                .border_color(tile_bg)
                .animate_pulse(),
        );
    }

    let b_ctx = bridge.clone();
    let ctx_target_bg = ctx_target.clone();
    let ctx_target_border = ctx_target.clone();
    let mut tile = view()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            bridge.send(cmd.clone());
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: ctx_target.clone(),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .px(px(if single_hero { 18.0 } else { 6.0 }))
        .py(px(if single_hero { 10.0 } else { 7.0 }))
        .rounded(px(16.0))
        .border_1()
        .border_color(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(m, Some(SidebarContextMenuState { target, .. }) if *target == ctx_target_border)
            });
            if is_ctx {
                with_alpha(theme.fg, 0.16)
            } else {
                rgba(0x00000000).into()
            }
        })
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(m, Some(SidebarContextMenuState { target, .. }) if *target == ctx_target_bg)
            });
            if is_selected {
                soft_tint
            } else if is_ctx {
                theme.surface_hover
            } else {
                rgba(0x00000000).into()
            }
        })
        .items_center()
        .gap(px(4.0))
        .cursor_pointer()
        .transition_all()
        .duration(150.0)
        .ease_out()
        .hover(move |s| s.bg(theme.surface_hover).scale(1.03))
        .active(|s| s.scale(0.96));

    if !single_hero {
        tile = tile.w(px(80.0)).min_w(px(0.0));
    }

    tile = tile.child(avatar_frame).child(
        text(entry.name().to_string())
            .max_w(px(if single_hero { 180.0 } else { 74.0 }))
            .text_size(px(if single_hero { 13.0 } else { 11.5 }))
            .font_weight(if is_selected || single_hero {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if is_selected || single_hero {
                theme.fg
            } else {
                theme.fg_secondary
            })
            .truncate(),
    );

    if let Some(tag) = tag_label {
        tile = tile.child(render_inline_tag_pill(&tag, theme, !single_hero));
    }

    tile
}

#[allow(clippy::too_many_arguments)]
fn render_bot_row(
    s: &BotStatusSnapshot,
    snap: &BotSpaceSnapshot,
    visible_bot_order: Arc<Vec<BotId>>,
    valid_group_ids: &HashSet<&str>,
    multi_select_active: bool,
    selected_set: &HashSet<&BotId>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let is_renaming = signals.renaming_bot_id.get().as_ref() == Some(&s.bot.id);
    if is_renaming {
        let draft = signals.renaming_bot_draft.get();
        let bid_submit = s.bot.id.clone();
        let bid_save = s.bot.id.clone();
        let desc_submit = s.bot.description.clone();
        let desc_save = s.bot.description.clone();
        let tile_color = s.bot.avatar.tile_color;
        let reply_style = s.bot.reply_style;
        let autonomy_preset = s.bot.autonomy_preset;
        let delegate_code_work =
            matches!(s.bot.execution_policy, BotExecutionPolicy::DelegateCodeWork);
        let b_submit = bridge.clone();
        let b_save = bridge;

        return view()
            .w_full()
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(12.0))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(bot_avatar_live_passive(
                s.bot.id.as_str(),
                &s.bot.avatar,
                s.expression,
                32.0,
                theme.dark,
                false,
                avatar_clock,
            ))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_subtle)
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(draft)
                            .placeholder(locale.tr("Bot name…", "Bot 名称…", "Bot 名稱…"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| signals.renaming_bot_draft.set(v.to_string()))
                            .on_submit(move |v: &str| {
                                let name = v.trim().to_string();
                                if !name.is_empty() {
                                    b_submit.send(BotSpaceCommand::UpdateBotProfile {
                                        bot_id: bid_submit.clone(),
                                        name,
                                        description: desc_submit.clone(),
                                        custom_silhouette: None,
                                        tile_color,
                                        reply_style,
                                        autonomy_preset,
                                        delegate_code_work,
                                    });
                                }
                                signals.renaming_bot_id.set(None);
                            }),
                    ),
            )
            .child(icon_btn(
                icons::check(),
                24.0,
                12.0,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let name = signals
                        .renaming_bot_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        b_save.send(BotSpaceCommand::UpdateBotProfile {
                            bot_id: bid_save.clone(),
                            name,
                            description: desc_save.clone(),
                            custom_silhouette: None,
                            tile_color,
                            reply_style,
                            autonomy_preset,
                            delegate_code_work,
                        });
                    }
                    signals.renaming_bot_id.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                24.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_bot_id.set(None),
            ));
    }

    let is_active_chat = matches!(&snap.target, BotSpaceViewTarget::Bot(id) if id == &s.bot.id);
    let is_multi_checked = selected_set.contains(&s.bot.id);
    let is_highlighted = if multi_select_active {
        is_multi_checked
    } else {
        is_active_chat
    };
    let row_bg = if multi_select_active && is_multi_checked {
        theme.surface_active
    } else if is_active_chat {
        theme.surface_card
    } else {
        theme.sidebar_bg
    };
    let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
    let needs_item = s.needs_you.first();
    let (preview_text, preview_is_attention) = if let Some(n) = needs_item {
        let label = locale.tr_fmt(
            "Needs you · {title}",
            "待确认 · {title}",
            "待確認 · {title}",
            &[("title", n.title.clone())],
        );
        (label, true)
    } else {
        let txt = snap
            .bot_previews
            .get(&s.bot.id)
            .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
            .or_else(|| {
                if s.bot.description.trim().is_empty() {
                    None
                } else {
                    Some(s.bot.description.clone())
                }
            })
            .unwrap_or_else(|| {
                locale
                    .tr("Ready to chat", "随时可以对话", "隨時可以對話")
                    .to_string()
            });
        (txt, false)
    };
    let is_working =
        matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty();
    let is_paused = s.bot.paused;
    let unread = s.unread_count;
    let accent_col = pal.accent;
    let tag_label = snap.bot_tags.get(&s.bot.id).cloned();

    let mut av_box = view()
        .relative()
        .flex_shrink_0()
        .child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            s.expression,
            40.0,
            theme.dark,
            false,
            avatar_clock,
        ));
    if is_working || preview_is_attention || is_paused {
        let dot_color = if preview_is_attention {
            theme.warning
        } else if is_working {
            pal.accent
        } else {
            theme.fg_muted
        };
        let mut dot = view()
            .absolute()
            .bottom(px(0.0))
            .right(px(0.0))
            .size(px(9.5))
            .rounded_full()
            .bg(dot_color)
            .border(px(1.8))
            .border_color(row_bg);
        if is_working || preview_is_attention {
            dot = dot.animate_pulse();
        }
        av_box = av_box.child(dot);
    }

    let activity_ts_ms = bot_activity_timestamp_ms(s, snap);
    let ts_label = if activity_ts_ms > 0 {
        format_time_hm(activity_ts_ms)
    } else {
        String::new()
    };
    let has_ts = !ts_label.is_empty();
    let topics = snap.topics_for_bot(&s.bot.id);
    let active_session_id = snap.active_session_id_for(&s.bot.id);
    let expanded_bots = signals.expanded_bots.get();
    let collapsed_bots = signals.collapsed_bots.get();
    let topics_expanded = !multi_select_active
        && is_bot_topics_expanded(
            &s.bot.id,
            topics,
            active_session_id.as_ref(),
            &expanded_bots,
            &collapsed_bots,
        );
    let has_subtopics = topics.iter().any(|t| !t.is_home);
    let active_subtopic_count = topics
        .iter()
        .filter(|t| !t.is_home && t.archived_at_ms.is_none())
        .count();

    let bot_id_press = s.bot.id.clone();
    let bot_id_down = s.bot.id.clone();
    let bot_id_ctx = s.bot.id.clone();
    let bot_id_ctx_bg = s.bot.id.clone();
    let bot_id_ctx_border = s.bot.id.clone();
    let b_ctx = bridge.clone();
    let b_select = bridge.clone();
    let bot_name_drag = s.bot.name.clone();
    let active_target_bot_id = match &snap.target {
        BotSpaceViewTarget::Bot(id) => Some(id.clone()),
        _ => None,
    };
    let grouped_bot_ids: HashSet<BotId> = snap
        .bot_group_assignments
        .iter()
        .filter(|(_, gid)| valid_group_ids.contains(gid.as_str()))
        .map(|(bid, _)| bid.clone())
        .collect();

    let mut row = view()
        .on_context_menu(move |ev: &ContextMenuEvent| {
            signals.cancel_drag();
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Bot(bot_id_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .w_full()
        .px(px(9.0))
        .py(px(7.5))
        .rounded(px(12.0))
        .border_1()
        .border_color(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Bot(id),
                        ..
                    }) if id == &bot_id_ctx_border
                )
            });
            if is_ctx {
                with_alpha(theme.fg, 0.16)
            } else {
                rgba(0x00000000).into()
            }
        })
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Bot(id),
                        ..
                    }) if id == &bot_id_ctx_bg
                )
            });
            if is_highlighted {
                row_bg
            } else if is_ctx {
                theme.surface_hover
            } else {
                rgba(0x00000000).into()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .transition_all()
        .duration(130.0)
        .ease_out();

    if is_highlighted {
        row = row.shadow_2xs();
    } else {
        row = row.hover(move |s| s.bg(theme.surface_hover));
    }

    let mut main_hit = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .active(|s| s.scale(0.99))
        .on_press_down(move |ev: &PressEvent| {
            let cur_multi = signals.multi_select_mode.get_untracked();
            let cur_selected = signals.selected_bot_ids.get_untracked();
            let bot_ids = drag_payload_bot_ids(&bot_id_down, cur_multi, &cur_selected);
            let has_grouped_bot = bot_ids.iter().any(|id| grouped_bot_ids.contains(id));
            let label = if bot_ids.len() > 1 {
                locale.tr_fmt(
                    "{count} bots",
                    "{count} 个 Bot",
                    "{count} 個 Bot",
                    &[("count", bot_ids.len().to_string())],
                )
            } else {
                bot_name_drag.clone()
            };
            signals.drag_payload.set(Some(BotDragPayload {
                bot_ids,
                label,
                start_x: ev.page_position.x.0,
                start_y: ev.page_position.y.0,
                has_grouped_bot,
            }));
            signals
                .drag_cursor
                .set((ev.page_position.x.0, ev.page_position.y.0));
        })
        .on_press(move |ev: &PressEvent| {
            if signals.suppress_next_click.get_untracked() {
                signals.suppress_next_click.set(false);
                return;
            }
            signals.close_menus();
            signals.batch_delete_armed.set(false);

            let is_shift = ev.modifiers.shift;
            let is_toggle_mod = ev.modifiers.cmd || ev.modifiers.ctrl;
            let cur_multi = signals.multi_select_mode.get_untracked();

            if is_shift {
                let anchor = signals
                    .selection_anchor
                    .get_untracked()
                    .or_else(|| active_target_bot_id.clone())
                    .unwrap_or_else(|| bot_id_press.clone());
                let range = select_bot_range(&visible_bot_order, &anchor, &bot_id_press);
                signals.multi_select_mode.set(true);
                signals.selected_bot_ids.set(range);
                signals.selection_anchor.set(Some(anchor));
            } else if is_toggle_mod || cur_multi {
                let cur_selected = signals.selected_bot_ids.get_untracked();
                let next = toggle_bot_selection(&cur_selected, &bot_id_press);
                signals.multi_select_mode.set(true);
                signals.selected_bot_ids.set(next);
                signals.selection_anchor.set(Some(bot_id_press.clone()));
            } else {
                signals.selection_anchor.set(Some(bot_id_press.clone()));
                b_select.send(BotSpaceCommand::SelectBot(bot_id_press.clone()));
            }
        });

    if multi_select_active {
        main_hit = main_hit.child(
            view()
                .flex_shrink_0()
                .size(px(18.0))
                .rounded_full()
                .bg(if is_multi_checked {
                    theme.primary
                } else {
                    theme.surface_subtle
                })
                .items_center()
                .justify_center()
                .child(when(
                    move || is_multi_checked,
                    move || {
                        svg(icons::check())
                            .size(px(11.0))
                            .text_color(theme.primary_fg)
                    },
                )),
        );
    }

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.5))
        .child(
            text(s.bot.name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(tag) = tag_label {
        name_cluster = name_cluster.child(render_inline_tag_pill(&tag, theme, false));
    }

    if is_paused {
        name_cluster = name_cluster.child(
            text(locale.tr("Paused", "已暂停", "已暫停"))
                .flex_shrink_0()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.warning),
        );
    }

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(name_cluster)
        .child(when(
            move || has_ts,
            move || {
                text(ts_label.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(if is_working {
                        accent_col
                    } else {
                        theme.fg_muted
                    })
            },
        ));

    let mut preview_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(preview_text)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_weight(if preview_is_attention {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if preview_is_attention {
                    theme.warning
                } else {
                    theme.fg_muted
                })
                .truncate(),
        );

    if unread > 0 {
        preview_row = preview_row.child(
            view()
                .flex_shrink_0()
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    main_hit = main_hit.child(av_box).child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(2.0))
            .child(title_row)
            .child(preview_row),
    );
    row = row.child(main_hit);

    if !multi_select_active {
        let bid_new_topic = s.bot.id.clone();
        let b_new_topic = bridge.clone();
        let bid_toggle = s.bot.id.clone();
        let mut actions = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(icon_btn(
                icons::plus(),
                20.0,
                11.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || {
                    signals.close_menus();
                    signals.expand_bot_topics(&bid_new_topic);
                    b_new_topic.send(BotSpaceCommand::CreateDirectTopic {
                        bot_id: bid_new_topic.clone(),
                        title: None,
                    });
                },
            ));

        if has_subtopics || is_active_chat || topics_expanded {
            actions = actions.child(
                button()
                    .on_press(move || {
                        signals.close_menus();
                        signals.toggle_bot_topics(&bid_toggle, topics_expanded);
                    })
                    .h(px(20.0))
                    .min_w(px(20.0))
                    .px(px(3.5))
                    .rounded(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .hover(move |st| st.bg(theme.surface_hover))
                    .child(when(
                        move || !topics_expanded && active_subtopic_count > 0,
                        move || {
                            text(active_subtopic_count.to_string())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted)
                        },
                    ))
                    .child(
                        svg(if topics_expanded {
                            icons::chevron_down()
                        } else {
                            icons::chevron_right()
                        })
                        .size(px(11.0))
                        .text_color(theme.fg_muted),
                    ),
            );
        }
        row = row.child(actions);
    }

    let mut container = view().w_full().gap(px(2.0)).child(row);
    if topics_expanded {
        container = container.child(render_bot_topic_sublist(
            s,
            topics,
            active_session_id.as_ref(),
            is_active_chat,
            snap,
            pal.accent,
            locale,
            theme,
            bridge,
            signals,
        ));
    }
    container
}

#[allow(clippy::too_many_arguments)]
fn render_bot_topic_sublist(
    status: &BotStatusSnapshot,
    topics: &[BotHomeSessionSummary],
    active_session_id: Option<&VibexSessionId>,
    bot_is_selected: bool,
    snap: &BotSpaceSnapshot,
    accent_col: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let (main_topic, active_subtopics, archived_subtopics) = partition_bot_topics(topics);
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

    let mut list = view()
        .w_full()
        .pl(px(20.0))
        .pr(px(4.0))
        .pb(px(3.0))
        .gap(px(2.0));

    if let Some(main) = main_topic.or(fallback_main.as_ref()) {
        list = list.child(render_topic_row(
            &status.bot.id,
            main,
            bot_is_selected && active_session_id == Some(&main.session_id),
            snap,
            accent_col,
            locale,
            theme,
            bridge.clone(),
            signals,
        ));
    }

    for topic in active_subtopics {
        list = list.child(render_topic_row(
            &status.bot.id,
            topic,
            bot_is_selected && active_session_id == Some(&topic.session_id),
            snap,
            accent_col,
            locale,
            theme,
            bridge.clone(),
            signals,
        ));
    }

    if !archived_subtopics.is_empty() {
        let archived_count = archived_subtopics.len();
        let archived_expanded = signals
            .expanded_archived_bots
            .get()
            .contains(&status.bot.id);
        let bid_arch_toggle = status.bot.id.clone();
        list = list.child(
            button()
                .on_press(move || signals.toggle_bot_archived_topics(&bid_arch_toggle))
                .w_full()
                .h(px(24.0))
                .px(px(7.0))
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
                    .text_color(theme.fg_muted),
                )
                .child(
                    svg(icons::archive())
                        .size(px(10.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr_fmt(
                        "Archived ({count})",
                        "已归档 ({count})",
                        "已封存 ({count})",
                        &[("count", archived_count.to_string())],
                    ))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted)
                    .truncate(),
                ),
        );

        if archived_expanded {
            for topic in archived_subtopics {
                list = list.child(render_topic_row(
                    &status.bot.id,
                    topic,
                    bot_is_selected && active_session_id == Some(&topic.session_id),
                    snap,
                    accent_col,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                ));
            }
        }
    }

    list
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
    let is_renaming = signals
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
            .py(px(3.5))
            .rounded(px(8.0))
            .bg(theme.surface_card)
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
                    .bg(theme.surface_subtle)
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

    let dot_color = if has_attention {
        theme.warning
    } else if is_running {
        accent_col
    } else if topic.is_home {
        theme.primary
    } else {
        with_alpha(theme.fg_muted, 0.5)
    };
    let mut dot = view()
        .flex_shrink_0()
        .size(px(6.5))
        .rounded_full()
        .bg(dot_color);
    if has_attention || is_running {
        dot = dot.animate_pulse();
    }

    let bid_select = bot_id.clone();
    let sid_select = topic.session_id.clone();
    let b_select = bridge.clone();
    let bid_ctx = bot_id.clone();
    let sid_ctx = topic.session_id.clone();
    let bid_ctx_bg = bot_id.clone();
    let sid_ctx_bg = topic.session_id.clone();
    let b_ctx = bridge.clone();

    let mut row = view()
        .w_full()
        .min_h(px(28.0))
        .px(px(7.0))
        .py(px(3.5))
        .rounded(px(8.0))
        .border_1()
        .border_color(if is_selected {
            with_alpha(theme.primary, 0.25)
        } else {
            rgba(0x00000000).into()
        })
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
                theme.surface_active
            } else if is_ctx {
                theme.surface_hover
            } else {
                rgba(0x00000000).into()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .on_context_menu(move |ev: &ContextMenuEvent| {
            signals.cancel_drag();
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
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

    if !is_selected {
        row = row.hover(move |st| st.bg(theme.surface_hover));
    }

    let mut hit = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            b_select.send(BotSpaceCommand::SelectBotTopic {
                bot_id: bid_select.clone(),
                session_id: sid_select.clone(),
            });
        })
        .child(dot)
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

    if topic.is_home {
        hit = hit.child(
            view()
                .flex_shrink_0()
                .px(px(4.5))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(theme.surface_subtle)
                .child(
                    text(locale.tr("Main", "主话题", "主話題"))
                        .text_size(px(9.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                ),
        );
    }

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

    let bid_rename = bot_id.clone();
    let sid_rename = topic.session_id.clone();
    let draft_init = if is_default_bot_home_title(&topic.title, bot_name) {
        String::new()
    } else {
        topic.title.trim().to_string()
    };
    let mut actions = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(1.5))
        .child(icon_btn(
            icons::edit_pencil(),
            18.0,
            10.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                signals.clear_renames();
                signals.renaming_topic_draft.set(draft_init.clone());
                signals
                    .renaming_topic
                    .set(Some((bid_rename.clone(), sid_rename.clone())));
            },
        ));

    if !topic.is_home {
        let bid_arch = bot_id.clone();
        let sid_arch = topic.session_id.clone();
        let b_arch = bridge;
        actions = actions.child(icon_btn(
            if is_archived {
                icons::undo_ccw()
            } else {
                icons::archive()
            },
            18.0,
            10.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                b_arch.send(BotSpaceCommand::ArchiveDirectTopic {
                    bot_id: bid_arch.clone(),
                    session_id: sid_arch.clone(),
                    archived: !is_archived,
                });
            },
        ));
    }

    row.child(hit).child(actions)
}

#[allow(clippy::too_many_arguments)]
fn render_room_row(
    r: &BotRoomRecord,
    snap: &BotSpaceSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let members: Vec<(BotAvatar, BotExpressionState)> = r
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let is_renaming = signals.renaming_room_id.get().as_deref() == Some(r.id.as_str());
    if is_renaming {
        let draft = signals.renaming_room_draft.get();
        let rid_submit = r.id.clone();
        let rid_save = r.id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge;

        return view()
            .w_full()
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(12.0))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(view().flex_shrink_0().child(bot_group_avatar(
                &members,
                34.0,
                theme.surface_card,
                theme.dark,
            )))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_subtle)
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(draft)
                            .placeholder(locale.tr("Group name…", "群聊名称…", "群聊名稱…"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                signals.renaming_room_draft.set(v.to_string())
                            })
                            .on_submit(move |v: &str| {
                                let title = v.trim().to_string();
                                if !title.is_empty() {
                                    b_submit.send(BotSpaceCommand::UpdateRoom {
                                        room_id: rid_submit.clone(),
                                        title: Some(title),
                                        lead_bot_id: None,
                                        sticky_bot_id: None,
                                        member_bot_ids: None,
                                        member_refs: None,
                                        reply_mode: None,
                                    });
                                }
                                signals.renaming_room_id.set(None);
                            }),
                    ),
            )
            .child(icon_btn(
                icons::check(),
                24.0,
                12.0,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let title = signals
                        .renaming_room_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !title.is_empty() {
                        b_save.send(BotSpaceCommand::UpdateRoom {
                            room_id: rid_save.clone(),
                            title: Some(title),
                            lead_bot_id: None,
                            sticky_bot_id: None,
                            member_bot_ids: None,
                            member_refs: None,
                            reply_mode: None,
                        });
                    }
                    signals.renaming_room_id.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                24.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_room_id.set(None),
            ));
    }

    let is_selected = matches!(&snap.target, BotSpaceViewTarget::Room(id) if id == &r.id);
    let row_bg = if is_selected {
        theme.surface_card
    } else {
        theme.sidebar_bg
    };

    let preview_text = snap
        .room_previews
        .get(&r.id)
        .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "{count} bots in group",
                "{count} 个 Bot 群聊",
                "{count} 個 Bot 群聊",
                &[("count", r.effective_member_refs().len().to_string())],
            )
        });
    let unread = snap.room_unread_counts.get(&r.id).copied().unwrap_or(0);
    let ts_label = if r.updated_at_ms > 0 {
        format_time_hm(r.updated_at_ms)
    } else {
        String::new()
    };
    let has_ts = !ts_label.is_empty();
    let room_id = r.id.clone();
    let room_id_ctx = r.id.clone();
    let room_id_bg = r.id.clone();
    let room_id_border = r.id.clone();
    let b_ctx = bridge.clone();

    let mut row = view()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            bridge.send(BotSpaceCommand::SelectRoom(room_id.clone()));
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.cancel_drag();
            signals.filter_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Room(room_id_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .w_full()
        .px(px(9.0))
        .py(px(7.5))
        .rounded(px(12.0))
        .border_1()
        .border_color(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Room(id),
                        ..
                    }) if *id == room_id_border
                )
            });
            if is_ctx {
                with_alpha(theme.fg, 0.16)
            } else {
                rgba(0x00000000).into()
            }
        })
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Room(id),
                        ..
                    }) if *id == room_id_bg
                )
            });
            if is_selected {
                theme.surface_card
            } else if is_ctx {
                theme.surface_hover
            } else {
                rgba(0x00000000).into()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .active(|s| s.scale(0.985));

    if is_selected {
        row = row.shadow_2xs();
    } else {
        row = row.hover(move |s| s.bg(theme.surface_hover));
    }

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(r.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(when(
            move || has_ts,
            move || {
                text(ts_label.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
            },
        ));

    let mut preview_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(preview_text)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if unread > 0 {
        preview_row = preview_row.child(
            view()
                .flex_shrink_0()
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    row.child(
        view()
            .flex_shrink_0()
            .child(bot_group_avatar(&members, 40.0, row_bg, theme.dark)),
    )
    .child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(2.0))
            .child(title_row)
            .child(preview_row),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_custom_group_header(
    group: &BotSidebarGroup,
    bot_count: usize,
    is_expanded: bool,
    is_drop_hovered: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let renaming_this = signals.renaming_group_id.get().as_deref() == Some(group.id.as_str());

    if renaming_this {
        let gid_submit = group.id.clone();
        let gid_save = group.id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge;
        let draft = signals.renaming_group_draft.get();
        return view()
            .w_full()
            .px(px(6.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_subtle)
                    .border_1()
                    .border_color(theme.primary)
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(draft)
                            .placeholder(locale.tr("Group name…", "分组名称…", "分組名稱…"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                signals.renaming_group_draft.set(v.to_string())
                            })
                            .on_submit(move |v: &str| {
                                let name = v.trim().to_string();
                                if !name.is_empty() {
                                    b_submit.send(BotSpaceCommand::RenameBotGroup {
                                        group_id: gid_submit.clone(),
                                        name,
                                    });
                                }
                                signals.renaming_group_id.set(None);
                            }),
                    ),
            )
            .child(icon_btn(
                icons::check(),
                22.0,
                12.0,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let name = signals
                        .renaming_group_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        b_save.send(BotSpaceCommand::RenameBotGroup {
                            group_id: gid_save.clone(),
                            name,
                        });
                    }
                    signals.renaming_group_id.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_group_id.set(None),
            ));
    }

    let gid_toggle = group.id.clone();
    let gid_ctx = group.id.clone();
    let gid_bg = group.id.clone();
    let gid_rename = group.id.clone();
    let gname_rename = group.name.clone();
    let gid_delete = group.id.clone();
    let b_ctx = bridge.clone();
    let b_toggle = bridge.clone();
    let b_delete = bridge;

    let label = if !is_expanded && bot_count > 0 {
        format!("{} · {bot_count}", group.name)
    } else {
        group.name.clone()
    };

    let mut header = view()
        .on_context_menu(move |ev: &ContextMenuEvent| {
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.cancel_drag();
            signals.filter_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Group(gid_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .w_full()
        .px(px(4.0))
        .pt(px(8.0))
        .pb(px(3.0))
        .rounded(px(8.0))
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Group(id),
                        ..
                    }) if *id == gid_bg
                )
            });
            if is_ctx {
                theme.surface_hover
            } else {
                rgba(0x00000000).into()
            }
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(
            button()
                .on_press(move || {
                    signals.close_menus();
                    b_toggle.send(BotSpaceCommand::ToggleBotGroupCollapsed {
                        group_id: gid_toggle.clone(),
                    });
                })
                .flex_1()
                .min_w(px(0.0))
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    svg(if is_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(11.0))
                    .flex_shrink_0()
                    .text_color(if is_drop_hovered {
                        theme.primary
                    } else {
                        theme.fg_muted
                    }),
                )
                .child(
                    text(label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_drop_hovered {
                            theme.fg
                        } else {
                            theme.fg_muted
                        })
                        .truncate(),
                ),
        );

    if is_drop_hovered {
        header = header.child(
            view()
                .flex_shrink_0()
                .px(px(6.0))
                .py(px(2.0))
                .rounded_full()
                .bg(with_alpha(theme.primary, 0.16))
                .child(
                    text(locale.tr("Drop here", "松开移入", "放開移入"))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.primary),
                ),
        );
    } else {
        header = header.child(
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(icon_btn(
                    icons::edit_pencil(),
                    20.0,
                    11.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        signals.clear_renames();
                        signals.renaming_group_draft.set(gname_rename.clone());
                        signals.renaming_group_id.set(Some(gid_rename.clone()));
                    },
                ))
                .child(icon_btn(
                    icons::trash(),
                    20.0,
                    11.0,
                    theme.fg_muted,
                    with_alpha(theme.danger, 0.12),
                    None,
                    move || {
                        b_delete.send(BotSpaceCommand::DeleteBotGroup {
                            group_id: gid_delete.clone(),
                        });
                    },
                )),
        );
    }

    header
}

fn create_room_command_for_selection(selected_ids: &[BotId]) -> Option<BotSpaceCommand> {
    let mut member_bot_ids = Vec::with_capacity(selected_ids.len());
    for id in selected_ids {
        if !member_bot_ids.iter().any(|existing| existing == id) {
            member_bot_ids.push(id.clone());
        }
    }
    let lead_bot_id = member_bot_ids.first().cloned()?;
    Some(BotSpaceCommand::CreateRoom {
        title: String::new(),
        member_bot_ids,
        member_refs: None,
        lead_bot_id: Some(lead_bot_id),
        reply_mode: None,
    })
}

fn render_multi_select_bar(
    snap: &BotSpaceSnapshot,
    selected_ids: &[BotId],
    visible_bot_ids: &[BotId],
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let selected_count = selected_ids.len();
    let all_visible_selected =
        !visible_bot_ids.is_empty() && visible_bot_ids.iter().all(|id| selected_ids.contains(id));
    let any_running = selected_ids.iter().any(|id| {
        snap.statuses
            .iter()
            .find(|s| &s.bot.id == id)
            .is_some_and(|s| !s.bot.paused)
    });
    let any_grouped = selected_ids
        .iter()
        .any(|id| snap.bot_group_assignments.contains_key(id));
    let group_picker_open = signals.batch_group_picker_open.get();
    let delete_armed = signals.batch_delete_armed.get();

    let all_visible_vec = visible_bot_ids.to_vec();
    let mut bar = view()
        .w_full()
        .p(px(8.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .gap(px(7.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(locale.tr_fmt(
                        "{count} selected",
                        "已选 {count} 个",
                        "已選 {count} 個",
                        &[("count", selected_count.to_string())],
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            button()
                                .on_press(move || {
                                    signals.batch_delete_armed.set(false);
                                    if all_visible_selected {
                                        signals.selected_bot_ids.set(Vec::new());
                                    } else {
                                        signals.selected_bot_ids.set(all_visible_vec.clone());
                                    }
                                })
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded_full()
                                .bg(theme.surface_subtle)
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    text(if all_visible_selected {
                                        locale.tr("Clear", "取消全选", "取消全選")
                                    } else {
                                        locale.tr("Select all", "全选", "全選")
                                    })
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || signals.exit_multi_select())
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded_full()
                                .bg(theme.surface_subtle)
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    text(locale.tr("Done", "完成", "完成"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg),
                                ),
                        ),
                ),
        );

    if selected_count > 0 {
        let sel_room = selected_ids.to_vec();
        let b_room = bridge.clone();
        let sel_pause = selected_ids.to_vec();
        let b_pause = bridge.clone();
        let sel_pin = selected_ids.to_vec();
        let b_pin = bridge.clone();
        let pinned_keys = snap.pinned_keys.clone();
        let all_pinned = selected_ids.iter().all(|id| {
            pinned_keys
                .iter()
                .any(|k| k == &format!("bot:{}", id.as_str()))
        });
        let sel_del = selected_ids.to_vec();
        let b_del = bridge.clone();

        let mut actions = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0))
            .child(pill_button(
                locale.tr("Create Group", "建立群聊", "建立群聊"),
                Some(icons::users()),
                with_alpha(theme.primary, 0.14),
                with_alpha(theme.primary, 0.24),
                theme.primary,
                None,
                move || {
                    if let Some(cmd) = create_room_command_for_selection(&sel_room) {
                        b_room.send(cmd);
                        signals.exit_multi_select();
                    }
                },
            ));

        if !snap.custom_groups.is_empty() || any_grouped {
            actions = actions.child(pill_button(
                locale.tr("Group", "分组", "分組"),
                Some(icons::folder()),
                if group_picker_open {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if group_picker_open {
                    theme.primary
                } else {
                    theme.fg_secondary
                },
                None,
                move || {
                    signals.batch_delete_armed.set(false);
                    signals
                        .batch_group_picker_open
                        .set(!signals.batch_group_picker_open.get_untracked());
                },
            ));
        }

        actions = actions
            .child(pill_button(
                if any_running {
                    locale.tr("Pause", "暂停", "暫停")
                } else {
                    locale.tr("Resume", "恢复", "恢復")
                },
                Some(if any_running {
                    icons::pause()
                } else {
                    icons::play()
                }),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    signals.batch_delete_armed.set(false);
                    for id in &sel_pause {
                        b_pause.send(BotSpaceCommand::SetBotPaused {
                            bot_id: id.clone(),
                            paused: any_running,
                        });
                    }
                },
            ))
            .child(pill_button(
                if all_pinned {
                    locale.tr("Unpin", "取消置顶", "取消置頂")
                } else {
                    locale.tr("Pin", "置顶", "置頂")
                },
                Some(icons::star(all_pinned)),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    signals.batch_delete_armed.set(false);
                    for id in &sel_pin {
                        let key = format!("bot:{}", id.as_str());
                        let is_pinned = pinned_keys.iter().any(|k| k == &key);
                        if all_pinned == is_pinned {
                            b_pin.send(BotSpaceCommand::TogglePin(key));
                        }
                    }
                },
            ))
            .child(pill_button(
                if delete_armed {
                    locale.tr_fmt(
                        "Confirm ({count})",
                        "确认删除 ({count})",
                        "確認刪除 ({count})",
                        &[("count", selected_count.to_string())],
                    )
                } else {
                    locale.tr("Delete", "删除", "刪除").to_string()
                },
                Some(icons::trash()),
                with_alpha(theme.danger, if delete_armed { 0.22 } else { 0.11 }),
                with_alpha(theme.danger, 0.26),
                theme.danger,
                None,
                move || {
                    if signals.batch_delete_armed.get_untracked() {
                        for id in &sel_del {
                            b_del.send(BotSpaceCommand::DeleteBot(id.clone()));
                        }
                        signals.exit_multi_select();
                    } else {
                        signals.batch_group_picker_open.set(false);
                        signals.batch_delete_armed.set(true);
                    }
                },
            ));

        bar = bar.child(actions);

        if group_picker_open {
            let mut picker = view()
                .w_full()
                .p(px(4.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .gap(px(2.0));
            for g in &snap.custom_groups {
                let gid = g.id.clone();
                let sel_move = selected_ids.to_vec();
                let b_move = bridge.clone();
                picker = picker.child(render_menu_row(
                    g.name.clone(),
                    Some(icons::folder()),
                    false,
                    false,
                    theme,
                    move || {
                        for id in &sel_move {
                            b_move.send(BotSpaceCommand::AssignBotGroup {
                                bot_id: id.clone(),
                                group_id: Some(gid.clone()),
                            });
                        }
                        signals.batch_group_picker_open.set(false);
                    },
                ));
            }
            if any_grouped {
                let sel_ungroup = selected_ids.to_vec();
                let b_ungroup = bridge;
                picker = picker.child(render_menu_row(
                    locale.tr("Remove from group", "移出分组", "移出分組"),
                    Some(icons::x_mark()),
                    false,
                    false,
                    theme,
                    move || {
                        for id in &sel_ungroup {
                            b_ungroup.send(BotSpaceCommand::AssignBotGroup {
                                bot_id: id.clone(),
                                group_id: None,
                            });
                        }
                        signals.batch_group_picker_open.set(false);
                    },
                ));
            }
            bar = bar.child(picker);
        }
    }

    bar
}

fn render_filter_menu_overlay(
    active_filter: usize,
    active_sort: BotSidebarSort,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let backdrop = view()
        .absolute()
        .inset(px(0.0))
        .on_press_down(move |_ev: &PressEvent| signals.filter_menu_open.set(false))
        .on_context_menu(move |_ev: &ContextMenuEvent| signals.filter_menu_open.set(false));

    let menu = view()
        .absolute()
        .top(px(40.0))
        .right(px(12.0))
        .z_index(1)
        .w(px(176.0))
        .p(px(6.0))
        .rounded(px(12.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.border)
        .shadow_xl()
        .gap(px(2.0))
        .on_press_down(|_ev: &PressEvent| {})
        .on_press(|_ev: &PressEvent| {})
        .on_context_menu(|_ev: &ContextMenuEvent| {})
        .child(
            view().px(px(8.0)).pt(px(2.0)).pb(px(4.0)).child(
                text(locale.tr("Show", "显示会话", "顯示會話"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            ),
        )
        .child(render_menu_row(
            locale.tr("All", "全部", "全部"),
            None,
            active_filter == 0,
            false,
            theme,
            move || {
                signals.filter_tab.set(0);
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Bots", "单聊", "單聊"),
            None,
            active_filter == 1,
            false,
            theme,
            move || {
                signals.filter_tab.set(1);
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Groups", "群聊", "群聊"),
            None,
            active_filter == 2,
            false,
            theme,
            move || {
                signals.filter_tab.set(2);
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_divider(theme))
        .child(
            view().px(px(8.0)).pt(px(2.0)).pb(px(4.0)).child(
                text(locale.tr("Sort by", "排序", "排序"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            ),
        )
        .child(render_menu_row(
            locale.tr("Updated", "更新时间", "更新時間"),
            None,
            active_sort == BotSidebarSort::Updated,
            false,
            theme,
            move || {
                signals.sort_mode.set(BotSidebarSort::Updated);
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Name", "名称", "名稱"),
            None,
            active_sort == BotSidebarSort::Name,
            false,
            theme,
            move || {
                signals.sort_mode.set(BotSidebarSort::Name);
                signals.filter_menu_open.set(false);
            },
        ));

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(30)
        .child(backdrop)
        .child(menu)
}

#[allow(clippy::too_many_arguments)]
fn render_context_menu_overlay(
    menu_state: &SidebarContextMenuState,
    snap: &BotSpaceSnapshot,
    selected_ids: &[BotId],
    multi_select_active: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let menu_w = 196.0_f32;
    let estimated_h = match &menu_state.target {
        SidebarContextTarget::Bot(_) => 252.0 + (snap.custom_groups.len() as f32) * 30.0,
        SidebarContextTarget::Topic { .. } => 86.0,
        SidebarContextTarget::Room(_) => 128.0,
        SidebarContextTarget::Group(_) => 126.0,
        SidebarContextTarget::RuntimeSection(_) => 236.0,
        SidebarContextTarget::BlankArea => 82.0,
    };
    let (sw, sh) = signals.sidebar_size.get_untracked();
    let (left_px, top_px) = clamp_menu_position(
        menu_state.x + 2.0,
        menu_state.y + 2.0,
        menu_w,
        estimated_h.min(sh - 16.0).max(82.0),
        sw.max(220.0),
        sh.max(240.0),
    );

    let backdrop = view()
        .absolute()
        .inset(px(0.0))
        .on_press_down(move |_ev: &PressEvent| signals.context_menu.set(None))
        .on_context_menu(move |_ev: &ContextMenuEvent| signals.context_menu.set(None));

    let mut card = view()
        .absolute()
        .left(px(left_px))
        .top(px(top_px))
        .z_index(1)
        .w(px(menu_w))
        .p(px(6.0))
        .rounded(px(12.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.border)
        .shadow_xl()
        .gap(px(2.0))
        .on_press_down(|_ev: &PressEvent| {})
        .on_press(|_ev: &PressEvent| {})
        .on_context_menu(|_ev: &ContextMenuEvent| {});

    match &menu_state.target {
        SidebarContextTarget::Bot(bot_id) => {
            let is_batch = multi_select_active
                && selected_ids.len() > 1
                && selected_ids.iter().any(|id| id == bot_id);

            if is_batch {
                let batch_ids = selected_ids.to_vec();
                let count = batch_ids.len();
                let any_running = batch_ids.iter().any(|id| {
                    snap.statuses
                        .iter()
                        .find(|s| &s.bot.id == id)
                        .is_some_and(|s| !s.bot.paused)
                });
                let any_grouped = batch_ids
                    .iter()
                    .any(|id| snap.bot_group_assignments.contains_key(id));

                card = card.child(
                    view().px(px(8.0)).pt(px(2.0)).pb(px(4.0)).child(
                        text(locale.tr_fmt(
                            "{count} bots selected",
                            "已选 {count} 个 Bot",
                            "已選 {count} 個 Bot",
                            &[("count", count.to_string())],
                        ))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                    ),
                );

                let b_room = bridge.clone();
                let ids_room = batch_ids.clone();
                card = card.child(render_menu_row(
                    locale.tr("Create Group", "建立群聊", "建立群聊"),
                    Some(icons::users()),
                    false,
                    false,
                    theme,
                    move || {
                        if let Some(cmd) = create_room_command_for_selection(&ids_room) {
                            b_room.send(cmd);
                            signals.exit_multi_select();
                        }
                        signals.context_menu.set(None);
                    },
                ));

                let b_pause = bridge.clone();
                let ids_pause = batch_ids.clone();
                card = card.child(render_menu_row(
                    if any_running {
                        locale.tr("Pause selected", "批量暂停", "批量暫停")
                    } else {
                        locale.tr("Resume selected", "批量恢复", "批量恢復")
                    },
                    Some(if any_running {
                        icons::pause()
                    } else {
                        icons::play()
                    }),
                    false,
                    false,
                    theme,
                    move || {
                        for id in &ids_pause {
                            b_pause.send(BotSpaceCommand::SetBotPaused {
                                bot_id: id.clone(),
                                paused: any_running,
                            });
                        }
                        signals.context_menu.set(None);
                    },
                ));

                if !snap.custom_groups.is_empty() || any_grouped {
                    card = card.child(render_menu_divider(theme));
                    for g in &snap.custom_groups {
                        let gid = g.id.clone();
                        let b_move = bridge.clone();
                        let ids_move = batch_ids.clone();
                        card = card.child(render_menu_row(
                            locale.tr_fmt(
                                "Move to {name}",
                                "移入「{name}」",
                                "移入「{name}」",
                                &[("name", g.name.clone())],
                            ),
                            Some(icons::folder()),
                            false,
                            false,
                            theme,
                            move || {
                                for id in &ids_move {
                                    b_move.send(BotSpaceCommand::AssignBotGroup {
                                        bot_id: id.clone(),
                                        group_id: Some(gid.clone()),
                                    });
                                }
                                signals.context_menu.set(None);
                            },
                        ));
                    }
                    if any_grouped {
                        let b_ungroup = bridge.clone();
                        let ids_ungroup = batch_ids.clone();
                        card = card.child(render_menu_row(
                            locale.tr("Remove from group", "移出分组", "移出分組"),
                            Some(icons::x_mark()),
                            false,
                            false,
                            theme,
                            move || {
                                for id in &ids_ungroup {
                                    b_ungroup.send(BotSpaceCommand::AssignBotGroup {
                                        bot_id: id.clone(),
                                        group_id: None,
                                    });
                                }
                                signals.context_menu.set(None);
                            },
                        ));
                    }
                }

                card = card.child(render_menu_divider(theme));
                card = card.child(render_menu_row(
                    locale.tr("Exit multi-select", "退出多选", "退出多選"),
                    Some(icons::list_checks()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.exit_multi_select();
                        signals.context_menu.set(None);
                    },
                ));

                let delete_armed = menu_state.delete_armed;
                let menu_clone = menu_state.clone();
                let b_del = bridge;
                card = card.child(render_menu_row(
                    if delete_armed {
                        locale.tr_fmt(
                            "Confirm delete ({count})",
                            "确认删除 ({count})",
                            "確認刪除 ({count})",
                            &[("count", count.to_string())],
                        )
                    } else {
                        locale
                            .tr("Delete selected", "批量删除", "批量刪除")
                            .to_string()
                    },
                    Some(icons::trash()),
                    false,
                    true,
                    theme,
                    move || {
                        if delete_armed {
                            for id in &batch_ids {
                                b_del.send(BotSpaceCommand::DeleteBot(id.clone()));
                            }
                            signals.exit_multi_select();
                            signals.context_menu.set(None);
                        } else {
                            let mut next = menu_clone.clone();
                            next.delete_armed = true;
                            signals.context_menu.set(Some(next));
                        }
                    },
                ));
            } else if let Some(status) = snap.statuses.iter().find(|s| &s.bot.id == bot_id) {
                let pin_key = format!("bot:{}", bot_id.as_str());
                let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
                let is_paused = status.bot.paused;
                let is_selected_in_multi = selected_ids.iter().any(|id| id == bot_id);
                let current_group = snap.bot_group_assignments.get(bot_id).cloned();

                let b_pin = bridge.clone();
                card = card.child(render_menu_row(
                    if is_pinned {
                        locale.tr("Unpin", "取消置顶", "取消置頂")
                    } else {
                        locale.tr("Pin to top", "置顶", "置頂")
                    },
                    Some(icons::star(is_pinned)),
                    false,
                    false,
                    theme,
                    move || {
                        b_pin.send(BotSpaceCommand::TogglePin(pin_key.clone()));
                        signals.context_menu.set(None);
                    },
                ));

                let bid_rename = bot_id.clone();
                let bname_rename = status.bot.name.clone();
                card = card.child(render_menu_row(
                    locale.tr("Rename Bot", "重命名 Bot", "重新命名 Bot"),
                    Some(icons::edit_pencil()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.clear_renames();
                        signals.renaming_bot_draft.set(bname_rename.clone());
                        signals.renaming_bot_id.set(Some(bid_rename.clone()));
                        signals.context_menu.set(None);
                    },
                ));

                let bid_multi = bot_id.clone();
                card = card.child(render_menu_row(
                    if !multi_select_active {
                        locale.tr("Multi-select", "多选", "多選")
                    } else if is_selected_in_multi {
                        locale.tr("Deselect", "取消选中", "取消選取")
                    } else {
                        locale.tr("Select", "选中此项", "選取此項")
                    },
                    Some(icons::list_checks()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.multi_select_mode.set(true);
                        let cur = signals.selected_bot_ids.get_untracked();
                        let next = toggle_bot_selection(&cur, &bid_multi);
                        signals.selected_bot_ids.set(next);
                        signals.selection_anchor.set(Some(bid_multi.clone()));
                        signals.context_menu.set(None);
                    },
                ));

                let b_topic = bridge.clone();
                let bid_topic = bot_id.clone();
                card = card.child(render_menu_row(
                    locale.tr("New topic", "新建话题", "新建話題"),
                    Some(icons::message_plus()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.expand_bot_topics(&bid_topic);
                        b_topic.send(BotSpaceCommand::CreateDirectTopic {
                            bot_id: bid_topic.clone(),
                            title: None,
                        });
                        signals.context_menu.set(None);
                    },
                ));

                let b_pause = bridge.clone();
                let bid_pause = bot_id.clone();
                card = card.child(render_menu_row(
                    if is_paused {
                        locale.tr("Resume", "恢复", "恢復")
                    } else {
                        locale.tr("Pause", "暂停", "暫停")
                    },
                    Some(if is_paused {
                        icons::play()
                    } else {
                        icons::pause()
                    }),
                    false,
                    false,
                    theme,
                    move || {
                        b_pause.send(BotSpaceCommand::SetBotPaused {
                            bot_id: bid_pause.clone(),
                            paused: !is_paused,
                        });
                        signals.context_menu.set(None);
                    },
                ));

                if !snap.custom_groups.is_empty() || current_group.is_some() {
                    card = card.child(render_menu_divider(theme));
                    for g in &snap.custom_groups {
                        let is_in_group = current_group.as_deref() == Some(g.id.as_str());
                        let gid = g.id.clone();
                        let bid_assign = bot_id.clone();
                        let b_assign = bridge.clone();
                        card = card.child(render_menu_row(
                            locale.tr_fmt(
                                "Move to {name}",
                                "移入「{name}」",
                                "移入「{name}」",
                                &[("name", g.name.clone())],
                            ),
                            Some(icons::folder()),
                            is_in_group,
                            false,
                            theme,
                            move || {
                                b_assign.send(BotSpaceCommand::AssignBotGroup {
                                    bot_id: bid_assign.clone(),
                                    group_id: Some(gid.clone()),
                                });
                                signals.context_menu.set(None);
                            },
                        ));
                    }
                    if current_group.is_some() {
                        let bid_ungroup = bot_id.clone();
                        let b_ungroup = bridge.clone();
                        card = card.child(render_menu_row(
                            locale.tr("Remove from group", "移出分组", "移出分組"),
                            Some(icons::x_mark()),
                            false,
                            false,
                            theme,
                            move || {
                                b_ungroup.send(BotSpaceCommand::AssignBotGroup {
                                    bot_id: bid_ungroup.clone(),
                                    group_id: None,
                                });
                                signals.context_menu.set(None);
                            },
                        ));
                    }
                }

                card = card.child(render_menu_divider(theme));
                let delete_armed = menu_state.delete_armed;
                let menu_clone = menu_state.clone();
                let bid_del = bot_id.clone();
                let b_del = bridge;
                card = card.child(render_menu_row(
                    if delete_armed {
                        locale.tr("Confirm delete?", "确认删除 Bot？", "確認刪除 Bot？")
                    } else {
                        locale.tr("Delete Bot", "删除 Bot", "刪除 Bot")
                    },
                    Some(icons::trash()),
                    false,
                    true,
                    theme,
                    move || {
                        if delete_armed {
                            b_del.send(BotSpaceCommand::DeleteBot(bid_del.clone()));
                            signals.context_menu.set(None);
                        } else {
                            let mut next = menu_clone.clone();
                            next.delete_armed = true;
                            signals.context_menu.set(Some(next));
                        }
                    },
                ));
            }
        }
        SidebarContextTarget::Topic { bot_id, session_id } => {
            if let Some(topic) = snap
                .topics_for_bot(bot_id)
                .iter()
                .find(|t| &t.session_id == session_id)
            {
                let is_archived = topic.archived_at_ms.is_some();
                let bot_name = snap
                    .statuses
                    .iter()
                    .find(|s| &s.bot.id == bot_id)
                    .map(|s| s.bot.name.as_str())
                    .unwrap_or("");
                let draft_init = if is_default_bot_home_title(&topic.title, bot_name) {
                    String::new()
                } else {
                    topic.title.trim().to_string()
                };
                let bid_rename = bot_id.clone();
                let sid_rename = session_id.clone();
                card = card.child(render_menu_row(
                    locale.tr("Rename topic", "重命名话题", "重新命名話題"),
                    Some(icons::edit_pencil()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.clear_renames();
                        signals.expand_bot_topics(&bid_rename);
                        signals.renaming_topic_draft.set(draft_init.clone());
                        signals
                            .renaming_topic
                            .set(Some((bid_rename.clone(), sid_rename.clone())));
                        signals.context_menu.set(None);
                    },
                ));

                if !topic.is_home {
                    let bid_arch = bot_id.clone();
                    let sid_arch = session_id.clone();
                    let b_arch = bridge;
                    card = card.child(render_menu_row(
                        if is_archived {
                            locale.tr("Restore topic", "恢复话题", "恢復話題")
                        } else {
                            locale.tr("Archive topic", "归档话题", "封存話題")
                        },
                        Some(if is_archived {
                            icons::undo_ccw()
                        } else {
                            icons::archive()
                        }),
                        false,
                        false,
                        theme,
                        move || {
                            b_arch.send(BotSpaceCommand::ArchiveDirectTopic {
                                bot_id: bid_arch.clone(),
                                session_id: sid_arch.clone(),
                                archived: !is_archived,
                            });
                            signals.context_menu.set(None);
                        },
                    ));
                }
            }
        }
        SidebarContextTarget::Room(room_id) => {
            let pin_key = format!("room:{room_id}");
            let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
            let b_pin = bridge.clone();
            card = card.child(render_menu_row(
                if is_pinned {
                    locale.tr("Unpin", "取消置顶", "取消置頂")
                } else {
                    locale.tr("Pin to top", "置顶", "置頂")
                },
                Some(icons::star(is_pinned)),
                false,
                false,
                theme,
                move || {
                    b_pin.send(BotSpaceCommand::TogglePin(pin_key.clone()));
                    signals.context_menu.set(None);
                },
            ));

            if let Some(room) = snap.rooms.iter().find(|r| &r.id == room_id) {
                let rid_rename = room.id.clone();
                let rtitle_rename = room.title.clone();
                card = card.child(render_menu_row(
                    locale.tr("Rename Group", "重命名群聊", "重新命名群聊"),
                    Some(icons::edit_pencil()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.clear_renames();
                        signals.renaming_room_draft.set(rtitle_rename.clone());
                        signals.renaming_room_id.set(Some(rid_rename.clone()));
                        signals.context_menu.set(None);
                    },
                ));
            }

            card = card.child(render_menu_divider(theme));
            let delete_armed = menu_state.delete_armed;
            let menu_clone = menu_state.clone();
            let rid_del = room_id.clone();
            let b_del = bridge;
            card = card.child(render_menu_row(
                if delete_armed {
                    locale.tr("Confirm delete?", "确认删除群聊？", "確認刪除群聊？")
                } else {
                    locale.tr("Delete Group", "删除群聊", "刪除群聊")
                },
                Some(icons::trash()),
                false,
                true,
                theme,
                move || {
                    if delete_armed {
                        b_del.send(BotSpaceCommand::DeleteRoom(rid_del.clone()));
                        signals.context_menu.set(None);
                    } else {
                        let mut next = menu_clone.clone();
                        next.delete_armed = true;
                        signals.context_menu.set(Some(next));
                    }
                },
            ));
        }
        SidebarContextTarget::Group(group_id) => {
            if let Some(group) = snap.custom_groups.iter().find(|g| &g.id == group_id) {
                let gid_toggle = group.id.clone();
                let b_toggle = bridge.clone();
                let is_collapsed = group.collapsed;
                card = card.child(render_menu_row(
                    if is_collapsed {
                        locale.tr("Expand group", "展开分组", "展開分組")
                    } else {
                        locale.tr("Collapse group", "折叠分组", "摺疊分組")
                    },
                    Some(if is_collapsed {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    }),
                    false,
                    false,
                    theme,
                    move || {
                        b_toggle.send(BotSpaceCommand::ToggleBotGroupCollapsed {
                            group_id: gid_toggle.clone(),
                        });
                        signals.context_menu.set(None);
                    },
                ));

                let gid_rename = group.id.clone();
                let gname_rename = group.name.clone();
                card = card.child(render_menu_row(
                    locale.tr("Rename group", "重命名分组", "重新命名分組"),
                    Some(icons::edit_pencil()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.clear_renames();
                        signals.renaming_group_draft.set(gname_rename.clone());
                        signals.renaming_group_id.set(Some(gid_rename.clone()));
                        signals.context_menu.set(None);
                    },
                ));

                card = card.child(render_menu_divider(theme));
                let gid_del = group.id.clone();
                let b_del = bridge;
                card = card.child(render_menu_row(
                    locale.tr("Delete group", "删除分组", "刪除分組"),
                    Some(icons::trash()),
                    false,
                    true,
                    theme,
                    move || {
                        b_del.send(BotSpaceCommand::DeleteBotGroup {
                            group_id: gid_del.clone(),
                        });
                        signals.context_menu.set(None);
                    },
                ));
            }
        }
        SidebarContextTarget::RuntimeSection(runtime_id) => {
            if let Some((section_idx, section)) = snap
                .runtime_sections
                .iter()
                .enumerate()
                .find(|(_, sec)| sec.runtime_id == *runtime_id)
            {
                let can_create = section.is_online;
                let can_move_top = section_idx > 0;
                let rt_new_bot = runtime_id.clone();
                let b_new_bot = bridge.clone();
                if can_create {
                    card = card.child(render_menu_row(
                        locale.tr(
                            "New Bot on this instance",
                            "在此实例新建 Bot",
                            "在此執行個體新建 Bot",
                        ),
                        Some(icons::plus()),
                        false,
                        false,
                        theme,
                        move || {
                            signals.context_menu.set(None);
                            b_new_bot.send(BotSpaceCommand::OpenCreateBotForRuntime {
                                runtime_id: rt_new_bot.clone(),
                            });
                        },
                    ));
                    let rt_new_group = runtime_id.clone();
                    let b_new_group = bridge.clone();
                    card = card.child(render_menu_row(
                        locale.tr(
                            "New group on this instance",
                            "在此实例新建群聊",
                            "在此執行個體新建群聊",
                        ),
                        Some(icons::users()),
                        false,
                        false,
                        theme,
                        move || {
                            signals.context_menu.set(None);
                            b_new_group.send(BotSpaceCommand::OpenNewGroupForRuntime {
                                runtime_id: rt_new_group.clone(),
                            });
                        },
                    ));
                }

                let rt_toggle = runtime_id.clone();
                let b_toggle = bridge.clone();
                card = card.child(render_menu_row(
                    if section.collapsed {
                        locale.tr("Expand", "展开分组", "展開分組")
                    } else {
                        locale.tr("Collapse", "折叠分组", "摺疊分組")
                    },
                    Some(if section.collapsed {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    }),
                    false,
                    false,
                    theme,
                    move || {
                        signals.context_menu.set(None);
                        b_toggle.send(BotSpaceCommand::ToggleRuntimeSectionCollapsed {
                            runtime_id: rt_toggle.clone(),
                        });
                    },
                ));

                card = card.child(render_menu_divider(theme));

                let rt_focus = runtime_id.clone();
                let b_focus = bridge.clone();
                card = card.child(render_menu_row(
                    locale.tr("Focus this instance", "仅看此实例", "僅看此執行個體"),
                    Some(icons::eye()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.context_menu.set(None);
                        b_focus.send(BotSpaceCommand::FocusRuntime {
                            runtime_id: rt_focus.clone(),
                        });
                    },
                ));

                let rt_details = runtime_id.clone();
                let b_details = bridge.clone();
                card = card.child(render_menu_row(
                    locale.tr("Instance details", "实例详情", "執行個體詳情"),
                    Some(icons::settings()),
                    false,
                    false,
                    theme,
                    move || {
                        signals.context_menu.set(None);
                        b_details.send(BotSpaceCommand::OpenRuntimeDetails {
                            runtime_id: rt_details.clone(),
                        });
                    },
                ));

                if !section.is_local {
                    let rt_conn = runtime_id.clone();
                    let b_conn = bridge.clone();
                    if !section.is_online || section.needs_attention_home_conflict {
                        card = card.child(render_menu_row(
                            locale.tr("Reconnect", "重新连接", "重新連線"),
                            Some(icons::refresh_cw()),
                            false,
                            false,
                            theme,
                            move || {
                                signals.context_menu.set(None);
                                b_conn.send(BotSpaceCommand::ReconnectRuntime {
                                    runtime_id: rt_conn.clone(),
                                });
                            },
                        ));
                    } else {
                        card = card.child(render_menu_row(
                            locale.tr("Disconnect", "断开连接", "中斷連線"),
                            Some(icons::x_mark()),
                            false,
                            false,
                            theme,
                            move || {
                                signals.context_menu.set(None);
                                b_conn.send(BotSpaceCommand::DisconnectRuntime {
                                    runtime_id: rt_conn.clone(),
                                });
                            },
                        ));
                    }
                }

                if can_move_top {
                    let rt_top = runtime_id.clone();
                    let b_top = bridge;
                    card = card.child(render_menu_row(
                        locale.tr("Move to top", "置顶此实例", "置頂此執行個體"),
                        Some(icons::arrow_up()),
                        false,
                        false,
                        theme,
                        move || {
                            signals.context_menu.set(None);
                            b_top.send(BotSpaceCommand::MoveRuntimeSectionToTop {
                                runtime_id: rt_top.clone(),
                            });
                        },
                    ));
                }
            }
        }
        SidebarContextTarget::BlankArea => {
            card = card.child(render_menu_row(
                locale.tr("Create group", "创建分组", "建立分組"),
                Some(icons::folder_plus()),
                false,
                false,
                theme,
                move || {
                    signals.context_menu.set(None);
                    signals.new_group_draft.set(String::new());
                    signals.new_group_open.set(true);
                },
            ));
            let b_room = bridge;
            card = card.child(render_menu_row(
                locale.tr("New group chat", "新建群聊", "新建群聊"),
                Some(icons::users()),
                false,
                false,
                theme,
                move || {
                    signals.context_menu.set(None);
                    b_room.send(BotSpaceCommand::OpenNewGroup);
                },
            ));
        }
    }

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(35)
        .child(backdrop)
        .child(card)
}

/// Independent overlay layer mounted as a sibling of `render_sidebar` inside
/// `BotSidebarRoot`, so live streaming snapshot ticks never rebuild or drop an
/// open filter popover or context menu mid-click.
pub(crate) fn render_sidebar_overlays(
    snapshot: Signal<BotSpaceSnapshot>,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement + use<> {
    dynamic(move || {
        let filter_open = signals.filter_menu_open.get();
        let active_menu = signals.context_menu.get();
        if !filter_open && active_menu.is_none() {
            return view().into_element();
        }
        let snap = snapshot.get_untracked();
        let theme = SpaceTheme::from_snapshot(&snap);
        let locale = snap.locale;
        let active_filter = signals.filter_tab.get_untracked().min(2);
        let active_sort = signals.sort_mode.get_untracked();
        let multi_select_active = signals.multi_select_mode.get_untracked();
        let valid_selected_ids: Vec<BotId> = signals
            .selected_bot_ids
            .get_untracked()
            .into_iter()
            .filter(|id| snap.statuses.iter().any(|s| &s.bot.id == id))
            .collect();

        let mut layer = view().absolute().inset(px(0.0)).z_index(30);
        if filter_open {
            layer = layer.child(render_filter_menu_overlay(
                active_filter,
                active_sort,
                locale,
                theme,
                signals,
            ));
        }
        if let Some(ref menu_state) = active_menu {
            layer = layer.child(render_context_menu_overlay(
                menu_state,
                &snap,
                &valid_selected_ids,
                multi_select_active,
                locale,
                theme,
                bridge.clone(),
                signals,
            ));
        }
        layer.into_element()
    })
}

fn section_bot_activity_timestamp_ms(
    s: &BotStatusSnapshot,
    section: &BotRuntimeSectionSnapshot,
) -> i64 {
    section
        .bot_last_activity_ms
        .get(&s.bot.id)
        .copied()
        .unwrap_or(0)
        .max(s.bot.updated_at_ms)
}

fn sort_section_bots(
    bots: &mut [&BotStatusSnapshot],
    section: &BotRuntimeSectionSnapshot,
    sort: BotSidebarSort,
) {
    match sort {
        BotSidebarSort::Updated => {
            bots.sort_by(|a, b| {
                section_bot_activity_timestamp_ms(b, section)
                    .cmp(&section_bot_activity_timestamp_ms(a, section))
                    .then_with(|| {
                        a.bot
                            .name
                            .to_ascii_lowercase()
                            .cmp(&b.bot.name.to_ascii_lowercase())
                    })
                    .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
            });
        }
        BotSidebarSort::Name => {
            bots.sort_by(|a, b| {
                a.bot
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.bot.name.to_ascii_lowercase())
                    .then_with(|| {
                        section_bot_activity_timestamp_ms(b, section)
                            .cmp(&section_bot_activity_timestamp_ms(a, section))
                    })
                    .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
            });
        }
    }
}

fn render_runtime_status_banner(
    section: &BotRuntimeSectionSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> Option<AnyElement> {
    let rt_id = section.runtime_id.clone();
    if section.needs_attention_home_conflict {
        return Some(
            button()
                .on_press(move || {
                    bridge.send(BotSpaceCommand::ConnectRuntime {
                        runtime_id: rt_id.clone(),
                    });
                })
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(with_alpha(
                    theme.warning,
                    if theme.dark { 0.16 } else { 0.11 },
                ))
                .hover(move |s| {
                    s.bg(with_alpha(
                        theme.warning,
                        if theme.dark { 0.22 } else { 0.16 },
                    ))
                })
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .cursor_pointer()
                .child(
                    view()
                        .size(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(theme.warning),
                )
                .child(
                    text(locale.tr(
                        "Remote home in use · click to choose",
                        "远端目录正在使用 · 点击选择",
                        "遠端目錄正在使用 · 點擊選擇",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.warning)
                    .truncate(),
                )
                .into_element(),
        );
    }

    if !section.is_online && !section.is_connecting {
        let offline_label = section
            .offline_relative_label
            .clone()
            .unwrap_or_else(|| locale.tr("Offline", "离线", "離線").to_string());
        return Some(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(6.5))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(offline_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(
                    button()
                        .on_press(move || {
                            bridge.send(BotSpaceCommand::ConnectRuntime {
                                runtime_id: rt_id.clone(),
                            });
                        })
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.surface_card)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(theme.surface_hover))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(
                            text(locale.tr("Reconnect", "重连", "重連"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        ),
                )
                .into_element(),
        );
    }

    None
}

#[allow(clippy::too_many_arguments)]
fn render_runtime_section_header(
    section: &BotRuntimeSectionSnapshot,
    total_items: usize,
    is_expanded: bool,
    can_reorder: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let dot_color = match section.health_tone {
        BotRuntimeHealthTone::Ready => theme.success,
        BotRuntimeHealthTone::Warning => theme.warning,
        BotRuntimeHealthTone::Danger => theme.danger,
        BotRuntimeHealthTone::Muted => scale_alpha(theme.fg_muted, 0.45),
    };
    let header_bg = if section.is_focal {
        if theme.dark {
            mix_hsla(theme.sidebar_bg, theme.fg, 0.06)
        } else {
            scale_alpha(theme.fg, 0.05)
        }
    } else if theme.dark {
        mix_hsla(theme.sidebar_bg, theme.fg, 0.032)
    } else {
        scale_alpha(theme.fg, 0.028)
    };
    let header_hover = if theme.dark {
        mix_hsla(theme.sidebar_bg, theme.fg, 0.085)
    } else {
        scale_alpha(theme.fg, 0.068)
    };
    // Multiply `theme.border`'s existing translucency (matching GPUI's
    // `sidebar_border.opacity(...)`) rather than overwriting its alpha.
    let header_border = scale_alpha(
        theme.border,
        if section.is_focal {
            if theme.dark { 0.70 } else { 0.65 }
        } else if theme.dark {
            0.38
        } else {
            0.42
        },
    );
    let icon_color = if section.is_online {
        scale_alpha(theme.fg, 0.82)
    } else {
        scale_alpha(theme.fg_muted, 0.65)
    };
    let name_color = if section.is_online {
        theme.fg
    } else {
        scale_alpha(theme.fg, 0.58)
    };

    let hovered = signal(false);
    let show_create_action =
        section.is_online && !section.needs_attention_home_conflict && !section.is_connecting;
    let rt_toggle = section.runtime_id.clone();
    let rt_ctx = section.runtime_id.clone();
    let rt_ctx_border = section.runtime_id.clone();
    let rt_ctx_bg = section.runtime_id.clone();
    let b_toggle = bridge.clone();
    let b_ctx = bridge.clone();
    let mut main_btn = view()
        .on_press(move |_ev: &PressEvent| {
            if signals.suppress_next_click.get_untracked() {
                signals.suppress_next_click.set(false);
                return;
            }
            signals.close_menus();
            b_toggle.send(BotSpaceCommand::ToggleRuntimeSectionCollapsed {
                runtime_id: rt_toggle.clone(),
            });
        })
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .cursor_pointer()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(if is_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(scale_alpha(theme.fg_muted, 0.75)),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .size(px(6.5))
                        .rounded_full()
                        .bg(dot_color),
                )
                .child(
                    svg(if section.is_local {
                        icons::monitor()
                    } else {
                        icons::server()
                    })
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(icon_color),
                )
                .child(
                    text(section.display_name.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(name_color)
                        .truncate(),
                ),
        );

    if can_reorder {
        let rt_drag = section.runtime_id.clone();
        let label_drag = section.display_name.clone();
        let is_local_drag = section.is_local;
        let is_online_drag = section.is_online;
        main_btn = main_btn.on_press_down(move |ev: &PressEvent| {
            signals
                .runtime_drag_payload
                .set(Some(RuntimeSectionDragPayload {
                    runtime_id: rt_drag.clone(),
                    label: label_drag.clone(),
                    is_local: is_local_drag,
                    is_online: is_online_drag,
                    start_x: ev.page_position.x.0,
                    start_y: ev.page_position.y.0,
                }));
            signals
                .drag_cursor
                .set((ev.page_position.x.0, ev.page_position.y.0));
        });
    }

    let trailing: AnyElement = if section.needs_attention_home_conflict {
        view()
            .flex_shrink_0()
            .child(when(
                move || !hovered.get() || signals.runtime_drag_active.get(),
                move || {
                    text(locale.tr("Needs action", "待处理", "待處理"))
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.warning)
                },
            ))
            .into_element()
    } else if section.is_connecting {
        view()
            .flex_shrink_0()
            .child(when(
                move || !hovered.get() || signals.runtime_drag_active.get(),
                move || {
                    text(locale.tr("Connecting", "连接中", "連線中"))
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.warning)
                },
            ))
            .into_element()
    } else if !section.is_online {
        let label = section
            .offline_relative_label
            .clone()
            .unwrap_or_else(|| locale.tr("Offline", "离线", "離線").to_string());
        view()
            .flex_shrink_0()
            .child(when(
                move || !hovered.get() || signals.runtime_drag_active.get(),
                move || {
                    text(label.clone())
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(scale_alpha(theme.fg_muted, 0.68))
                },
            ))
            .into_element()
    } else {
        let route_label = section.route_label.clone();
        view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .child(when(
                move || !hovered.get() || signals.runtime_drag_active.get(),
                move || {
                    let mut meta = view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(route_label.clone())
                                .text_size(px(11.0))
                                .text_color(scale_alpha(theme.fg_muted, 0.75)),
                        );
                    if total_items > 0 {
                        meta = meta.child(
                            view()
                                .min_w(px(18.0))
                                .h(px(18.0))
                                .px(px(4.0))
                                .rounded_full()
                                .bg(scale_alpha(theme.fg, if theme.dark { 0.07 } else { 0.06 }))
                                .items_center()
                                .justify_center()
                                .child(
                                    text(total_items.to_string())
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                ),
                        );
                    }
                    meta
                },
            ))
            .into_element()
    };

    main_btn = main_btn.child(trailing);

    let rt_focus_btn = section.runtime_id.clone();
    let rt_more_btn = section.runtime_id.clone();
    let rt_create_btn = section.runtime_id.clone();
    let b_hover_actions = bridge;
    view()
        .relative()
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::RuntimeSection(id),
                        ..
                    }) if id == &rt_ctx_bg
                )
            });
            if is_ctx { header_hover } else { header_bg }
        })
        .border_1()
        .border_color(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::RuntimeSection(id),
                        ..
                    }) if id == &rt_ctx_border
                )
            });
            if is_ctx {
                scale_alpha(theme.fg, 0.16)
            } else {
                header_border
            }
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(header_hover))
        .on_mouse_enter(move |_ev: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_ev: &MouseEvent| hovered.set(false))
        .on_context_menu(move |ev: &ContextMenuEvent| {
            signals.cancel_drag();
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::RuntimeSection(rt_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .child(main_btn)
        .child(when(
            move || hovered.get() && !signals.runtime_drag_active.get(),
            move || {
                let rt_focus = rt_focus_btn.clone();
                let rt_more = rt_more_btn.clone();
                let rt_create = rt_create_btn.clone();
                let b_focus = b_hover_actions.clone();
                let b_more = b_hover_actions.clone();
                let b_create = b_hover_actions.clone();
                let mut actions = view()
                    .absolute()
                    .right(px(4.0))
                    .top(px(4.0))
                    .h(px(22.0))
                    .px(px(2.0))
                    .rounded(px(6.0))
                    .bg(header_hover)
                    .flex_row()
                    .items_center()
                    .gap(px(1.0))
                    .child(icon_btn(
                        icons::eye(),
                        20.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || {
                            signals.close_menus();
                            b_focus.send(BotSpaceCommand::FocusRuntime {
                                runtime_id: rt_focus.clone(),
                            });
                        },
                    ))
                    .child(
                        view()
                            .on_press(move |ev: &PressEvent| {
                                signals.cancel_drag();
                                b_more.dismiss_overlays(OverlayDismissScope::Main);
                                signals.filter_menu_open.set(false);
                                signals.context_menu.set(Some(SidebarContextMenuState {
                                    target: SidebarContextTarget::RuntimeSection(rt_more.clone()),
                                    x: ev.page_position.x.0,
                                    y: ev.page_position.y.0,
                                    delete_armed: false,
                                }));
                            })
                            .size(px(20.0))
                            .rounded(px(5.0))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                svg(icons::more_horizontal())
                                    .size(px(12.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                if show_create_action {
                    actions = actions.child(icon_btn(
                        icons::plus(),
                        20.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || {
                            signals.close_menus();
                            b_create.send(BotSpaceCommand::OpenCreateBotForRuntime {
                                runtime_id: rt_create.clone(),
                            });
                        },
                    ));
                }
                actions
            },
        ))
}

#[allow(clippy::too_many_arguments)]
fn render_mirrored_bot_row(
    runtime_id: &str,
    s: &BotStatusSnapshot,
    section: &BotRuntimeSectionSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
    let needs_item = s.needs_you.first();
    let (preview_text, preview_is_attention) = if let Some(n) = needs_item {
        let label = locale.tr_fmt(
            "Needs you · {title}",
            "待确认 · {title}",
            "待確認 · {title}",
            &[("title", n.title.clone())],
        );
        (label, true)
    } else {
        let txt = section
            .bot_previews
            .get(&s.bot.id)
            .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
            .or_else(|| {
                if s.bot.description.trim().is_empty() {
                    None
                } else {
                    Some(s.bot.description.clone())
                }
            })
            .unwrap_or_else(|| {
                locale
                    .tr("Ready to chat", "随时可以对话", "隨時可以對話")
                    .to_string()
            });
        (txt, false)
    };
    let is_working = section.is_online
        && (matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty());
    let is_paused = s.bot.paused;
    let unread = if section.is_online { s.unread_count } else { 0 };
    let accent_col = pal.accent;

    let mut av_box = view()
        .relative()
        .flex_shrink_0()
        .child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            if section.is_online {
                s.expression
            } else {
                BotExpressionState::Idle
            },
            40.0,
            theme.dark,
            false,
            avatar_clock,
        ));
    if is_working || preview_is_attention || is_paused {
        let dot_color = if preview_is_attention {
            theme.warning
        } else if is_working {
            pal.accent
        } else {
            theme.fg_muted
        };
        let mut dot = view()
            .absolute()
            .bottom(px(0.0))
            .right(px(0.0))
            .size(px(9.5))
            .rounded_full()
            .bg(dot_color)
            .border(px(1.8))
            .border_color(theme.sidebar_bg);
        if is_working || preview_is_attention {
            dot = dot.animate_pulse();
        }
        av_box = av_box.child(dot);
    }

    let activity_ts_ms = section_bot_activity_timestamp_ms(s, section);
    let ts_label = if activity_ts_ms > 0 {
        format_time_hm(activity_ts_ms)
    } else {
        String::new()
    };
    let has_ts = !ts_label.is_empty();
    let topics: &[BotHomeSessionSummary] = section
        .bot_topics
        .get(&s.bot.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let active_session_id = section
        .selected_session_by_bot
        .get(&s.bot.id)
        .or(s.bot.home_session_id.as_ref());
    let expanded_bots = signals.expanded_bots.get();
    let collapsed_bots = signals.collapsed_bots.get();
    let topics_expanded = is_bot_topics_expanded(
        &s.bot.id,
        topics,
        active_session_id,
        &expanded_bots,
        &collapsed_bots,
    );
    let has_subtopics = topics.iter().any(|t| !t.is_home);
    let active_subtopic_count = topics
        .iter()
        .filter(|t| !t.is_home && t.archived_at_ms.is_none())
        .count();

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.5))
        .child(
            text(s.bot.name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if section.is_online {
                    theme.fg
                } else {
                    with_alpha(theme.fg, 0.72)
                })
                .truncate(),
        );
    if is_paused {
        name_cluster = name_cluster.child(
            text(locale.tr("Paused", "已暂停", "已暫停"))
                .flex_shrink_0()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.warning),
        );
    }

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(name_cluster)
        .child(when(
            move || has_ts,
            move || {
                text(ts_label.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(if is_working {
                        accent_col
                    } else {
                        theme.fg_muted
                    })
            },
        ));

    let mut preview_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(preview_text)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_weight(if preview_is_attention {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if preview_is_attention {
                    theme.warning
                } else {
                    theme.fg_muted
                })
                .truncate(),
        );
    if unread > 0 {
        preview_row = preview_row.child(
            view()
                .flex_shrink_0()
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    let rt_select = runtime_id.to_string();
    let bid_select = s.bot.id.clone();
    let b_select = bridge.clone();
    let main_hit = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .active(|st| st.scale(0.99))
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            b_select.send(BotSpaceCommand::SelectScopedBot {
                runtime_id: rt_select.clone(),
                bot_id: bid_select.clone(),
            });
        })
        .child(av_box)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(title_row)
                .child(preview_row),
        );

    let mut row = view()
        .w_full()
        .px(px(9.0))
        .py(px(7.5))
        .rounded(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |st| st.bg(theme.surface_hover))
        .child(main_hit);

    if has_subtopics || topics_expanded {
        let bid_toggle = s.bot.id.clone();
        row = row.child(
            button()
                .on_press(move || {
                    signals.close_menus();
                    signals.toggle_bot_topics(&bid_toggle, topics_expanded);
                })
                .h(px(20.0))
                .min_w(px(20.0))
                .px(px(3.5))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(2.0))
                .cursor_pointer()
                .hover(move |st| st.bg(theme.surface_hover))
                .child(when(
                    move || !topics_expanded && active_subtopic_count > 0,
                    move || {
                        text(active_subtopic_count.to_string())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                    },
                ))
                .child(
                    svg(if topics_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    let mut container = view().w_full().gap(px(2.0)).child(row);
    if topics_expanded && !topics.is_empty() {
        let (main_topic, active_subtopics, _archived) = partition_bot_topics(topics);
        let mut sublist = view()
            .w_full()
            .pl(px(20.0))
            .pr(px(4.0))
            .pb(px(3.0))
            .gap(px(2.0));
        for topic in main_topic.into_iter().chain(active_subtopics) {
            let display_title = direct_topic_display_title(topic, &s.bot.name, locale);
            let is_running = section.is_online
                && matches!(
                    topic.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
            let has_attention = section.is_online
                && (topic.pending_attention_count > 0
                    || matches!(topic.state, AgentSessionState::NeedsInput));
            let dot_color = if has_attention {
                theme.warning
            } else if is_running {
                accent_col
            } else if topic.is_home {
                theme.primary
            } else {
                with_alpha(theme.fg_muted, 0.5)
            };
            let rt_topic = runtime_id.to_string();
            let bid_topic = s.bot.id.clone();
            let sid_topic = topic.session_id.clone();
            let b_topic = bridge.clone();
            sublist = sublist.child(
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
                    .h(px(25.0))
                    .px(px(7.0))
                    .rounded(px(7.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |st| st.bg(theme.surface_hover))
                    .child(
                        view()
                            .size(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(dot_color),
                    )
                    .child(
                        text(display_title)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    ),
            );
        }
        container = container.child(sublist);
    }

    container
}

#[allow(clippy::too_many_arguments)]
fn render_mirrored_room_row(
    runtime_id: &str,
    r: &BotRoomRecord,
    section: &BotRuntimeSectionSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let preview_text = section
        .room_previews
        .get(&r.id)
        .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "{count} bots in group",
                "{count} 个 Bot 群聊",
                "{count} 個 Bot 群聊",
                &[("count", r.effective_member_refs().len().to_string())],
            )
        });
    let unread = if section.is_online {
        section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
    } else {
        0
    };
    let ts_label = if r.updated_at_ms > 0 {
        format_time_hm(r.updated_at_ms)
    } else {
        String::new()
    };
    let has_ts = !ts_label.is_empty();
    let members: Vec<(BotAvatar, BotExpressionState)> = r
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();
    let rt_select = runtime_id.to_string();
    let room_id = r.id.clone();

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(r.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if section.is_online {
                    theme.fg
                } else {
                    with_alpha(theme.fg, 0.72)
                })
                .truncate(),
        )
        .child(when(
            move || has_ts,
            move || {
                text(ts_label.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
            },
        ));

    let mut preview_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(preview_text)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    if unread > 0 {
        preview_row = preview_row.child(
            view()
                .flex_shrink_0()
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    view()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            bridge.send(BotSpaceCommand::SelectScopedRoom {
                runtime_id: rt_select.clone(),
                room_id: room_id.clone(),
            });
        })
        .w_full()
        .px(px(9.0))
        .py(px(7.5))
        .rounded(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.scale(0.985))
        .child(bot_group_avatar(
            &members,
            40.0,
            theme.sidebar_bg,
            theme.dark,
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(title_row)
                .child(preview_row),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_non_focal_tab_sidebar(
    section: &BotRuntimeSectionSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> View {
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let active_filter = signals.filter_tab.get().min(2);
    let active_sort = signals.sort_mode.get();
    let filter_menu_open = signals.filter_menu_open.get();
    let is_filtered = active_filter != 0;

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        section.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let mut matching_bots: Vec<&BotStatusSnapshot> = if active_filter == 2 {
        Vec::new()
    } else {
        section
            .statuses
            .iter()
            .filter(|s| {
                query.is_empty()
                    || s.bot.name.to_ascii_lowercase().contains(&query)
                    || s.bot.description.to_ascii_lowercase().contains(&query)
            })
            .collect()
    };
    sort_section_bots(&mut matching_bots, section, active_sort);

    let mut matching_rooms: Vec<&BotRoomRecord> = if active_filter == 1 {
        Vec::new()
    } else {
        section
            .rooms
            .iter()
            .filter(|r| query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            .collect()
    };
    sort_rooms(&mut matching_rooms, active_sort);

    let mut filter_btn_wrap = view().relative().child(icon_btn(
        icons::filter(),
        28.0,
        13.5,
        if filter_menu_open || is_filtered {
            theme.primary
        } else {
            theme.fg_secondary
        },
        theme.surface_hover,
        Some(if filter_menu_open || is_filtered {
            theme.surface_active
        } else {
            theme.surface_subtle
        }),
        move || {
            signals.context_menu.set(None);
            signals
                .filter_menu_open
                .set(!signals.filter_menu_open.get_untracked());
        },
    ));
    if is_filtered {
        filter_btn_wrap = filter_btn_wrap.child(
            view()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .size(px(6.0))
                .rounded_full()
                .bg(theme.primary)
                .pointer_events(PointerEvents::None),
        );
    }

    let rt_group = section.runtime_id.clone();
    let rt_create = section.runtime_id.clone();
    let b_group = bridge.clone();
    let b_create = bridge.clone();
    let mut header_actions = view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(filter_btn_wrap);
    if section.is_online {
        header_actions = header_actions
            .child(icon_btn(
                icons::users(),
                28.0,
                14.5,
                theme.fg_secondary,
                theme.surface_hover,
                Some(theme.surface_subtle),
                move || {
                    signals.close_menus();
                    b_group.send(BotSpaceCommand::OpenNewGroupForRuntime {
                        runtime_id: rt_group.clone(),
                    });
                },
            ))
            .child(pill_button(
                locale.tr("New", "新建", "新建"),
                Some(icons::plus()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg,
                None,
                move || {
                    signals.close_menus();
                    b_create.send(BotSpaceCommand::OpenCreateBotForRuntime {
                        runtime_id: rt_create.clone(),
                    });
                },
            ));
    }

    let header = view()
        .w_full()
        .px(px(14.0))
        .pt(px(8.0))
        .pb(px(9.0))
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Bots", "Bots", "Bots"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_secondary),
                )
                .child(header_actions),
        )
        .child(
            view()
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icons::search())
                        .size(px(13.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(query_raw.clone())
                        .placeholder(locale.tr(
                            "Search bots, tags & groups…",
                            "搜索 Bot、标签与群聊…",
                            "搜尋 Bot、標籤與群聊…",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.search_query.set(val.to_string())),
                )
                .child(when(
                    move || !query_raw.is_empty(),
                    move || {
                        icon_btn(
                            icons::x_mark(),
                            20.0,
                            11.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || signals.search_query.set(String::new()),
                        )
                    },
                )),
        );

    let mut list_col = view().w_full().px(px(10.0)).pb(px(16.0)).gap(px(4.0));
    if let Some(banner) = render_runtime_status_banner(section, locale, theme, bridge.clone()) {
        list_col = list_col.child(view().w_full().pb(px(4.0)).child(banner));
    }

    if matching_bots.is_empty() && matching_rooms.is_empty() {
        let rt_empty = section.runtime_id.clone();
        let b_empty = bridge.clone();
        let can_create = section.is_online && query.is_empty();
        let mut empty = view()
            .w_full()
            .py(px(32.0))
            .px(px(16.0))
            .items_center()
            .gap(px(10.0))
            .child(
                view()
                    .size(px(44.0))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .items_center()
                    .justify_center()
                    .child(
                        svg(if active_filter == 2 {
                            icons::users()
                        } else {
                            icons::sparkles()
                        })
                        .size(px(20.0))
                        .text_color(theme.primary),
                    ),
            )
            .child(
                text(if !query.is_empty() {
                    locale.tr("No matches", "没有匹配结果", "沒有符合的結果")
                } else if active_filter == 2 {
                    locale.tr("No groups yet", "还没有群聊", "還沒有群聊")
                } else {
                    locale.tr("No Bots yet", "还没有 Bot", "還沒有 Bot")
                })
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
            );
        if can_create {
            if active_filter == 2 {
                empty = empty.child(pill_button(
                    locale.tr("New Group", "新建群聊", "新建群聊"),
                    Some(icons::users()),
                    theme.primary,
                    theme.primary,
                    theme.primary_fg,
                    None,
                    move || {
                        b_empty.send(BotSpaceCommand::OpenNewGroupForRuntime {
                            runtime_id: rt_empty.clone(),
                        });
                    },
                ));
            } else {
                empty = empty.child(pill_button(
                    locale.tr("Create Bot", "新建 Bot", "新建 Bot"),
                    Some(icons::plus()),
                    theme.primary,
                    theme.primary,
                    theme.primary_fg,
                    None,
                    move || {
                        b_empty.send(BotSpaceCommand::OpenCreateBotForRuntime {
                            runtime_id: rt_empty.clone(),
                        });
                    },
                ));
            }
        }
        list_col = list_col.child(empty);
    } else {
        if !matching_rooms.is_empty() {
            list_col = list_col.child(render_section_label(
                locale.tr("Groups", "群聊", "群聊"),
                theme,
            ));
            for r in &matching_rooms {
                list_col = list_col.child(render_mirrored_room_row(
                    &section.runtime_id,
                    r,
                    section,
                    &status_by_id,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                ));
            }
        }
        if !matching_bots.is_empty() {
            if !matching_rooms.is_empty() {
                list_col = list_col.child(render_section_label(
                    locale.tr("Bots", "Bots", "Bots"),
                    theme,
                ));
            }
            for s in &matching_bots {
                list_col = list_col.child(render_mirrored_bot_row(
                    &section.runtime_id,
                    s,
                    section,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                    avatar_clock,
                ));
            }
        }
    }

    let b_dismiss_main = bridge;
    view()
        .relative()
        .w_full()
        .h_full()
        .bg(theme.sidebar_bg)
        .on_press_down(move |_ev: &PressEvent| {
            b_dismiss_main.dismiss_overlays(OverlayDismissScope::Main);
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            signals
                .sidebar_size
                .set((bounds.size.width.0, bounds.size.height.0));
        })
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).child(list_col))
}

#[allow(clippy::too_many_arguments)]
fn render_grouped_multi_instance_sidebar(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> View {
    let locale = snap.locale;
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let active_filter = signals.filter_tab.get().min(2);
    let active_sort = signals.sort_mode.get();
    let filter_menu_open = signals.filter_menu_open.get();
    let is_filtered = active_filter != 0;
    let is_new_group_chat = matches!(snap.target, BotSpaceViewTarget::NewGroup);
    let is_create_bot = matches!(snap.target, BotSpaceViewTarget::CreateBot);

    let focal_status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let valid_group_ids: HashSet<&str> = snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
    let empty_selected: HashSet<&BotId> = HashSet::new();

    let mut filter_btn_wrap = view().relative().child(icon_btn(
        icons::filter(),
        28.0,
        13.5,
        if filter_menu_open || is_filtered {
            theme.primary
        } else {
            theme.fg_secondary
        },
        theme.surface_hover,
        Some(if filter_menu_open || is_filtered {
            theme.surface_active
        } else {
            theme.surface_subtle
        }),
        move || {
            signals.context_menu.set(None);
            signals
                .filter_menu_open
                .set(!signals.filter_menu_open.get_untracked());
        },
    ));
    if is_filtered {
        filter_btn_wrap = filter_btn_wrap.child(
            view()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .size(px(6.0))
                .rounded_full()
                .bg(theme.primary)
                .pointer_events(PointerEvents::None),
        );
    }

    let b_group_chat = bridge.clone();
    let b_create = bridge.clone();
    let header = view()
        .w_full()
        .px(px(14.0))
        .pt(px(8.0))
        .pb(px(9.0))
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Bots", "Bots", "Bots"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(filter_btn_wrap)
                        .child(icon_btn(
                            icons::users(),
                            28.0,
                            14.5,
                            if is_new_group_chat {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            theme.surface_hover,
                            Some(if is_new_group_chat {
                                theme.surface_active
                            } else {
                                theme.surface_subtle
                            }),
                            move || {
                                signals.close_menus();
                                b_group_chat.send(BotSpaceCommand::OpenNewGroup);
                            },
                        ))
                        .child(pill_button(
                            locale.tr("New", "新建", "新建"),
                            Some(icons::plus()),
                            if is_create_bot {
                                theme.primary
                            } else {
                                theme.surface_subtle
                            },
                            if is_create_bot {
                                theme.primary
                            } else {
                                theme.surface_hover
                            },
                            if is_create_bot {
                                theme.primary_fg
                            } else {
                                theme.fg
                            },
                            None,
                            move || {
                                signals.close_menus();
                                b_create.send(BotSpaceCommand::OpenCreateBot);
                            },
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icons::search())
                        .size(px(13.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(query_raw.clone())
                        .placeholder(locale.tr(
                            "Search bots, tags & groups…",
                            "搜索 Bot、标签与群聊…",
                            "搜尋 Bot、標籤與群聊…",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.search_query.set(val.to_string())),
                )
                .child(when(
                    move || !query_raw.is_empty(),
                    move || {
                        icon_btn(
                            icons::x_mark(),
                            20.0,
                            11.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || signals.search_query.set(String::new()),
                        )
                    },
                )),
        );

    let runtime_drag_active = signals.runtime_drag_active.get();
    let dragging_runtime_id = runtime_drag_active
        .then(|| {
            signals
                .runtime_drag_payload
                .get_untracked()
                .map(|p| p.runtime_id)
        })
        .flatten();
    let current_runtime_drop = runtime_drag_active
        .then(|| signals.runtime_drop_target.get())
        .flatten();

    let mut sections_col = view().w_full().px(px(10.0)).pb(px(16.0)).gap(px(10.0));
    let mut visible_runtime_ids: Vec<String> = Vec::new();
    let mut prepared_sections = Vec::new();

    for section in &snap.runtime_sections {
        let mut matching_bots: Vec<&BotStatusSnapshot> = if active_filter == 2 {
            Vec::new()
        } else {
            let source: &[BotStatusSnapshot] = if section.is_focal {
                snap.statuses.as_slice()
            } else {
                section.statuses.as_slice()
            };
            source
                .iter()
                .filter(|s| {
                    if query.is_empty() {
                        return true;
                    }
                    let tag_hit = section.is_focal
                        && snap
                            .bot_tags
                            .get(&s.bot.id)
                            .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                    s.bot.name.to_ascii_lowercase().contains(&query)
                        || s.bot.description.to_ascii_lowercase().contains(&query)
                        || tag_hit
                })
                .collect()
        };
        if section.is_focal {
            sort_bots(&mut matching_bots, snap, active_sort);
        } else {
            sort_section_bots(&mut matching_bots, section, active_sort);
        }

        let mut matching_rooms: Vec<&BotRoomRecord> = if active_filter == 1 {
            Vec::new()
        } else {
            let source: &[BotRoomRecord] = if section.is_focal {
                snap.rooms.as_slice()
            } else {
                section.rooms.as_slice()
            };
            source
                .iter()
                .filter(|r| query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
                .collect()
        };
        sort_rooms(&mut matching_rooms, active_sort);

        if !query.is_empty() && matching_bots.is_empty() && matching_rooms.is_empty() {
            continue;
        }
        visible_runtime_ids.push(section.runtime_id.clone());
        prepared_sections.push((section, matching_bots, matching_rooms));
    }

    let can_reorder = visible_runtime_ids.len() > 1 && query.is_empty();
    let any_rendered = !prepared_sections.is_empty();

    for (section, matching_bots, matching_rooms) in prepared_sections {
        let total_items = if section.is_focal {
            snap.statuses.len() + snap.rooms.len()
        } else {
            section.statuses.len() + section.rooms.len()
        };
        let is_expanded = !section.collapsed || !query.is_empty();
        let is_dragging_self = dragging_runtime_id.as_deref() == Some(section.runtime_id.as_str());
        let drop_after = current_runtime_drop
            .as_ref()
            .filter(|t| t.runtime_id == section.runtime_id)
            .map(|t| t.after);

        let mut section_box =
            view()
                .relative()
                .w_full()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .child(render_runtime_section_header(
                            section,
                            total_items,
                            is_expanded,
                            can_reorder,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                        )),
                );
        if is_dragging_self {
            section_box = section_box.opacity(0.45);
        }
        if can_reorder {
            let visible_for_move = visible_runtime_ids.clone();
            let target_rt_id = section.runtime_id.clone();
            section_box = section_box.on_mouse_move(move |ev: &MouseEvent| {
                if !signals.runtime_drag_active.get_untracked() {
                    return;
                }
                let Some(payload) = signals.runtime_drag_payload.get_untracked() else {
                    return;
                };
                let in_header = ev.position.y.0 < 30.0;
                let prefer_after = if in_header {
                    ev.position.y.0 >= 15.0
                } else {
                    true
                };
                let next = resolve_runtime_section_drop_target(
                    &visible_for_move,
                    &payload.runtime_id,
                    &target_rt_id,
                    prefer_after,
                    in_header,
                );
                if signals.runtime_drop_target.get_untracked() != next {
                    signals.runtime_drop_target.set(next);
                }
            });
        }
        if let Some(after) = drop_after {
            let mut line = view()
                .absolute()
                .left(px(4.0))
                .right(px(4.0))
                .h(px(2.0))
                .rounded_full()
                .bg(theme.primary)
                .pointer_events(PointerEvents::None);
            line = if after {
                line.bottom(px(-2.0))
            } else {
                line.top(px(-2.0))
            };
            section_box = section_box.child(line);
        }

        if is_expanded {
            let mut body = view().w_full().gap(px(2.0));
            if let Some(banner) =
                render_runtime_status_banner(section, locale, theme, bridge.clone())
            {
                body = body.child(banner);
            }

            if matching_rooms.is_empty() && matching_bots.is_empty() {
                if section.is_online {
                    let rt_create = section.runtime_id.clone();
                    let b_create_empty = bridge.clone();
                    body = body.child(
                        view()
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr("No Bots yet", "暂无 Bot", "尚無 Bot"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        b_create_empty.send(
                                            BotSpaceCommand::OpenCreateBotForRuntime {
                                                runtime_id: rt_create.clone(),
                                            },
                                        );
                                    })
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(theme.surface_subtle)
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(
                                        text(locale.tr("New Bot", "新建 Bot", "新建 Bot"))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    ),
                            ),
                    );
                }
            } else if section.is_focal {
                let visible_order = Arc::new(
                    matching_bots
                        .iter()
                        .map(|s| s.bot.id.clone())
                        .collect::<Vec<_>>(),
                );
                if !matching_rooms.is_empty() {
                    body = body.child(render_section_label(
                        locale.tr("Groups", "群聊", "群聊"),
                        theme,
                    ));
                    for r in &matching_rooms {
                        body = body.child(render_room_row(
                            r,
                            snap,
                            &focal_status_by_id,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                        ));
                    }
                }
                if !matching_bots.is_empty() {
                    if !matching_rooms.is_empty() {
                        body = body.child(render_section_label(
                            locale.tr("Bots", "Bots", "Bots"),
                            theme,
                        ));
                    }
                    for s in &matching_bots {
                        body = body.child(render_bot_row(
                            s,
                            snap,
                            visible_order.clone(),
                            &valid_group_ids,
                            false,
                            &empty_selected,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }
            } else {
                let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
                    section.statuses.iter().map(|s| (&s.bot.id, s)).collect();
                if !matching_rooms.is_empty() {
                    body = body.child(render_section_label(
                        locale.tr("Groups", "群聊", "群聊"),
                        theme,
                    ));
                    for r in &matching_rooms {
                        body = body.child(render_mirrored_room_row(
                            &section.runtime_id,
                            r,
                            section,
                            &status_by_id,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                        ));
                    }
                }
                if !matching_bots.is_empty() {
                    if !matching_rooms.is_empty() {
                        body = body.child(render_section_label(
                            locale.tr("Bots", "Bots", "Bots"),
                            theme,
                        ));
                    }
                    for s in &matching_bots {
                        body = body.child(render_mirrored_bot_row(
                            &section.runtime_id,
                            s,
                            section,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }
            }

            section_box = section_box.child(body);
        }

        sections_col = sections_col.child(section_box);
    }

    if can_reorder
        && runtime_drag_active
        && let Some(last_rt_id) = visible_runtime_ids.last().cloned()
    {
        let visible_trailing = visible_runtime_ids.clone();
        sections_col = sections_col.child(view().w_full().min_h(px(28.0)).on_mouse_move(
            move |_ev: &MouseEvent| {
                if !signals.runtime_drag_active.get_untracked() {
                    return;
                }
                let Some(payload) = signals.runtime_drag_payload.get_untracked() else {
                    return;
                };
                let next = resolve_runtime_section_drop_target(
                    &visible_trailing,
                    &payload.runtime_id,
                    &last_rt_id,
                    true,
                    false,
                );
                if signals.runtime_drop_target.get_untracked() != next {
                    signals.runtime_drop_target.set(next);
                }
            },
        ));
    }

    if !any_rendered {
        sections_col = sections_col.child(
            view()
                .w_full()
                .py(px(32.0))
                .px(px(16.0))
                .items_center()
                .gap(px(8.0))
                .child(
                    text(locale.tr("No matches", "没有匹配结果", "沒有符合的結果"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                ),
        );
    }

    let b_drop = bridge.clone();
    let b_dismiss_main = bridge;
    let mut root = view()
        .relative()
        .w_full()
        .h_full()
        .bg(theme.sidebar_bg)
        .on_press_down(move |_ev: &PressEvent| {
            b_dismiss_main.dismiss_overlays(OverlayDismissScope::Main);
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            signals
                .sidebar_size
                .set((bounds.size.width.0, bounds.size.height.0));
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let Some(payload) = signals.runtime_drag_payload.get_untracked() else {
                return;
            };
            if ev.pressed_button != Some(MouseButton::Left) {
                signals.cancel_drag();
                return;
            }
            let cx = ev.page_position.x.0;
            let cy = ev.page_position.y.0;
            signals.drag_cursor.set((cx, cy));
            if !signals.runtime_drag_active.get_untracked() {
                let dx = cx - payload.start_x;
                let dy = cy - payload.start_y;
                if (dx * dx + dy * dy).sqrt() >= DRAG_ACTIVATION_PX {
                    signals.close_menus();
                    signals.suppress_next_click.set(true);
                    signals.runtime_drag_active.set(true);
                }
            }
        })
        .on_mouse_up(move |ev: &MouseEvent| {
            b_drop.dismiss_overlays(OverlayDismissScope::Main);
            if ev.button != Some(MouseButton::Left) {
                return;
            }
            let Some(payload) = signals.runtime_drag_payload.get_untracked() else {
                return;
            };
            let was_active = signals.runtime_drag_active.get_untracked();
            let target = signals.runtime_drop_target.get_untracked();
            signals.cancel_drag();
            if was_active && let Some(drop_t) = target {
                b_drop.send(BotSpaceCommand::ReorderRuntimeSection {
                    runtime_id: payload.runtime_id,
                    target_runtime_id: drop_t.runtime_id,
                    after: drop_t.after,
                });
            }
        })
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).child(sections_col));

    if runtime_drag_active && let Some(payload) = signals.runtime_drag_payload.get_untracked() {
        let icon = if payload.is_local {
            icons::monitor()
        } else {
            icons::server()
        };
        let ghost = view()
            .absolute()
            .z_index(45)
            .left(move || px((signals.drag_cursor.get().0 + 10.0).max(6.0)))
            .top(move || px((signals.drag_cursor.get().1 - 14.0).max(6.0)))
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pointer_events(PointerEvents::None)
            .child(svg(icon).size(px(13.0)).text_color(if payload.is_online {
                scale_alpha(theme.fg, 0.82)
            } else {
                scale_alpha(theme.fg_muted, 0.65)
            }))
            .child(
                text(payload.label)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
        root = root.child(ghost);
    }

    root
}

pub fn render_sidebar(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement + use<> {
    if !snap.runtime_sections.is_empty() {
        match snap.multi_instance_mode {
            BotSidebarMultiInstanceMode::Grouped => {
                return render_grouped_multi_instance_sidebar(
                    snap,
                    theme,
                    bridge,
                    signals,
                    avatar_clock,
                );
            }
            BotSidebarMultiInstanceMode::Tabs => {
                if let Some(section) = snap.selected_runtime_section()
                    && !section.is_focal
                {
                    return render_non_focal_tab_sidebar(
                        section,
                        snap.locale,
                        theme,
                        bridge,
                        signals,
                        avatar_clock,
                    );
                }
            }
            BotSidebarMultiInstanceMode::Single => {}
        }
    }

    let locale = snap.locale;
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let active_filter = signals.filter_tab.get().min(2);
    let active_sort = signals.sort_mode.get();
    let filter_menu_open = signals.filter_menu_open.get();
    let multi_select_active = signals.multi_select_mode.get();
    let drag_active = signals.drag_active.get();
    let current_drop_target = signals.drop_target.get();

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let room_by_id: HashMap<&str, &BotRoomRecord> =
        snap.rooms.iter().map(|r| (r.id.as_str(), r)).collect();

    // Prune stale selected Bot IDs that no longer exist in the snapshot
    let valid_selected_ids: Vec<BotId> = signals
        .selected_bot_ids
        .get()
        .into_iter()
        .filter(|id| status_by_id.contains_key(id))
        .collect();
    let selected_set: HashSet<&BotId> = valid_selected_ids.iter().collect();

    // Filter Bots by query (matching name, tag, and description)
    let mut matching_bots: Vec<&BotStatusSnapshot> = if active_filter == 2 {
        Vec::new()
    } else {
        snap.statuses
            .iter()
            .filter(|s| {
                if query.is_empty() {
                    return true;
                }
                let tag_hit = snap
                    .bot_tags
                    .get(&s.bot.id)
                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                s.bot.name.to_ascii_lowercase().contains(&query)
                    || s.bot.description.to_ascii_lowercase().contains(&query)
                    || tag_hit
            })
            .collect()
    };
    sort_bots(&mut matching_bots, snap, active_sort);

    // Filter Group Rooms by query
    let mut matching_rooms: Vec<&BotRoomRecord> = if active_filter == 1 {
        Vec::new()
    } else {
        snap.rooms
            .iter()
            .filter(|r| query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            .collect()
    };
    sort_rooms(&mut matching_rooms, active_sort);

    let matching_bot_ids: HashSet<&BotId> = matching_bots.iter().map(|s| &s.bot.id).collect();
    let matching_room_ids: HashSet<&str> = matching_rooms.iter().map(|r| r.id.as_str()).collect();

    // Precompute grouped / ungrouped visual order so Shift+click range selection
    // follows the exact rendered order on screen.
    let valid_group_ids: HashSet<&str> = snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
    let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
    let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();
    for s in &matching_bots {
        if let Some(gid) = snap
            .bot_group_assignments
            .get(&s.bot.id)
            .map(|g| g.as_str())
            .filter(|gid| valid_group_ids.contains(gid))
        {
            bots_by_group.entry(gid).or_default().push(s);
        } else {
            ungrouped_bots.push(s);
        }
    }
    let mut visible_order_vec: Vec<BotId> = Vec::with_capacity(matching_bots.len());
    for group in &snap.custom_groups {
        let is_expanded = !group.collapsed || !query.is_empty();
        if is_expanded && let Some(members) = bots_by_group.get(group.id.as_str()) {
            for s in members {
                visible_order_vec.push(s.bot.id.clone());
            }
        }
    }
    for s in &ungrouped_bots {
        visible_order_vec.push(s.bot.id.clone());
    }
    let visible_bot_order = Arc::new(visible_order_vec);

    // Ordered Favorites showcase (preserves user's pin order)
    let mut favorite_entries: Vec<FavoriteEntry<'_>> = Vec::new();
    for key in &snap.pinned_keys {
        if let Some(raw_bid) = key.strip_prefix("bot:") {
            if let Some(status) = snap
                .statuses
                .iter()
                .find(|s| s.bot.id.as_str() == raw_bid)
                .filter(|s| matching_bot_ids.contains(&s.bot.id))
            {
                favorite_entries.push(FavoriteEntry::Bot(status));
            }
        } else if let Some(raw_rid) = key.strip_prefix("room:")
            && let Some(room) = room_by_id
                .get(raw_rid)
                .copied()
                .filter(|r| matching_room_ids.contains(r.id.as_str()))
        {
            favorite_entries.push(FavoriteEntry::Room(room));
        }
    }

    // Header: Title + Filter Icon Button + New Bot Group + New Group Chat + New Bot + Search
    let b_group_chat = bridge.clone();
    let b_create = bridge.clone();
    let is_new_group_chat = matches!(snap.target, BotSpaceViewTarget::NewGroup);
    let is_create_bot = matches!(snap.target, BotSpaceViewTarget::CreateBot);
    let new_group_open = signals.new_group_open.get();
    let is_filtered = active_filter != 0;

    let mut filter_btn_wrap = view().relative().child(icon_btn(
        icons::filter(),
        28.0,
        13.5,
        if filter_menu_open || is_filtered {
            theme.primary
        } else {
            theme.fg_secondary
        },
        theme.surface_hover,
        Some(if filter_menu_open || is_filtered {
            theme.surface_active
        } else {
            theme.surface_subtle
        }),
        move || {
            signals.context_menu.set(None);
            signals
                .filter_menu_open
                .set(!signals.filter_menu_open.get_untracked());
        },
    ));
    if is_filtered {
        filter_btn_wrap = filter_btn_wrap.child(
            view()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .size(px(6.0))
                .rounded_full()
                .bg(theme.primary)
                .pointer_events(PointerEvents::None),
        );
    }

    let mut header = view()
        .w_full()
        .px(px(14.0))
        .pt(px(8.0))
        .pb(px(9.0))
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Bots", "Bots", "Bots"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(filter_btn_wrap)
                        .child(icon_btn(
                            icons::folder_plus(),
                            28.0,
                            14.0,
                            if new_group_open {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            theme.surface_hover,
                            Some(if new_group_open {
                                theme.surface_active
                            } else {
                                theme.surface_subtle
                            }),
                            move || {
                                signals.close_menus();
                                let next = !signals.new_group_open.get();
                                signals.new_group_open.set(next);
                                if !next {
                                    signals.new_group_draft.set(String::new());
                                }
                            },
                        ))
                        .child({
                            let b_import = bridge.clone();
                            icon_btn(
                                icons::download_import(),
                                28.0,
                                14.0,
                                theme.fg_secondary,
                                theme.surface_hover,
                                Some(theme.surface_subtle),
                                move || b_import.send(BotSpaceCommand::ImportBundleFromDisk),
                            )
                        })
                        .child(icon_btn(
                            icons::users(),
                            28.0,
                            14.5,
                            if is_new_group_chat {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            theme.surface_hover,
                            Some(if is_new_group_chat {
                                theme.surface_active
                            } else {
                                theme.surface_subtle
                            }),
                            move || {
                                signals.close_menus();
                                b_group_chat.send(BotSpaceCommand::OpenNewGroup);
                            },
                        ))
                        .child(pill_button(
                            locale.tr("New", "新建", "新建"),
                            Some(icons::plus()),
                            if is_create_bot {
                                theme.primary
                            } else {
                                theme.surface_subtle
                            },
                            if is_create_bot {
                                theme.primary
                            } else {
                                theme.surface_hover
                            },
                            if is_create_bot {
                                theme.primary_fg
                            } else {
                                theme.fg
                            },
                            None,
                            move || {
                                signals.close_menus();
                                b_create.send(BotSpaceCommand::OpenCreateBot);
                            },
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icons::search())
                        .size(px(13.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(query_raw.clone())
                        .placeholder(locale.tr(
                            "Search bots, tags & groups…",
                            "搜索 Bot、标签与群聊…",
                            "搜尋 Bot、標籤與群聊…",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.search_query.set(val.to_string())),
                )
                .child(when(
                    move || !query_raw.is_empty(),
                    move || {
                        icon_btn(
                            icons::x_mark(),
                            20.0,
                            11.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || signals.search_query.set(String::new()),
                        )
                    },
                )),
        );

    if new_group_open {
        let draft = signals.new_group_draft.get();
        let b_add_submit = bridge.clone();
        let b_add_btn = bridge.clone();
        header = header.child(
            view()
                .w_full()
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    svg(icons::folder())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(draft)
                        .placeholder(locale.tr("New group name…", "新建分组名称…", "新建分組名稱…"))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.new_group_draft.set(val.to_string()))
                        .on_submit(move |val: &str| {
                            let name = val.trim().to_string();
                            if !name.is_empty() {
                                b_add_submit.send(BotSpaceCommand::CreateBotGroup { name });
                                signals.new_group_draft.set(String::new());
                                signals.new_group_open.set(false);
                            }
                        }),
                )
                .child(icon_btn(
                    icons::check(),
                    22.0,
                    12.5,
                    theme.primary,
                    theme.surface_hover,
                    None,
                    move || {
                        let name = signals.new_group_draft.get_untracked().trim().to_string();
                        if !name.is_empty() {
                            b_add_btn.send(BotSpaceCommand::CreateBotGroup { name });
                            signals.new_group_draft.set(String::new());
                            signals.new_group_open.set(false);
                        }
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        signals.new_group_draft.set(String::new());
                        signals.new_group_open.set(false);
                    },
                )),
        );
    }

    if multi_select_active {
        header = header.child(render_multi_select_bar(
            snap,
            &valid_selected_ids,
            &visible_bot_order,
            locale,
            theme,
            bridge.clone(),
            signals,
        ));
    }

    // Centered top Favorites showcase
    let mut favorites_section = view().w_full().px(px(12.0));
    if !favorite_entries.is_empty() {
        favorites_section = favorites_section.pt(px(2.0)).pb(px(10.0)).gap(px(6.0));
        if favorite_entries.len() == 1 {
            favorites_section = favorites_section.items_center().child(render_favorite_tile(
                &favorite_entries[0],
                snap,
                &status_by_id,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
                true,
            ));
        } else {
            for chunk in favorite_entries.chunks(3) {
                let mut row = view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .justify_center()
                    .gap(px(6.0));
                for entry in chunk {
                    row = row.child(render_favorite_tile(
                        entry,
                        snap,
                        &status_by_id,
                        theme,
                        bridge.clone(),
                        signals,
                        avatar_clock,
                        false,
                    ));
                }
                favorites_section = favorites_section.child(row);
            }
        }
    }

    // Grouped sections list: Group Chats -> User Custom Bot Groups -> Ungrouped Bots
    let mut list_col = view().w_full().px(px(10.0)).pb(px(16.0)).gap(px(2.0));
    let has_any_visible = !matching_bots.is_empty()
        || !matching_rooms.is_empty()
        || (query.is_empty() && active_filter != 2 && !snap.custom_groups.is_empty());

    if !has_any_visible {
        let b_empty_create = bridge.clone();
        let b_empty_group = bridge.clone();
        list_col = list_col.child(
            view()
                .w_full()
                .py(px(32.0))
                .px(px(16.0))
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(44.0))
                        .rounded_full()
                        .bg(theme.surface_subtle)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(if active_filter == 2 {
                                icons::users()
                            } else {
                                icons::sparkles()
                            })
                            .size(px(20.0))
                            .text_color(theme.primary),
                        ),
                )
                .child(
                    text(if !query.is_empty() {
                        locale.tr("No matches", "没有匹配结果", "沒有符合的結果")
                    } else if active_filter == 2 {
                        locale.tr("No groups yet", "还没有群聊", "還沒有群聊")
                    } else {
                        locale.tr("No Bots yet", "还没有 Bot", "還沒有 Bot")
                    })
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(when(
                    move || query.is_empty(),
                    move || {
                        if active_filter == 2 {
                            let b = b_empty_group.clone();
                            view().child(pill_button(
                                locale.tr("New Group", "新建群聊", "新建群聊"),
                                Some(icons::users()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenNewGroup),
                            ))
                        } else {
                            let b = b_empty_create.clone();
                            view().child(pill_button(
                                locale.tr(
                                    "Create your first Bot",
                                    "创建第一个 Bot",
                                    "建立第一個 Bot",
                                ),
                                Some(icons::plus()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenCreateBot),
                            ))
                        }
                    },
                )),
        );
    } else {
        // 1. Multi-Bot Group Chats section
        if !matching_rooms.is_empty() {
            list_col = list_col.child(render_section_label(
                locale.tr("Groups", "群聊", "群聊"),
                theme,
            ));
            for r in &matching_rooms {
                list_col = list_col.child(render_room_row(
                    r,
                    snap,
                    &status_by_id,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                ));
            }
        }

        // 2. Custom Bot Groups & Ungrouped Bots
        if active_filter != 2 {
            let mut rendered_custom_groups = 0usize;
            for group in &snap.custom_groups {
                let members = bots_by_group
                    .get(group.id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if !query.is_empty() && members.is_empty() {
                    continue;
                }
                rendered_custom_groups += 1;
                let is_expanded = !group.collapsed || !query.is_empty();
                let is_drop_hovered = drag_active
                    && current_drop_target.as_ref()
                        == Some(&SidebarDropTarget::Group(group.id.clone()));

                let gid_enter = group.id.clone();
                let gid_leave = group.id.clone();
                let mut group_zone = view()
                    .w_full()
                    .rounded(px(12.0))
                    .pb(px(2.0))
                    .gap(px(2.0))
                    .on_mouse_enter(move |_ev: &MouseEvent| {
                        if signals.drag_active.get_untracked() {
                            signals
                                .drop_target
                                .set(Some(SidebarDropTarget::Group(gid_enter.clone())));
                        }
                    })
                    .on_mouse_leave(move |_ev: &MouseEvent| {
                        if signals.drop_target.get_untracked().as_ref()
                            == Some(&SidebarDropTarget::Group(gid_leave.clone()))
                        {
                            signals.drop_target.set(None);
                        }
                    });
                if is_drop_hovered {
                    group_zone = group_zone.bg(with_alpha(
                        theme.primary,
                        if theme.dark { 0.14 } else { 0.10 },
                    ));
                }

                group_zone = group_zone.child(render_custom_group_header(
                    group,
                    members.len(),
                    is_expanded,
                    is_drop_hovered,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                ));

                if is_expanded {
                    if members.is_empty() {
                        group_zone = group_zone.child(
                            view().w_full().px(px(12.0)).py(px(7.0)).child(
                                text(locale.tr(
                                    "Drag Bots here to group",
                                    "拖动 Bot 到此处加入分组",
                                    "拖動 Bot 到此處加入分組",
                                ))
                                .text_size(px(11.0))
                                .text_color(if is_drop_hovered {
                                    theme.primary
                                } else {
                                    theme.fg_muted
                                }),
                            ),
                        );
                    } else {
                        for s in members {
                            group_zone = group_zone.child(render_bot_row(
                                s,
                                snap,
                                visible_bot_order.clone(),
                                &valid_group_ids,
                                multi_select_active,
                                &selected_set,
                                locale,
                                theme,
                                bridge.clone(),
                                signals,
                                avatar_clock,
                            ));
                        }
                    }
                }

                list_col = list_col.child(group_zone);
            }

            let dragged_has_grouped = signals
                .drag_payload
                .get_untracked()
                .is_some_and(|p| p.has_grouped_bot);
            let show_ungroup_zone = !ungrouped_bots.is_empty()
                || (drag_active && dragged_has_grouped && rendered_custom_groups > 0);

            if show_ungroup_zone {
                let is_ungroup_hovered =
                    drag_active && current_drop_target == Some(SidebarDropTarget::Ungrouped);
                let mut ungroup_zone = view()
                    .w_full()
                    .rounded(px(12.0))
                    .pb(px(4.0))
                    .gap(px(2.0))
                    .on_mouse_enter(move |_ev: &MouseEvent| {
                        if signals.drag_active.get_untracked() {
                            signals.drop_target.set(Some(SidebarDropTarget::Ungrouped));
                        }
                    })
                    .on_mouse_leave(move |_ev: &MouseEvent| {
                        if signals.drop_target.get_untracked() == Some(SidebarDropTarget::Ungrouped)
                        {
                            signals.drop_target.set(None);
                        }
                    });
                if is_ungroup_hovered {
                    ungroup_zone = ungroup_zone.bg(with_alpha(
                        theme.primary,
                        if theme.dark { 0.14 } else { 0.10 },
                    ));
                }

                if rendered_custom_groups > 0 {
                    let mut label_row = view()
                        .w_full()
                        .px(px(8.0))
                        .pt(px(8.0))
                        .pb(px(3.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Other Bots", "其他 Bot", "其他 Bot"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_ungroup_hovered {
                                    theme.fg
                                } else {
                                    theme.fg_muted
                                }),
                        );
                    if is_ungroup_hovered {
                        label_row = label_row.child(
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(with_alpha(theme.primary, 0.16))
                                .child(
                                    text(locale.tr(
                                        "Drop to ungroup",
                                        "松开移出分组",
                                        "放開移出分組",
                                    ))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary),
                                ),
                        );
                    }
                    ungroup_zone = ungroup_zone.child(label_row);
                } else if !matching_rooms.is_empty() {
                    ungroup_zone = ungroup_zone.child(render_section_label(
                        locale.tr("Bots", "Bots", "Bots"),
                        theme,
                    ));
                }

                if ungrouped_bots.is_empty() {
                    ungroup_zone = ungroup_zone.child(
                        view()
                            .w_full()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(10.0))
                            .bg(theme.surface_subtle)
                            .items_center()
                            .child(
                                text(locale.tr(
                                    "Drop here to remove from group",
                                    "拖到此处移出分组",
                                    "拖到此處移出分組",
                                ))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(
                                    if is_ungroup_hovered {
                                        theme.primary
                                    } else {
                                        theme.fg_muted
                                    },
                                ),
                            ),
                    );
                } else {
                    for s in &ungrouped_bots {
                        ungroup_zone = ungroup_zone.child(render_bot_row(
                            s,
                            snap,
                            visible_bot_order.clone(),
                            &valid_group_ids,
                            multi_select_active,
                            &selected_set,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }

                list_col = list_col.child(ungroup_zone);
            }
        }
    }

    let b_drop = bridge.clone();
    let b_blank_ctx = bridge.clone();
    let b_dismiss_main = bridge;
    let mut root = view()
        .relative()
        .w_full()
        .h_full()
        .bg(theme.sidebar_bg)
        .on_press_down(move |_ev: &PressEvent| {
            b_dismiss_main.dismiss_overlays(OverlayDismissScope::Main);
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            b_blank_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.cancel_drag();
            signals.filter_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::BlankArea,
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            signals
                .sidebar_size
                .set((bounds.size.width.0, bounds.size.height.0));
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let Some(payload) = signals.drag_payload.get_untracked() else {
                return;
            };
            if ev.pressed_button != Some(MouseButton::Left) {
                signals.cancel_drag();
                return;
            }
            let cx = ev.page_position.x.0;
            let cy = ev.page_position.y.0;
            signals.drag_cursor.set((cx, cy));
            if !signals.drag_active.get_untracked() {
                let dx = cx - payload.start_x;
                let dy = cy - payload.start_y;
                if (dx * dx + dy * dy).sqrt() >= DRAG_ACTIVATION_PX {
                    signals.close_menus();
                    signals.suppress_next_click.set(true);
                    signals.drag_active.set(true);
                }
            }
        })
        .on_mouse_up(move |ev: &MouseEvent| {
            b_drop.dismiss_overlays(OverlayDismissScope::Main);
            if ev.button != Some(MouseButton::Left) {
                return;
            }
            let Some(payload) = signals.drag_payload.get_untracked() else {
                return;
            };
            let was_active = signals.drag_active.get_untracked();
            let target = signals.drop_target.get_untracked();
            signals.cancel_drag();
            if was_active && let Some(drop_t) = target {
                let group_id = resolve_drop_group_id(&drop_t);
                for bot_id in payload.bot_ids {
                    b_drop.send(BotSpaceCommand::AssignBotGroup {
                        bot_id,
                        group_id: group_id.clone(),
                    });
                }
            }
        })
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(favorites_section)
                .child(list_col),
        );

    if drag_active && let Some(payload) = signals.drag_payload.get_untracked() {
        let target_hint = match &current_drop_target {
            Some(SidebarDropTarget::Group(gid)) => snap
                .custom_groups
                .iter()
                .find(|g| &g.id == gid)
                .map(|g| format!("→ {}", g.name)),
            Some(SidebarDropTarget::Ungrouped) => Some(format!(
                "→ {}",
                locale.tr("Ungroup", "移出分组", "移出分組")
            )),
            None => None,
        };
        let mut ghost = view()
            .absolute()
            .z_index(45)
            .left(move || px((signals.drag_cursor.get().0 + 10.0).max(6.0)))
            .top(move || px((signals.drag_cursor.get().1 - 14.0).max(6.0)))
            .px(px(10.0))
            .py(px(5.0))
            .rounded_full()
            .bg(theme.surface_elevated)
            .shadow_lg()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pointer_events(PointerEvents::None)
            .child(
                text(payload.label)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
        if let Some(hint) = target_hint {
            ghost = ghost.child(
                text(hint)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.primary),
            );
        }
        root = root.child(ghost);
    }

    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotLookAroundConfig,
        BotMemoryConfig, BotRecord, BotReplyStyle, SessionToolSettings, WorkspaceId,
    };

    fn bid(s: &str) -> BotId {
        BotId::parse(format!("bot_{s}")).expect("valid bot id")
    }

    fn make_bot_status(id: &str, name: &str, updated_at_ms: i64) -> BotStatusSnapshot {
        let bot = BotRecord {
            id: bid(id),
            slug: format!("bot-{id}"),
            name: name.to_string(),
            description: String::new(),
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::default(),
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: updated_at_ms,
            updated_at_ms,
            archived_at_ms: None,
        };
        BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            pending_offers: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: String::new(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            managed_sessions: Vec::new(),
        }
    }

    #[test]
    fn sort_bots_defaults_to_latest_activity_timestamp_descending() {
        let b1 = make_bot_status("b1", "Alpha", 1_000);
        let b2 = make_bot_status("b2", "Beta", 5_000);
        let b3 = make_bot_status("b3", "Gamma", 2_000);

        let mut snap = BotSpaceSnapshot::default();
        // b3 has a much newer live chat message than b2's updated_at_ms
        snap.bot_last_activity_ms.insert(bid("b3"), 9_000);

        let mut list = vec![&b1, &b2, &b3];
        sort_bots(&mut list, &snap, BotSidebarSort::default());
        let ids: Vec<&str> = list.iter().map(|s| s.bot.id.as_str()).collect();
        assert_eq!(ids, vec!["bot_b3", "bot_b2", "bot_b1"]);
    }

    #[test]
    fn sort_bots_by_name_orders_case_insensitively() {
        let b1 = make_bot_status("b1", "zeta", 9_000);
        let b2 = make_bot_status("b2", "Alpha", 1_000);
        let b3 = make_bot_status("b3", "beta", 5_000);
        let snap = BotSpaceSnapshot::default();

        let mut list = vec![&b1, &b2, &b3];
        sort_bots(&mut list, &snap, BotSidebarSort::Name);
        let ids: Vec<&str> = list.iter().map(|s| s.bot.id.as_str()).collect();
        assert_eq!(ids, vec!["bot_b2", "bot_b3", "bot_b1"]);
    }

    #[test]
    fn multi_select_toggle_range_and_drag_payload() {
        let order = vec![bid("b1"), bid("b2"), bid("b3"), bid("b4")];
        let range = select_bot_range(&order, &bid("b4"), &bid("b2"));
        assert_eq!(range, vec![bid("b2"), bid("b3"), bid("b4")]);

        let toggled = toggle_bot_selection(&range, &bid("b3"));
        assert_eq!(toggled, vec![bid("b2"), bid("b4")]);

        // Dragging a selected bot in multi-select carries all selected bots
        assert_eq!(
            drag_payload_bot_ids(&bid("b2"), true, &toggled),
            vec![bid("b2"), bid("b4")]
        );
        // Dragging an unselected bot carries only that bot
        assert_eq!(
            drag_payload_bot_ids(&bid("b1"), true, &toggled),
            vec![bid("b1")]
        );
    }

    #[test]
    fn create_room_command_builds_deduplicated_members_with_first_as_lead() {
        assert!(create_room_command_for_selection(&[]).is_none());

        let selected = vec![bid("b2"), bid("b1"), bid("b2")];
        match create_room_command_for_selection(&selected) {
            Some(BotSpaceCommand::CreateRoom {
                title,
                member_bot_ids,
                member_refs,
                lead_bot_id,
                reply_mode,
            }) => {
                assert!(title.is_empty());
                assert_eq!(member_bot_ids, vec![bid("b2"), bid("b1")]);
                assert!(member_refs.is_none());
                assert_eq!(lead_bot_id, Some(bid("b2")));
                assert_eq!(reply_mode, None);
            }
            other => panic!("expected CreateRoom command, got {other:?}"),
        }
    }

    #[test]
    fn drop_target_maps_into_and_out_of_groups() {
        assert_eq!(
            resolve_drop_group_id(&SidebarDropTarget::Group("grp-1".to_string())),
            Some("grp-1".to_string())
        );
        assert_eq!(resolve_drop_group_id(&SidebarDropTarget::Ungrouped), None);
    }

    #[test]
    fn context_menu_clamps_within_sidebar_bounds() {
        let (x, y) = clamp_menu_position(250.0, 660.0, 196.0, 220.0, 260.0, 680.0);
        assert!(x >= 8.0 && x + 196.0 <= 260.0 - 8.0 + 0.01);
        assert!(y >= 8.0 && y + 220.0 <= 680.0 - 8.0 + 0.01);
    }

    fn make_topic(
        id: &str,
        title: &str,
        is_home: bool,
        archived_at_ms: Option<i64>,
    ) -> BotHomeSessionSummary {
        BotHomeSessionSummary {
            bot_id: bid("alpha"),
            session_id: VibexSessionId::parse(id).unwrap(),
            title: title.to_string(),
            created_at_ms: 100,
            updated_at_ms: 200,
            is_home,
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 0,
            preview: None,
            archived_at_ms,
            pending_context_reset_at_ms: None,
        }
    }

    #[test]
    fn partition_bot_topics_splits_main_active_and_archived() {
        let topics = vec![
            make_topic("session_main", "Main", true, None),
            make_topic("session_a", "Auth", false, None),
            make_topic("session_old", "Old", false, Some(999)),
        ];
        let (main, active, archived) = partition_bot_topics(&topics);
        assert_eq!(main.map(|t| t.session_id.as_str()), Some("session_main"));
        assert_eq!(
            active
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["session_a"]
        );
        assert_eq!(
            archived
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["session_old"]
        );
    }

    #[test]
    fn bot_topics_expand_rules_respect_explicit_override_and_subtopics() {
        let bot = bid("alpha");
        let main_only = vec![make_topic("session_main", "", true, None)];
        let with_subtopic = vec![
            make_topic("session_main", "", true, None),
            make_topic("session_sub", "PR review", false, None),
        ];
        let empty = HashSet::new();
        let mut expanded = HashSet::new();
        expanded.insert(bot.clone());
        let mut collapsed = HashSet::new();
        collapsed.insert(bot.clone());

        let main_sid = VibexSessionId::parse("session_main").unwrap();
        let sub_sid = VibexSessionId::parse("session_sub").unwrap();

        assert!(!is_bot_topics_expanded(
            &bot,
            &main_only,
            Some(&main_sid),
            &empty,
            &empty
        ));
        assert!(is_bot_topics_expanded(
            &bot,
            &main_only,
            Some(&main_sid),
            &expanded,
            &empty
        ));
        assert!(is_bot_topics_expanded(
            &bot,
            &with_subtopic,
            Some(&main_sid),
            &empty,
            &empty
        ));
        assert!(!is_bot_topics_expanded(
            &bot,
            &with_subtopic,
            Some(&sub_sid),
            &expanded,
            &collapsed
        ));
    }

    #[test]
    fn resolve_runtime_section_drop_target_matches_projects_reorder_semantics() {
        let order = vec![
            "local".to_string(),
            "dev-home".to_string(),
            "txy".to_string(),
        ];

        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "local", false, true),
            None
        );
        // Dragging first onto top half of second flips to after second when flip is allowed.
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "dev-home", false, true),
            Some(RuntimeSectionDropTarget {
                runtime_id: "dev-home".to_string(),
                after: true,
            })
        );
        // Without flip, a no-op slot returns None.
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "dev-home", false, false),
            None
        );
        // Non-adjacent drop preserves explicit before/after slot.
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "txy", "local", false, true),
            Some(RuntimeSectionDropTarget {
                runtime_id: "local".to_string(),
                after: false,
            })
        );
        // Trailing drop below last item works for earlier sections and no-ops for last.
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "txy", true, false),
            Some(RuntimeSectionDropTarget {
                runtime_id: "txy".to_string(),
                after: true,
            })
        );
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "txy", "txy", true, false),
            None
        );
    }
}
