//! Pinned Favorites Showcase at the top of the Bot left sidebar.
//! - Keeps Vibex's signature centered showcase when <= 3 favorites are pinned
//! - Automatically switches to a single-row horizontally scrollable compact
//!   avatar strip when > 3 favorites are pinned so the list below keeps its space
//! - Mounts the compact horizontal `scroll()` persistently outside the list
//!   body so streaming deltas, activity timestamp ticks, and badge updates
//!   never reset the user's horizontal scroll offset back to `x = 0`
//! - Triggers the shared cross-root Hover Summary Card on pointer dwell

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_core::prelude::*;
use vibex_core::{
    BotAvatar, BotAvatarColor, BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot,
};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live_passive, bot_group_avatar},
    bridge::{
        BotSidebarMultiInstanceMode, BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot,
        BotSpaceViewTarget, OverlayDismissScope, SidebarHoverTarget,
    },
    theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha},
};

use super::{
    BotSidebarCategory, BotSidebarSignals, SidebarContextMenuState, SidebarContextTarget,
    bot_matches_category, bot_passes_extra_filters, compute_sidebar_category_tabs,
    hover_card::{clear_hover_immediately, schedule_hover_clear, schedule_hover_preview},
    render_inline_tag_pill, resolve_effective_category, room_passes_extra_filters,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FavoritesLayoutMode {
    Hidden,
    Showcase,
    CompactStrip,
}

#[derive(Clone, PartialEq)]
enum FavoriteTileKind {
    Bot {
        bot_id: BotId,
        avatar: BotAvatar,
        expression: BotExpressionState,
        tile_color: BotAvatarColor,
        tag_label: Option<String>,
    },
    Room {
        room_id: String,
        members: Vec<(BotAvatar, BotExpressionState)>,
    },
}

#[derive(Clone, PartialEq)]
struct FavoriteTileMemo {
    kind: FavoriteTileKind,
    name: String,
    is_selected: bool,
    unread: usize,
    is_working: bool,
    needs_attention: bool,
}

impl FavoriteTileMemo {
    fn hover_target(&self) -> SidebarHoverTarget {
        match &self.kind {
            FavoriteTileKind::Bot { bot_id, .. } => SidebarHoverTarget::Bot(bot_id.clone()),
            FavoriteTileKind::Room { room_id, .. } => SidebarHoverTarget::Room(room_id.clone()),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct FavoritesMemo {
    runtime_id: Option<String>,
    is_online: bool,
    items: Vec<FavoriteTileMemo>,
    theme: SpaceTheme,
}

impl FavoritesMemo {
    fn layout_mode(&self) -> FavoritesLayoutMode {
        match self.items.len() {
            0 => FavoritesLayoutMode::Hidden,
            1..=3 => FavoritesLayoutMode::Showcase,
            _ => FavoritesLayoutMode::CompactStrip,
        }
    }
}

pub(crate) fn build_favorites_memo(
    snap: &BotSpaceSnapshot,
    signals: BotSidebarSignals,
    theme: SpaceTheme,
) -> Option<FavoritesMemo> {
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let tabs = compute_sidebar_category_tabs(snap);
    let active_category = resolve_effective_category(signals.active_category.get(), &tabs);
    if active_category == BotSidebarCategory::Linked {
        return None;
    }
    let hide_paused = signals.hide_paused.get();
    let active_only = signals.active_only.get();

    if !snap.runtime_sections.is_empty() {
        match snap.multi_instance_mode {
            BotSidebarMultiInstanceMode::Grouped => return None,
            BotSidebarMultiInstanceMode::Tabs => {
                if let Some(section) = snap.selected_runtime_section()
                    && !section.is_focal
                {
                    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
                        section.statuses.iter().map(|s| (&s.bot.id, s)).collect();
                    let room_by_id: HashMap<&str, &BotRoomRecord> =
                        section.rooms.iter().map(|r| (r.id.as_str(), r)).collect();

                    let matching_bot_ids: HashSet<&BotId> = if !matches!(
                        active_category,
                        BotSidebarCategory::All
                            | BotSidebarCategory::Bots
                            | BotSidebarCategory::Cloud
                    ) {
                        HashSet::new()
                    } else {
                        section
                            .statuses
                            .iter()
                            .filter(|s| {
                                if !bot_matches_category(s, active_category)
                                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                                {
                                    return false;
                                }
                                if query.is_empty() {
                                    return true;
                                }
                                let tag_hit = section
                                    .bot_tags
                                    .get(&s.bot.id)
                                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                                s.bot.name.to_ascii_lowercase().contains(&query)
                                    || s.bot.description.to_ascii_lowercase().contains(&query)
                                    || tag_hit
                            })
                            .map(|s| &s.bot.id)
                            .collect()
                    };
                    let matching_room_ids: HashSet<&str> = if !matches!(
                        active_category,
                        BotSidebarCategory::All | BotSidebarCategory::Groups
                    ) {
                        HashSet::new()
                    } else {
                        section
                            .rooms
                            .iter()
                            .filter(|r| {
                                let unread = if section.is_online {
                                    section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                                } else {
                                    0
                                };
                                room_passes_extra_filters(unread, active_only)
                                    && (query.is_empty()
                                        || r.title.to_ascii_lowercase().contains(&query))
                            })
                            .map(|r| r.id.as_str())
                            .collect()
                    };

                    let mut items = Vec::new();
                    for key in &section.pinned_keys {
                        if let Some(raw_bid) = key.strip_prefix("bot:") {
                            if let Some(s) = section
                                .statuses
                                .iter()
                                .find(|s| s.bot.id.as_str() == raw_bid)
                                .filter(|s| matching_bot_ids.contains(&s.bot.id))
                            {
                                items.push(FavoriteTileMemo {
                                    kind: FavoriteTileKind::Bot {
                                        bot_id: s.bot.id.clone(),
                                        avatar: s.bot.avatar.clone(),
                                        expression: if section.is_online {
                                            s.expression
                                        } else {
                                            BotExpressionState::Idle
                                        },
                                        tile_color: s.bot.avatar.tile_color,
                                        tag_label: section.bot_tags.get(&s.bot.id).cloned(),
                                    },
                                    name: s.bot.name.clone(),
                                    is_selected: false,
                                    unread: if section.is_online { s.unread_count } else { 0 },
                                    is_working: section.is_online
                                        && (matches!(s.expression, BotExpressionState::Working)
                                            || !s.active_workers.is_empty()),
                                    needs_attention: !s.needs_you.is_empty(),
                                });
                            }
                        } else if let Some(raw_rid) = key.strip_prefix("room:")
                            && let Some(r) = room_by_id
                                .get(raw_rid)
                                .copied()
                                .filter(|r| matching_room_ids.contains(r.id.as_str()))
                        {
                            let members = r
                                .member_bot_ids
                                .iter()
                                .filter_map(|id| status_by_id.get(id))
                                .take(3)
                                .map(|s| {
                                    (
                                        s.bot.avatar.clone(),
                                        if section.is_online {
                                            s.expression
                                        } else {
                                            BotExpressionState::Idle
                                        },
                                    )
                                })
                                .collect();
                            items.push(FavoriteTileMemo {
                                kind: FavoriteTileKind::Room {
                                    room_id: r.id.clone(),
                                    members,
                                },
                                name: r.title.clone(),
                                is_selected: false,
                                unread: if section.is_online {
                                    section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                                } else {
                                    0
                                },
                                is_working: false,
                                needs_attention: false,
                            });
                        }
                    }

                    return Some(FavoritesMemo {
                        runtime_id: Some(section.runtime_id.clone()),
                        is_online: section.is_online,
                        items,
                        theme,
                    });
                }
            }
            BotSidebarMultiInstanceMode::Single => {}
        }
    }

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let room_by_id: HashMap<&str, &BotRoomRecord> =
        snap.rooms.iter().map(|r| (r.id.as_str(), r)).collect();

    let matching_bot_ids: HashSet<&BotId> = if !matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Bots | BotSidebarCategory::Cloud
    ) {
        HashSet::new()
    } else {
        snap.statuses
            .iter()
            .filter(|s| {
                if !bot_matches_category(s, active_category)
                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                {
                    return false;
                }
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
            .map(|s| &s.bot.id)
            .collect()
    };
    let matching_room_ids: HashSet<&str> = if !matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Groups
    ) {
        HashSet::new()
    } else {
        snap.rooms
            .iter()
            .filter(|r| {
                let unread = snap.room_unread_counts.get(&r.id).copied().unwrap_or(0);
                room_passes_extra_filters(unread, active_only)
                    && (query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            })
            .map(|r| r.id.as_str())
            .collect()
    };

    let mut items = Vec::new();
    for key in &snap.pinned_keys {
        if let Some(raw_bid) = key.strip_prefix("bot:") {
            if let Some(s) = snap
                .statuses
                .iter()
                .find(|s| s.bot.id.as_str() == raw_bid)
                .filter(|s| matching_bot_ids.contains(&s.bot.id))
            {
                let is_selected =
                    matches!(&snap.target, BotSpaceViewTarget::Bot(id) if id == &s.bot.id);
                items.push(FavoriteTileMemo {
                    kind: FavoriteTileKind::Bot {
                        bot_id: s.bot.id.clone(),
                        avatar: s.bot.avatar.clone(),
                        expression: s.expression,
                        tile_color: s.bot.avatar.tile_color,
                        tag_label: snap.bot_tags.get(&s.bot.id).cloned(),
                    },
                    name: s.bot.name.clone(),
                    is_selected,
                    unread: s.unread_count,
                    is_working: matches!(s.expression, BotExpressionState::Working)
                        || !s.active_workers.is_empty(),
                    needs_attention: !s.needs_you.is_empty(),
                });
            }
        } else if let Some(raw_rid) = key.strip_prefix("room:")
            && let Some(r) = room_by_id
                .get(raw_rid)
                .copied()
                .filter(|r| matching_room_ids.contains(r.id.as_str()))
        {
            let is_selected = matches!(&snap.target, BotSpaceViewTarget::Room(id) if id == &r.id);
            let members = r
                .member_bot_ids
                .iter()
                .filter_map(|id| status_by_id.get(id))
                .take(3)
                .map(|s| (s.bot.avatar.clone(), s.expression))
                .collect();
            items.push(FavoriteTileMemo {
                kind: FavoriteTileKind::Room {
                    room_id: r.id.clone(),
                    members,
                },
                name: r.title.clone(),
                is_selected,
                unread: snap.room_unread_counts.get(&r.id).copied().unwrap_or(0),
                is_working: false,
                needs_attention: false,
            });
        }
    }

    Some(FavoritesMemo {
        runtime_id: None,
        is_online: true,
        items,
        theme,
    })
}

/// Mounts the Favorites showcase persistently outside `scroll_body` so its
/// horizontal `scroll()` container for 4+ pinned favorites survives streaming
/// updates, list activity reorders, and badge/selection changes without
/// resetting the horizontal scroll offset back to `x = 0`.
pub(crate) fn render_persistent_favorites_host(
    sidebar_body_memo: Memo<BotSpaceSnapshot>,
    theme_memo: Memo<SpaceTheme>,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement + use<> {
    let favorites_memo = computed(move || {
        let theme = theme_memo.get();
        sidebar_body_memo.with(|snap| build_favorites_memo(snap, signals, theme))
    });
    let layout_mode_memo = computed(move || {
        favorites_memo.with(|memo| {
            memo.as_ref()
                .map_or(FavoritesLayoutMode::Hidden, FavoritesMemo::layout_mode)
        })
    });

    dynamic(move || match layout_mode_memo.get() {
        FavoritesLayoutMode::Hidden => view().w_full().into_element(),
        FavoritesLayoutMode::Showcase => {
            let b = bridge.clone();
            dynamic(move || {
                let Some(memo) = favorites_memo.get() else {
                    return view().w_full().into_element();
                };
                render_favorites_showcase(&memo, b.clone(), signals, avatar_clock).into_element()
            })
            .into_element()
        }
        FavoritesLayoutMode::CompactStrip => {
            let b = bridge.clone();
            view()
                .w_full()
                .px(px(10.0))
                .pt(px(2.0))
                .pb(px(6.0))
                .child(scroll().horizontal().w_full().child(dynamic(move || {
                    let Some(memo) = favorites_memo.get() else {
                        return view().into_element();
                    };
                    render_favorites_compact_strip(&memo, b.clone(), signals, avatar_clock)
                        .into_element()
                })))
                .into_element()
        }
    })
}

fn render_favorites_showcase(
    memo: &FavoritesMemo,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let mut section = view().w_full().px(px(10.0));
    if memo.items.is_empty() {
        return section;
    }

    if memo.items.len() == 1 {
        section = section
            .pt(px(2.0))
            .pb(px(8.0))
            .items_center()
            .child(render_favorite_tile(
                &memo.items[0],
                memo.runtime_id.as_deref(),
                memo.is_online,
                memo.theme,
                bridge,
                signals,
                avatar_clock,
                true,
                false,
            ));
    } else {
        let mut row = view()
            .w_full()
            .flex_row()
            .items_start()
            .justify_center()
            .gap(px(6.0));
        for item in &memo.items {
            row = row.child(render_favorite_tile(
                item,
                memo.runtime_id.as_deref(),
                memo.is_online,
                memo.theme,
                bridge.clone(),
                signals,
                avatar_clock,
                false,
                false,
            ));
        }
        section = section.pt(px(2.0)).pb(px(8.0)).child(row);
    }
    section
}

fn render_favorites_compact_strip(
    memo: &FavoritesMemo,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let mut strip = view().flex_row().items_center().gap(px(4.0)).pb(px(2.0));
    for item in &memo.items {
        strip = strip.child(render_favorite_tile(
            item,
            memo.runtime_id.as_deref(),
            memo.is_online,
            memo.theme,
            bridge.clone(),
            signals,
            avatar_clock,
            false,
            true,
        ));
    }
    strip
}

#[allow(clippy::too_many_arguments)]
fn render_favorite_tile(
    item: &FavoriteTileMemo,
    runtime_id: Option<&str>,
    is_online: bool,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
    single_hero: bool,
    compact_strip: bool,
) -> impl IntoElement {
    let is_mirrored = runtime_id.is_some();
    let is_selected = !is_mirrored && item.is_selected;
    let cmd = match (&item.kind, runtime_id) {
        (FavoriteTileKind::Bot { bot_id, .. }, None) => BotSpaceCommand::SelectBot(bot_id.clone()),
        (FavoriteTileKind::Room { room_id, .. }, None) => {
            BotSpaceCommand::SelectRoom(room_id.clone())
        }
        (FavoriteTileKind::Bot { bot_id, .. }, Some(rt_id)) => BotSpaceCommand::SelectScopedBot {
            runtime_id: rt_id.to_string(),
            bot_id: bot_id.clone(),
        },
        (FavoriteTileKind::Room { room_id, .. }, Some(rt_id)) => {
            BotSpaceCommand::SelectScopedRoom {
                runtime_id: rt_id.to_string(),
                room_id: room_id.clone(),
            }
        }
    };

    let (ring_col, soft_tint, tag_label) = match &item.kind {
        FavoriteTileKind::Bot {
            tile_color,
            tag_label,
            ..
        } => {
            let pal = bot_palette(*tile_color, theme.dark);
            (pal.accent, pal.soft_tint, tag_label.as_deref())
        }
        FavoriteTileKind::Room { .. } => (theme.primary, theme.sidebar_control_active(), None),
    };

    let tile_bg = if is_selected {
        soft_tint
    } else {
        theme.sidebar_bg
    };

    let bot_av_size = if single_hero {
        58.0
    } else if compact_strip {
        38.0
    } else {
        48.0
    };
    let room_av_size = if single_hero {
        52.0
    } else if compact_strip {
        34.0
    } else {
        44.0
    };

    let avatar_node = match &item.kind {
        FavoriteTileKind::Bot {
            bot_id,
            avatar,
            expression,
            ..
        } => view().child(bot_avatar_live_passive(
            bot_id.as_str(),
            avatar,
            *expression,
            bot_av_size,
            theme.dark,
            false,
            avatar_clock,
        )),
        FavoriteTileKind::Room { members, .. } => {
            view().child(bot_group_avatar(members, room_av_size, tile_bg, theme.dark))
        }
    };

    let mut avatar_frame = view().relative().child(avatar_node);
    if item.unread > 0 {
        avatar_frame = avatar_frame.child(
            view()
                .absolute()
                .top(px(0.0))
                .right(px(0.0))
                .min_w(px(15.0))
                .h(px(15.0))
                .px(px(3.5))
                .rounded_full()
                .bg(theme.success)
                .border(px(1.5))
                .border_color(tile_bg)
                .items_center()
                .justify_center()
                .child(
                    text(item.unread.to_string())
                        .text_size(px(8.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    } else if item.is_working || item.needs_attention || (is_mirrored && !is_online) {
        let dot_col = if item.needs_attention {
            theme.warning
        } else if item.is_working {
            ring_col
        } else {
            theme.fg_muted
        };
        let mut dot = view()
            .absolute()
            .bottom(px(1.0))
            .right(px(1.0))
            .size(px(8.5))
            .rounded_full()
            .bg(dot_col)
            .border(px(1.6))
            .border_color(tile_bg);
        if item.is_working || item.needs_attention {
            dot = dot.animate_pulse();
        }
        avatar_frame = avatar_frame.child(dot);
    }

    let mut tile = if is_mirrored {
        view()
            .on_press(move |_ev: &PressEvent| {
                signals.close_menus();
                bridge.send(cmd.clone());
            })
            .bg(Hsla::transparent_black())
    } else {
        let ctx_target = match &item.kind {
            FavoriteTileKind::Bot { bot_id, .. } => SidebarContextTarget::Bot(bot_id.clone()),
            FavoriteTileKind::Room { room_id, .. } => SidebarContextTarget::Room(room_id.clone()),
        };
        let b_ctx = bridge.clone();
        let b_enter = bridge.clone();
        let b_leave = bridge.clone();
        let b_press = bridge;
        let hover_target = item.hover_target();
        let ctx_target_bg = ctx_target.clone();
        let ctx_target_border = ctx_target.clone();
        let tile_height = signal(64.0_f32);

        view()
            .on_layout(move |bounds: &Bounds<Points>| {
                let h = bounds.size.height.0;
                if h > 1.0 && (tile_height.get_untracked() - h).abs() > 0.5 {
                    tile_height.set(h);
                }
            })
            .on_mouse_enter(move |ev: &MouseEvent| {
                signals.clear_hovered_row();
                let tile_center_y =
                    ev.page_position.y.0 - ev.position.y.0 + tile_height.get_untracked() * 0.5;
                schedule_hover_preview(signals, &b_enter, hover_target.clone(), tile_center_y);
            })
            .on_mouse_leave(move |_ev: &MouseEvent| {
                schedule_hover_clear(signals, &b_leave);
            })
            .on_press(move |_ev: &PressEvent| {
                clear_hover_immediately(signals, &b_press);
                signals.close_menus();
                b_press.send(cmd.clone());
            })
            .on_context_menu(move |ev: &ContextMenuEvent| {
                clear_hover_immediately(signals, &b_ctx);
                b_ctx.dismiss_overlays(OverlayDismissScope::Main);
                signals.filter_menu_open.set(false);
                signals.create_menu_open.set(false);
                signals.context_menu.set(Some(SidebarContextMenuState {
                    target: ctx_target.clone(),
                    x: ev.page_position.x.0,
                    y: ev.page_position.y.0,
                    delete_armed: false,
                }));
            })
            .border_1()
            .border_color(move || {
                let is_ctx = signals.context_menu.with(|m| {
                    matches!(m, Some(SidebarContextMenuState { target, .. }) if *target == ctx_target_border)
                });
                if is_ctx {
                    with_alpha(theme.fg, 0.16)
                } else {
                    Hsla::transparent_black()
                }
            })
            .bg(move || {
                let is_ctx = signals.context_menu.with(|m| {
                    matches!(m, Some(SidebarContextMenuState { target, .. }) if *target == ctx_target_bg)
                });
                if is_selected {
                    soft_tint
                } else if is_ctx {
                    theme.sidebar_hover_surface()
                } else {
                    Hsla::transparent_black()
                }
            })
    };

    tile = tile
        .px(px(if single_hero {
            16.0
        } else if compact_strip {
            5.0
        } else {
            6.0
        }))
        .py(px(if single_hero {
            8.0
        } else if compact_strip {
            5.0
        } else {
            6.0
        }))
        .rounded(px(if compact_strip { 10.0 } else { 14.0 }))
        .items_center()
        .gap(px(if compact_strip { 3.0 } else { 4.0 }))
        .cursor_pointer()
        .transition_all()
        .duration(150.0)
        .ease_out()
        .hover(move |s| s.bg(theme.sidebar_hover_surface()).scale(1.03))
        .active(|s| s.scale(0.96));

    if compact_strip {
        tile = tile.w(px(56.0)).flex_shrink_0();
    } else if !single_hero {
        tile = tile.w(px(76.0)).min_w(px(0.0));
    }

    let name_color = if is_mirrored {
        if single_hero {
            if is_online {
                theme.fg
            } else {
                with_alpha(theme.fg, 0.72)
            }
        } else if is_online {
            theme.fg_secondary
        } else {
            with_alpha(theme.fg_secondary, 0.72)
        }
    } else if is_selected || single_hero {
        theme.fg
    } else {
        theme.fg_secondary
    };

    tile = tile.child(avatar_frame).child(
        text(item.name.clone())
            .max_w(px(if single_hero {
                180.0
            } else if compact_strip {
                50.0
            } else {
                70.0
            }))
            .text_size(px(if single_hero {
                12.5
            } else if compact_strip {
                10.5
            } else {
                11.5
            }))
            .font_weight(if is_selected || single_hero {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(name_color)
            .truncate(),
    );

    if !compact_strip && let Some(tag) = tag_label {
        tile = tile.child(render_inline_tag_pill(tag, theme, !single_hero));
    }

    tile
}
