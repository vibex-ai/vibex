//! Pinned Favorites Showcase at the top of the Bot left sidebar.
//! - Keeps Vibex's signature centered showcase when <= 3 favorites are pinned
//! - Automatically switches to a single-row horizontally scrollable compact
//!   avatar strip when > 3 favorites are pinned so the list below keeps its space
//! - Triggers the shared cross-root Hover Summary Card on pointer dwell

use std::{collections::HashMap, sync::Arc};

use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live_passive, bot_group_avatar},
    bridge::{
        BotRuntimeSectionSnapshot, BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot,
        BotSpaceViewTarget, OverlayDismissScope, SidebarHoverTarget,
    },
    theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha},
};

use super::{
    BotSidebarSignals, SidebarContextMenuState, SidebarContextTarget,
    hover_card::{clear_hover_immediately, schedule_hover_clear, schedule_hover_preview},
    render_inline_tag_pill,
};

pub(crate) enum FavoriteEntry<'a> {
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

    fn hover_target(&self) -> SidebarHoverTarget {
        match self {
            Self::Bot(s) => SidebarHoverTarget::Bot(s.bot.id.clone()),
            Self::Room(r) => SidebarHoverTarget::Room(r.id.clone()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_favorites_section(
    entries: &[FavoriteEntry<'_>],
    snap: &BotSpaceSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let mut section = view().w_full().px(px(10.0));
    if entries.is_empty() {
        return section;
    }

    if entries.len() == 1 {
        section = section
            .pt(px(2.0))
            .pb(px(8.0))
            .items_center()
            .child(render_favorite_tile(
                &entries[0],
                snap,
                status_by_id,
                theme,
                bridge,
                signals,
                avatar_clock,
                true,
                false,
            ));
    } else if entries.len() <= 3 {
        let mut row = view()
            .w_full()
            .flex_row()
            .items_start()
            .justify_center()
            .gap(px(6.0));
        for entry in entries {
            row = row.child(render_favorite_tile(
                entry,
                snap,
                status_by_id,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
                false,
                false,
            ));
        }
        section = section.pt(px(2.0)).pb(px(8.0)).child(row);
    } else {
        // Compact single-row horizontal scrollable avatar strip for 4+ favorites
        let mut strip = view().flex_row().items_center().gap(px(4.0)).pb(px(2.0));
        for entry in entries {
            strip = strip.child(render_favorite_tile(
                entry,
                snap,
                status_by_id,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
                false,
                true,
            ));
        }
        section = section
            .pt(px(2.0))
            .pb(px(6.0))
            .child(scroll().horizontal().w_full().child(strip));
    }
    section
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
    compact_strip: bool,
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
            theme.sidebar_control_active(),
            None,
        ),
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
                    text(unread.to_string())
                        .text_size(px(8.5))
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
                .bottom(px(1.0))
                .right(px(1.0))
                .size(px(8.5))
                .rounded_full()
                .bg(dot_col)
                .border(px(1.6))
                .border_color(tile_bg)
                .animate_pulse(),
        );
    }

    let b_ctx = bridge.clone();
    let b_enter = bridge.clone();
    let b_leave = bridge.clone();
    let b_press = bridge;
    let hover_target = entry.hover_target();
    let ctx_target_bg = ctx_target.clone();
    let ctx_target_border = ctx_target.clone();

    let tile_height = signal(64.0_f32);
    let mut tile = view()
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

    tile = tile.child(avatar_frame).child(
        text(entry.name().to_string())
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
            .text_color(if is_selected || single_hero {
                theme.fg
            } else {
                theme.fg_secondary
            })
            .truncate(),
    );

    if !compact_strip && let Some(tag) = tag_label {
        tile = tile.child(render_inline_tag_pill(&tag, theme, !single_hero));
    }

    tile
}

/// Mirrored read-only Favorites Showcase for non-focal / offline tabs in
/// multi-instance `Tabs` mode, preserving visual layout parity with the focal
/// instance while routing taps to that runtime via `SelectScopedBot` / `SelectScopedRoom`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_mirrored_favorites_section(
    entries: &[FavoriteEntry<'_>],
    section: &BotRuntimeSectionSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let mut container = view().w_full().px(px(10.0));
    if entries.is_empty() {
        return container;
    }

    if entries.len() == 1 {
        container =
            container
                .pt(px(2.0))
                .pb(px(8.0))
                .items_center()
                .child(render_mirrored_favorite_tile(
                    &entries[0],
                    section,
                    status_by_id,
                    theme,
                    bridge,
                    signals,
                    avatar_clock,
                    true,
                    false,
                ));
    } else if entries.len() <= 3 {
        let mut row = view()
            .w_full()
            .flex_row()
            .items_start()
            .justify_center()
            .gap(px(6.0));
        for entry in entries {
            row = row.child(render_mirrored_favorite_tile(
                entry,
                section,
                status_by_id,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
                false,
                false,
            ));
        }
        container = container.pt(px(2.0)).pb(px(8.0)).child(row);
    } else {
        let mut strip = view().flex_row().items_center().gap(px(4.0)).pb(px(2.0));
        for entry in entries {
            strip = strip.child(render_mirrored_favorite_tile(
                entry,
                section,
                status_by_id,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
                false,
                true,
            ));
        }
        container = container
            .pt(px(2.0))
            .pb(px(6.0))
            .child(scroll().horizontal().w_full().child(strip));
    }
    container
}

#[allow(clippy::too_many_arguments)]
fn render_mirrored_favorite_tile(
    entry: &FavoriteEntry<'_>,
    section: &BotRuntimeSectionSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
    single_hero: bool,
    compact_strip: bool,
) -> impl IntoElement {
    let runtime_id = section.runtime_id.clone();
    let cmd = match entry {
        FavoriteEntry::Bot(s) => BotSpaceCommand::SelectScopedBot {
            runtime_id,
            bot_id: s.bot.id.clone(),
        },
        FavoriteEntry::Room(r) => BotSpaceCommand::SelectScopedRoom {
            runtime_id,
            room_id: r.id.clone(),
        },
    };

    let (unread, is_working, needs_attention, ring_col, tag_label) = match entry {
        FavoriteEntry::Bot(s) => {
            let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
            (
                if section.is_online { s.unread_count } else { 0 },
                section.is_online
                    && (matches!(s.expression, BotExpressionState::Working)
                        || !s.active_workers.is_empty()),
                !s.needs_you.is_empty(),
                pal.accent,
                section.bot_tags.get(&s.bot.id).cloned(),
            )
        }
        FavoriteEntry::Room(r) => (
            if section.is_online {
                section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
            } else {
                0
            },
            false,
            false,
            theme.primary,
            None,
        ),
    };

    let tile_bg = theme.sidebar_bg;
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

    let avatar_node = match entry {
        FavoriteEntry::Bot(s) => view().child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            if section.is_online {
                s.expression
            } else {
                BotExpressionState::Idle
            },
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
                    text(unread.to_string())
                        .text_size(px(8.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    } else if is_working || needs_attention || !section.is_online {
        let dot_col = if needs_attention {
            theme.warning
        } else if is_working {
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
        if is_working || needs_attention {
            dot = dot.animate_pulse();
        }
        avatar_frame = avatar_frame.child(dot);
    }

    let mut tile = view()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            bridge.send(cmd.clone());
        })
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
        .bg(Hsla::transparent_black())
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

    let name_color = if single_hero {
        if section.is_online {
            theme.fg
        } else {
            with_alpha(theme.fg, 0.72)
        }
    } else if section.is_online {
        theme.fg_secondary
    } else {
        with_alpha(theme.fg_secondary, 0.72)
    };

    tile = tile.child(avatar_frame).child(
        text(entry.name().to_string())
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
            .font_weight(if single_hero {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(name_color)
            .truncate(),
    );

    if !compact_strip && let Some(tag) = tag_label {
        tile = tile.child(render_inline_tag_pill(&tag, theme, !single_hero));
    }

    tile
}
