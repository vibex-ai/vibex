//! Pinned Favorites Showcase at the top of the Bot left sidebar.

use std::{collections::HashMap, sync::Arc};

use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live_passive, bot_group_avatar},
    bridge::{
        BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotSpaceViewTarget, OverlayDismissScope,
    },
    theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha},
};

use super::{
    BotSidebarSignals, SidebarContextMenuState, SidebarContextTarget, render_inline_tag_pill,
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

    section = section.pt(px(2.0)).pb(px(8.0)).gap(px(5.0));
    if entries.len() == 1 {
        section = section.items_center().child(render_favorite_tile(
            &entries[0],
            snap,
            status_by_id,
            theme,
            bridge,
            signals,
            avatar_clock,
            true,
        ));
    } else {
        for chunk in entries.chunks(3) {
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
                    status_by_id,
                    theme,
                    bridge.clone(),
                    signals,
                    avatar_clock,
                    false,
                ));
            }
            section = section.child(row);
        }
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

    let bot_av_size = if single_hero { 54.0 } else { 44.0 };
    let room_av_size = if single_hero { 48.0 } else { 40.0 };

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
                .min_w(px(16.0))
                .h(px(16.0))
                .px(px(4.0))
                .rounded_full()
                .bg(theme.success)
                .border(px(1.5))
                .border_color(tile_bg)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.0))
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
                .size(px(9.5))
                .rounded_full()
                .bg(dot_col)
                .border(px(1.8))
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
            signals.create_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: ctx_target.clone(),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .px(px(if single_hero { 16.0 } else { 6.0 }))
        .py(px(if single_hero { 8.0 } else { 6.0 }))
        .rounded(px(14.0))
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
                theme.surface_hover
            } else {
                Hsla::transparent_black()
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
        tile = tile.w(px(76.0)).min_w(px(0.0));
    }

    tile = tile.child(avatar_frame).child(
        text(entry.name().to_string())
            .max_w(px(if single_hero { 180.0 } else { 70.0 }))
            .text_size(px(if single_hero { 12.5 } else { 11.5 }))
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
