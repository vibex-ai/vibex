//! Classic Contact-Sheet Bot Inspector Hero:
//! - Preserves Vibex's signature floating draggable 3D Bot avatar, centered name
//!   (click to inline-rename) + status pill, role subtitle, 4 rounded quick-action
//!   tiles (`Pause` | `New topic` | `SOUL` | `Export`), and `Details | Library |
//!   Computer` segmented tabs.
//! - Keeps a minimal top-right (`⭐` beside the drawer's `×` close button).
//! - Smoothly yields to a pinned 46px compact header bar when scrolling down
//!   through long Details / Library / Computer cards (clicking jumps back to top).

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    BotAvatar, BotAvatarKind, BotBackingKind, BotExecutionPolicy, BotExpressionState,
    BotItemStatus, BotStatusSnapshot, CloudAssistantConnectionState,
};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_circle, bot_avatar_live},
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    controls::{badge_pill, icon_btn, resolved_bot_description, segmented_tabs},
    icons,
    theme::{SpaceTheme, with_alpha},
};

use super::{BotInspectorRoute, BotInspectorSignals, primitives::contact_action_tile};

/// Scroll offset (logical px) above which the full Contact-Sheet Hero yields to
/// the pinned 46px compact header bar.
pub(crate) const COMPACT_HEADER_ENTER_Y: f32 = 176.0;

/// Lower hysteresis threshold (logical px) below which the sticky compact bar
/// yields back to the scrollable 3D Hero without boundary flicker.
pub(crate) const COMPACT_HEADER_EXIT_Y: f32 = 132.0;

/// Computes the next sticky compact header visibility using hysteresis so small
/// scroll reversals around the threshold never flicker.
pub(crate) fn resolve_compact_header_state(currently_compact: bool, scroll_y: f32) -> bool {
    if currently_compact {
        scroll_y >= COMPACT_HEADER_EXIT_Y
    } else {
        scroll_y > COMPACT_HEADER_ENTER_Y
    }
}

/// Visual presentation for the classic status pill beside the Bot name and in
/// the pinned compact header.
#[derive(Clone)]
pub(crate) struct BotHeroStatusBadge {
    pub label: String,
    pub bg: Hsla,
    pub fg: Hsla,
    pub dot_color: Hsla,
    pub pulse: bool,
}

pub(crate) fn build_hero_status_badge(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
) -> BotHeroStatusBadge {
    let locale = snap.locale;
    let bot = &status.bot;
    let needs_you_count = status
        .open_items
        .iter()
        .filter(|i| i.status == BotItemStatus::NeedsYou)
        .count()
        .max(status.needs_you.len());
    let is_working = matches!(status.expression, BotExpressionState::Working)
        || !status.active_workers.is_empty();

    if bot.backing_kind == BotBackingKind::CloudAssistant {
        let account = crate::cloud_assistant::account_for_bot(snap, &bot.id);
        let conn_state = account.map(|a| a.connection_state);
        if let Some(state) = conn_state
            && state != CloudAssistantConnectionState::Ready
        {
            let (label, color) =
                crate::cloud_assistant::connection_state_badge(state, locale, theme);
            return BotHeroStatusBadge {
                label: label.to_string(),
                bg: with_alpha(color, 0.14),
                fg: color,
                dot_color: color,
                pulse: false,
            };
        }
        if bot.paused {
            return BotHeroStatusBadge {
                label: locale.tr("Paused", "已暂停", "已暫停").to_string(),
                bg: with_alpha(theme.warning, 0.14),
                fg: theme.warning,
                dot_color: theme.warning,
                pulse: false,
            };
        }
        if needs_you_count > 0 {
            return BotHeroStatusBadge {
                label: locale.tr_fmt(
                    "{count} need you",
                    "{count} 待确认",
                    "{count} 待確認",
                    &[("count", needs_you_count.to_string())],
                ),
                bg: with_alpha(theme.warning, 0.15),
                fg: theme.warning,
                dot_color: theme.warning,
                pulse: false,
            };
        }
        if is_working {
            return BotHeroStatusBadge {
                label: locale.tr("Working", "处理中", "處理中").to_string(),
                bg: theme.surface_subtle,
                fg: theme.fg_secondary,
                dot_color: theme.success,
                pulse: true,
            };
        }
        return BotHeroStatusBadge {
            label: locale.tr("Ready", "已连接", "已連線").to_string(),
            bg: with_alpha(theme.success, 0.13),
            fg: theme.success,
            dot_color: theme.success,
            pulse: false,
        };
    }

    if bot.paused {
        BotHeroStatusBadge {
            label: locale.tr("Paused", "已暂停", "已暫停").to_string(),
            bg: with_alpha(theme.warning, 0.14),
            fg: theme.warning,
            dot_color: theme.warning,
            pulse: false,
        }
    } else if needs_you_count > 0 {
        BotHeroStatusBadge {
            label: locale.tr_fmt(
                "{count} need you",
                "{count} 待确认",
                "{count} 待確認",
                &[("count", needs_you_count.to_string())],
            ),
            bg: with_alpha(theme.warning, 0.15),
            fg: theme.warning,
            dot_color: theme.warning,
            pulse: false,
        }
    } else if is_working {
        BotHeroStatusBadge {
            label: locale.tr("Working", "处理中", "處理中").to_string(),
            bg: theme.surface_subtle,
            fg: theme.fg_secondary,
            dot_color: theme.success,
            pulse: true,
        }
    } else {
        BotHeroStatusBadge {
            label: locale.tr("Active", "在线", "在線").to_string(),
            bg: with_alpha(theme.success, 0.13),
            fg: theme.success,
            dot_color: theme.success,
            pulse: false,
        }
    }
}

/// Resolves the live 3D avatar preview model (honoring in-progress edits).
pub(crate) fn resolve_hero_avatar(
    status: &BotStatusSnapshot,
    sig: BotInspectorSignals,
) -> BotAvatar {
    let preview_color = sig.profile_color.get();
    let preview_custom = sig.profile_custom_silhouette.get();
    BotAvatar {
        kind: match preview_custom {
            Some(spec) => BotAvatarKind::Silhouette { spec },
            None => status.bot.avatar.kind.clone(),
        },
        tile_color: preview_color,
        outfit: status.bot.avatar.outfit,
        revision: status.bot.avatar.revision,
    }
}

/// Renders the work-mode segmented switcher (`Activity | Library | Access` for
/// local Bots, or `Activity | Delegation` for Cloud Assistants).
pub(crate) fn render_work_segmented_tabs(
    active_tab: usize,
    is_cloud: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
    scroll_ref: ElementRef,
) -> AnyElement {
    let on_select = move |idx: usize| {
        if sig.tab.get_untracked() != idx {
            sig.tab.set(idx);
            sig.compact_header.set(false);
            sig.work_scroll_y.set(0.0);
            scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
        }
    };
    if is_cloud {
        let tabs = [
            (locale.tr("Activity", "动态", "動態"), 0),
            (locale.tr("Delegation", "委派授权", "委派授權"), 1),
        ];
        segmented_tabs(&tabs, active_tab, theme, on_select).into_element()
    } else {
        let tabs = [
            (locale.tr("Activity", "动态", "動態"), 0),
            (locale.tr("Library", "知识库", "知識庫"), 1),
            (locale.tr("Access", "设备与权限", "裝置與權限"), 2),
        ];
        segmented_tabs(&tabs, active_tab, theme, on_select).into_element()
    }
}

/// Scrollable classic Contact-Sheet Hero:
/// 82px floating draggable 3D Bot avatar, inline-editable Name + status pill,
/// optional tag & subtitle, 4 rounded quick-action tiles, and 3 segmented tabs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_scrollable_bot_hero(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    hero_avatar: &BotAvatar,
    status_badge: &BotHeroStatusBadge,
    active_tab: usize,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
    scroll_ref: ElementRef,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let is_cloud = bot.backing_kind == BotBackingKind::CloudAssistant;
    let cloud_account = is_cloud
        .then(|| crate::cloud_assistant::account_for_bot(snap, &bot.id))
        .flatten();
    let is_narrow = sig.is_narrow();
    let is_paused = bot.paused;
    let has_soul_drift = !is_cloud
        && snap
            .direct_memory
            .as_ref()
            .is_some_and(|m| m.soul_drift.is_some());
    let current_tag = snap
        .bot_tags
        .get(&bot.id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    let resolved_desc = resolved_bot_description(bot, locale);
    let name_editing = sig.hero_name_editing.get();
    let name_and_status: AnyElement = if name_editing {
        let bid_submit = bot.id.clone();
        let bid_save = bot.id.clone();
        let desc_submit = resolved_desc.clone();
        let desc_save = resolved_desc.clone();
        let tile_color = bot.avatar.tile_color;
        let reply_style = bot.reply_style;
        let autonomy_preset = bot.autonomy_preset;
        let delegate_code_work =
            matches!(bot.execution_policy, BotExecutionPolicy::DelegateCodeWork);
        let b_submit = bridge.clone();
        let b_save = bridge.clone();

        view()
            .w_full()
            .max_w(px(240.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(8.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                input()
                    .flex_1()
                    .min_w(px(0.0))
                    .value(move || sig.hero_name_draft.get())
                    .placeholder(locale.tr("Bot name", "Bot 名称", "Bot 名稱"))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.primary)
                    .text_size(px(14.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .on_change(move |v: &str| sig.hero_name_draft.set(v.to_string()))
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            sig.hero_name_editing.set(false);
                        }
                    })
                    .on_submit(move |v: &str| {
                        let next_name = v.trim().to_string();
                        if !next_name.is_empty() {
                            sig.profile_name.set(next_name.clone());
                            b_submit.send(BotSpaceCommand::UpdateBotProfile {
                                bot_id: bid_submit.clone(),
                                name: next_name,
                                description: desc_submit.clone(),
                                custom_silhouette: None,
                                tile_color,
                                reply_style,
                                autonomy_preset,
                                delegate_code_work,
                            });
                        }
                        sig.hero_name_editing.set(false);
                    }),
            )
            .child(icon_btn(
                icons::check(),
                20.0,
                11.5,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let next_name = sig.hero_name_draft.get_untracked().trim().to_string();
                    if !next_name.is_empty() {
                        sig.profile_name.set(next_name.clone());
                        b_save.send(BotSpaceCommand::UpdateBotProfile {
                            bot_id: bid_save.clone(),
                            name: next_name,
                            description: desc_save.clone(),
                            custom_silhouette: None,
                            tile_color,
                            reply_style,
                            autonomy_preset,
                            delegate_code_work,
                        });
                    }
                    sig.hero_name_editing.set(false);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                20.0,
                11.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || sig.hero_name_editing.set(false),
            ))
            .into_element()
    } else {
        let initial_name = bot.name.clone();
        view()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(
                button()
                    .on_press(move || {
                        sig.hero_name_draft.set(initial_name.clone());
                        sig.hero_name_editing.set(true);
                    })
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .transition_colors()
                    .duration(120.0)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(bot.name.clone())
                            .text_size(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(badge_pill(
                &status_badge.label,
                status_badge.bg,
                status_badge.fg,
            ))
            .into_element()
    };

    let mut identity_block = view()
        .w_full()
        .items_center()
        .gap(px(4.0))
        .child(name_and_status);

    if let Some(tag) = current_tag {
        identity_block = identity_block.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(7.0))
                .py(px(2.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .child(svg(icons::tag()).size(px(10.0)).text_color(theme.fg_muted))
                .child(
                    text(tag.to_string())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    }

    if let Some(acc) = cloud_account {
        let meta = match acc.account_email.as_deref() {
            Some(email) if !email.trim().is_empty() => {
                format!("{} · {email}", acc.connector_display_name)
            }
            _ => acc.connector_display_name.clone(),
        };
        identity_block = identity_block.child(
            view()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .px(px(10.0))
                .child(
                    svg(icons::cloud())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    text(meta)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );
        if !bot.description.trim().is_empty()
            && !vibex_ui::bot_avatar::is_generic_bot_description(&bot.description)
        {
            identity_block = identity_block.child(
                text(bot.description.trim().to_string())
                    .w_full()
                    .px(px(10.0))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }
    } else if !resolved_desc.trim().is_empty() {
        identity_block = identity_block.child(
            text(resolved_desc)
                .w_full()
                .px(px(10.0))
                .text_center()
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );
    }

    let action_tiles = if is_cloud {
        let mut tiles = view().w_full().flex_row().items_center().gap(px(6.0));
        if let Some(acc) = cloud_account {
            let is_advisory_disabled =
                acc.connection_state == CloudAssistantConnectionState::DisabledByAdvisory;
            let is_signed_out = acc.connection_state == CloudAssistantConnectionState::SignedOut;
            if is_advisory_disabled {
                let b_upd = bridge.clone();
                let pid = acc.plugin_id.clone();
                tiles = tiles.child(contact_action_tile(
                    icons::refresh_cw(),
                    locale.tr("Update", "检查更新", "檢查更新"),
                    theme.danger,
                    Some(with_alpha(theme.danger, 0.12)),
                    None,
                    theme,
                    move || {
                        b_upd.send(BotSpaceCommand::OpenPluginsConnectors {
                            plugin_id: pid.clone(),
                        });
                    },
                ));
            } else {
                let b_pause = bridge.clone();
                let bid_pause = bot.id.clone();
                let b_sync = bridge.clone();
                let acc_sync = acc.account_id.clone();
                let b_rec = bridge.clone();
                let acc_rec = acc.account_id.clone();
                let cid_rec = acc.connector_id.clone();

                tiles = tiles
                    .child(contact_action_tile(
                        if is_paused {
                            icons::play()
                        } else {
                            icons::pause()
                        },
                        if is_paused {
                            locale.tr("Resume", "恢复", "恢復")
                        } else {
                            locale.tr("Pause", "暂停", "暫停")
                        },
                        if is_paused {
                            theme.success
                        } else {
                            theme.fg_secondary
                        },
                        is_paused.then_some(with_alpha(theme.success, 0.12)),
                        None,
                        theme,
                        move || {
                            b_pause.send(BotSpaceCommand::SetBotPaused {
                                bot_id: bid_pause.clone(),
                                paused: !is_paused,
                            })
                        },
                    ))
                    .child(contact_action_tile(
                        icons::refresh_cw(),
                        locale.tr("Sync", "同步", "同步"),
                        theme.fg_secondary,
                        None,
                        None,
                        theme,
                        move || {
                            b_sync.send(BotSpaceCommand::RetryCloudAssistantSync {
                                account_id: acc_sync.clone(),
                            });
                        },
                    ))
                    .child(contact_action_tile(
                        icons::cloud(),
                        locale.tr("Reconnect", "重新登录", "重新登入"),
                        if is_signed_out {
                            theme.warning
                        } else {
                            theme.fg_secondary
                        },
                        is_signed_out.then_some(with_alpha(theme.warning, 0.12)),
                        is_signed_out.then_some(theme.warning),
                        theme,
                        move || {
                            b_rec.send(BotSpaceCommand::OpenCloudAssistantDialog {
                                reconnect_account_id: Some(acc_rec.clone()),
                                connector_id: Some(cid_rec.clone()),
                            });
                        },
                    ));
            }
            if let Some(ref home_url) = acc.service_home_url {
                let b_open = bridge;
                let url_open = home_url.clone();
                tiles = tiles.child(contact_action_tile(
                    icons::external_link(),
                    locale.tr("Open", "打开", "開啟"),
                    theme.fg_secondary,
                    None,
                    None,
                    theme,
                    move || {
                        b_open.send(BotSpaceCommand::OpenExternalUrl(url_open.clone()));
                    },
                ));
            }
        }
        tiles
    } else {
        let b_pause = bridge.clone();
        let bid_pause = bot.id.clone();
        let b_fresh = bridge.clone();
        let bid_fresh = bot.id.clone();
        let b_soul = bridge.clone();
        let bid_soul = bot.id.clone();
        let b_export = bridge;
        let bid_export = bot.id.clone();

        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(contact_action_tile(
                if is_paused {
                    icons::play()
                } else {
                    icons::pause()
                },
                if is_paused {
                    locale.tr("Resume", "恢复", "恢復")
                } else {
                    locale.tr("Pause", "暂停", "暫停")
                },
                if is_paused {
                    theme.success
                } else {
                    theme.fg_secondary
                },
                is_paused.then_some(with_alpha(theme.success, 0.12)),
                None,
                theme,
                move || {
                    b_pause.send(BotSpaceCommand::SetBotPaused {
                        bot_id: bid_pause.clone(),
                        paused: !is_paused,
                    })
                },
            ))
            .child(contact_action_tile(
                icons::message_plus(),
                locale.tr("New topic", "新对话", "新對話"),
                theme.fg_secondary,
                None,
                None,
                theme,
                move || {
                    b_fresh.send(BotSpaceCommand::CreateDirectTopic {
                        bot_id: bid_fresh.clone(),
                        title: None,
                    })
                },
            ))
            .child(contact_action_tile(
                icons::sparkles(),
                "SOUL",
                theme.fg_secondary,
                None,
                has_soul_drift.then_some(theme.warning),
                theme,
                move || b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone())),
            ))
            .child(contact_action_tile(
                icons::share_export(),
                locale.tr("Export", "导出", "匯出"),
                theme.fg_secondary,
                None,
                None,
                theme,
                move || b_export.send(BotSpaceCommand::ExportBundle(bid_export.clone())),
            ))
    };

    let avatar_size = if is_narrow { 72.0 } else { 82.0 };

    view()
        .w_full()
        .px(px(16.0))
        .pt(px(20.0))
        .pb(px(12.0))
        .items_center()
        .gap(px(10.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .p(px(2.0))
                .transition_all()
                .duration(140.0)
                .hover(|s| s.scale(1.05))
                .child(bot_avatar_live(
                    bot.id.as_str(),
                    hero_avatar,
                    status.expression,
                    avatar_size,
                    theme.dark,
                    false,
                    avatar_clock,
                )),
        )
        .child(identity_block)
        .child(action_tiles)
        .child(render_work_segmented_tabs(
            active_tab, is_cloud, locale, theme, sig, scroll_ref,
        ))
}

/// Pinned 46px compact header + tabs revealed only once the Contact-Sheet Hero
/// scrolls out of view. Clicking the Bot identity jumps smoothly back to top.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_sticky_compact_header(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    hero_avatar: &BotAvatar,
    status_badge: &BotHeroStatusBadge,
    active_tab: usize,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
    scroll_ref: ElementRef,
) -> impl IntoElement {
    let locale = snap.locale;
    let is_cloud = status.bot.backing_kind == BotBackingKind::CloudAssistant;
    let bot_name = status.bot.name.clone();
    let av = hero_avatar.clone();
    let expr = status.expression;
    let badge = status_badge.clone();

    when(
        move || sig.compact_header.get(),
        move || {
            let mut dot = view()
                .size(px(5.5))
                .flex_shrink_0()
                .rounded_full()
                .bg(badge.dot_color);
            if badge.pulse {
                dot = dot.animate_pulse();
            }

            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .z_index(12)
                .bg(theme.inspector_bg)
                .border_b_1()
                .border_color(theme.border_subtle)
                .child(
                    view()
                        .w_full()
                        .h(px(46.0))
                        .pl(px(12.0))
                        .pr(px(98.0))
                        .flex_row()
                        .items_center()
                        .child(
                            button()
                                .on_press(move || {
                                    scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), true);
                                    sig.work_scroll_y.set(0.0);
                                    sig.compact_header.set(false);
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .py(px(3.0))
                                .px(px(4.0))
                                .rounded(px(8.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .transition_colors()
                                .duration(120.0)
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(bot_avatar_circle(&av, expr, 26.0, theme.dark, false))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .gap(px(1.0))
                                        .child(
                                            text(bot_name.clone())
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.5))
                                                .child(dot)
                                                .child(
                                                    text(badge.label.clone())
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .text_size(px(10.5))
                                                        .text_color(badge.fg)
                                                        .truncate(),
                                                ),
                                        ),
                                ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(14.0))
                        .pb(px(9.0))
                        .child(render_work_segmented_tabs(
                            active_tab, is_cloud, locale, theme, sig, scroll_ref,
                        )),
                )
        },
    )
}

/// Clean top-right utility chrome (`⭐` Pin + `⚙` Settings) positioned cleanly
/// beside the persistent drawer `×` close button mounted by `lib.rs` at `top: 10px, right: 10px`.
pub(crate) fn render_work_top_actions(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let pin_key = format!("bot:{}", status.bot.id.as_str());
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);

    view()
        .absolute()
        .top(px(10.0))
        .right(px(38.0))
        .z_index(16)
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(icon_btn(
            icons::star(is_pinned),
            26.0,
            13.5,
            if is_pinned {
                theme.warning
            } else {
                theme.fg_muted
            },
            theme.surface_hover,
            None,
            move || bridge.send(BotSpaceCommand::TogglePin(pin_key.clone())),
        ))
        .child(icon_btn(
            icons::settings(),
            26.0,
            13.5,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                sig.runtime_edit_open.set(false);
                sig.settings_root_scroll_y.set(0.0);
                sig.restore_settings_scroll.set(false);
                sig.route.set(BotInspectorRoute::SettingsRoot);
            },
        ))
}
