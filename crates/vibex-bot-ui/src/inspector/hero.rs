//! Bot Inspector Hero (preserving Vibex's draggable 3D Bot avatar), sticky
//! compact header transition, top utility cluster, and More dropdown overlay.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    BotAvatar, BotAvatarKind, BotExecutionPolicy, BotExpressionState, BotItemStatus,
    BotManagedSessionState, BotStatusSnapshot, ScheduledTaskStatus,
};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_circle, bot_avatar_live},
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    controls::{icon_btn, segmented_tabs},
    icons,
    theme::SpaceTheme,
};

use super::{BotInspectorRoute, BotInspectorSignals};

/// Scroll offset (logical px) above which the 3D Hero transitions into the
/// pinned 46px compact header bar.
pub(crate) const COMPACT_HEADER_ENTER_Y: f32 = 108.0;

/// Lower hysteresis threshold (logical px) below which the sticky compact bar
/// yields back to the scrollable 3D Hero without flickering at the boundary.
pub(crate) const COMPACT_HEADER_EXIT_Y: f32 = 84.0;

/// Computes the next sticky compact header visibility using hysteresis so small
/// scroll reversals around the threshold never flicker.
pub(crate) fn resolve_compact_header_state(currently_compact: bool, scroll_y: f32) -> bool {
    if currently_compact {
        scroll_y >= COMPACT_HEADER_EXIT_Y
    } else {
        scroll_y > COMPACT_HEADER_ENTER_Y
    }
}

/// Concise single-line semantic status summary shared by the expanded 3D Hero
/// and the pinned compact header.
#[derive(Clone)]
pub(crate) struct BotHeroStatusLine {
    pub text: String,
    pub dot_color: Hsla,
    pub pulse: bool,
    pub text_color: Hsla,
}

pub(crate) fn build_hero_status_line(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
) -> BotHeroStatusLine {
    let locale = snap.locale;
    let bot = &status.bot;

    if bot.paused {
        return BotHeroStatusLine {
            text: locale.tr("Paused", "已暂停", "已暫停").to_string(),
            dot_color: theme.warning,
            pulse: false,
            text_color: theme.warning,
        };
    }

    let needs_you_count = status
        .open_items
        .iter()
        .filter(|i| i.status == BotItemStatus::NeedsYou)
        .count()
        .max(status.needs_you.len());
    let active_worker_count = status.active_workers.len();
    let managed_active_count = status
        .managed_sessions
        .iter()
        .filter(|m| m.custody_state == BotManagedSessionState::Controlled)
        .count();
    let pending_wait_count = status.pending_waits.len();
    let is_working =
        matches!(status.expression, BotExpressionState::Working) || active_worker_count > 0;

    let mut parts: Vec<String> = Vec::new();
    if needs_you_count > 0 {
        parts.push(locale.tr_fmt(
            "{count} need you",
            "{count} 待确认",
            "{count} 待確認",
            &[("count", needs_you_count.to_string())],
        ));
    }
    if active_worker_count > 0 {
        parts.push(locale.tr_fmt(
            "{count} running",
            "{count} 任务运行中",
            "{count} 任務執行中",
            &[("count", active_worker_count.to_string())],
        ));
    } else if is_working {
        parts.push(locale.tr("Working", "处理中", "處理中").to_string());
    }
    if managed_active_count > 0 {
        parts.push(locale.tr_fmt(
            "{count} managed",
            "{count} 托管会话",
            "{count} 託管會話",
            &[("count", managed_active_count.to_string())],
        ));
    }
    if pending_wait_count > 0 && parts.len() < 2 {
        parts.push(locale.tr_fmt(
            "{count} watching",
            "{count} 挂起监听",
            "{count} 掛起監聽",
            &[("count", pending_wait_count.to_string())],
        ));
    }

    if !parts.is_empty() {
        let dot_color = if needs_you_count > 0 {
            theme.warning
        } else if is_working || managed_active_count > 0 {
            theme.success
        } else {
            theme.fg_muted
        };
        let text_color = if needs_you_count > 0 {
            theme.warning
        } else {
            theme.fg_secondary
        };
        return BotHeroStatusLine {
            text: parts.join(" · "),
            dot_color,
            pulse: is_working && needs_you_count == 0,
            text_color,
        };
    }

    let active_routines = snap
        .direct_routines
        .iter()
        .filter(|r| r.status == ScheduledTaskStatus::Active)
        .count();
    let idle_text = if active_routines > 0 {
        locale.tr_fmt(
            "Active · {count} routines",
            "在线 · {count} 项例行任务",
            "在線 · {count} 項例行任務",
            &[("count", active_routines.to_string())],
        )
    } else {
        locale.tr("Active", "在线", "在線").to_string()
    };

    BotHeroStatusLine {
        text: idle_text,
        dot_color: theme.success,
        pulse: false,
        text_color: theme.fg_muted,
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

/// Renders the shared 3-tab work-mode segmented switcher (`Activity | Library | Access`).
pub(crate) fn render_work_segmented_tabs(
    active_tab: usize,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
    scroll_ref: ElementRef,
) -> AnyElement {
    let tabs = [
        (locale.tr("Activity", "动态", "動態"), 0),
        (locale.tr("Library", "知识库", "知識庫"), 1),
        (locale.tr("Access", "设备与权限", "裝置與權限"), 2),
    ];
    segmented_tabs(&tabs, active_tab, theme, move |idx| {
        sig.more_menu_open.set(false);
        if sig.tab.get_untracked() != idx {
            sig.tab.set(idx);
            sig.compact_header.set(false);
            sig.work_scroll_y.set(0.0);
            scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
        }
    })
    .into_element()
}

/// Scrollable top Hero preserving Vibex's signature 74px interactive draggable
/// 3D Bot avatar, followed by restrained identity copy and the work-mode tabs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_scrollable_bot_hero(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    hero_avatar: &BotAvatar,
    status_line: &BotHeroStatusLine,
    active_tab: usize,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
    scroll_ref: ElementRef,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let is_narrow = sig.is_narrow();
    let current_tag = snap
        .bot_tags
        .get(&bot.id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    let name_editing = sig.hero_name_editing.get();
    let name_row: AnyElement = if name_editing {
        let bid_submit = bot.id.clone();
        let bid_save = bot.id.clone();
        let desc_submit = bot.description.clone();
        let desc_save = bot.description.clone();
        let tile_color = bot.avatar.tile_color;
        let reply_style = bot.reply_style;
        let autonomy_preset = bot.autonomy_preset;
        let delegate_code_work =
            matches!(bot.execution_policy, BotExecutionPolicy::DelegateCodeWork);
        let b_submit = bridge.clone();
        let b_save = bridge;

        view()
            .w_full()
            .max_w(px(230.0))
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
        let name_hovered = signal(false);
        let mut row = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .child(
                button()
                    .on_press(move || {
                        sig.hero_name_draft.set(initial_name.clone());
                        sig.hero_name_editing.set(true);
                    })
                    .on_mouse_enter(move |_ev: &MouseEvent| name_hovered.set(true))
                    .on_mouse_leave(move |_ev: &MouseEvent| name_hovered.set(false))
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(7.0))
                    .flex_row()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(bot.name.clone())
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .text_size(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(when(
                        move || name_hovered.get(),
                        move || {
                            svg(icons::edit_pencil())
                                .size(px(11.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted)
                        },
                    )),
            );
        if !is_narrow && let Some(tag_txt) = current_tag {
            row = row.child(
                view()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(theme.surface_subtle)
                    .child(
                        text(tag_txt.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }
        row.into_element()
    };

    let mut status_dot = view()
        .size(px(6.0))
        .flex_shrink_0()
        .rounded_full()
        .bg(status_line.dot_color);
    if status_line.pulse && !crate::effective_reduce_motion() {
        status_dot = status_dot.animate_pulse();
    }

    let status_subtitle = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(status_dot)
        .child(
            text(status_line.text.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(status_line.text_color)
                .truncate(),
        );

    let mut identity = view()
        .w_full()
        .items_center()
        .gap(px(4.0))
        .child(name_row)
        .child(status_subtitle);

    let trimmed_desc = bot.description.trim();
    if !trimmed_desc.is_empty() {
        let clamped_desc = clamp_hero_description(trimmed_desc, 84);
        identity = identity.child(
            text(clamped_desc)
                .w_full()
                .whitespace_normal()
                .text_center()
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    view()
        .w_full()
        .px(px(14.0))
        .pt(px(16.0))
        .pb(px(10.0))
        .items_center()
        .gap(px(10.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .p(px(2.0))
                .transition_all()
                .duration(140.0)
                .hover(|s| s.scale(1.04))
                .child(bot_avatar_live(
                    bot.id.as_str(),
                    hero_avatar,
                    status.expression,
                    74.0,
                    theme.dark,
                    false,
                    avatar_clock,
                )),
        )
        .child(identity)
        .child(render_work_segmented_tabs(
            active_tab, locale, theme, sig, scroll_ref,
        ))
}

/// Top-right persistent utility icons (`Pin`, `Settings`, `More`) aligned on
/// the exact same vertical spine (`top: 10px, h: 26px`) as `lib.rs`'s close
/// button (`right: 10px`).
pub(crate) fn render_work_top_actions(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let pin_key = format!("bot:{}", status.bot.id.as_str());
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let has_soul_drift = snap
        .direct_memory
        .as_ref()
        .is_some_and(|m| m.soul_drift.is_some());
    let b_pin = bridge;

    let settings_btn = view()
        .relative()
        .child(icon_btn(
            icons::settings(),
            26.0,
            13.5,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                sig.more_menu_open.set(false);
                sig.compact_header.set(false);
                sig.route.set(BotInspectorRoute::SettingsRoot);
            },
        ))
        .child(when(
            move || has_soul_drift,
            move || {
                view()
                    .absolute()
                    .top(px(3.0))
                    .right(px(3.0))
                    .size(px(5.5))
                    .rounded_full()
                    .bg(theme.warning)
                    .pointer_events(PointerEvents::None)
            },
        ));

    let more_btn = button()
        .on_press(move || {
            let next = !sig.more_menu_open.get_untracked();
            sig.more_menu_open.set(next);
        })
        .size(px(26.0))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(move || {
            if sig.more_menu_open.get() {
                theme.surface_active
            } else {
                Hsla::transparent_black()
            }
        })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.scale(0.92).opacity(0.8))
        .child(
            svg(icons::more_horizontal())
                .size(px(14.0))
                .text_color(theme.fg_muted),
        );

    view()
        .absolute()
        .top(px(10.0))
        .right(px(38.0))
        .z_index(14)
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
            move || {
                sig.more_menu_open.set(false);
                b_pin.send(BotSpaceCommand::TogglePin(pin_key.clone()));
            },
        ))
        .child(settings_btn)
        .child(more_btn)
}

/// Pinned compact header bar that fades in once the user scrolls past the 3D Hero.
/// Clicking the avatar/name smoothly scrolls back to top so the draggable 3D
/// Bot avatar is always 1 click away.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_sticky_compact_header(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    hero_avatar: &BotAvatar,
    status_line: &BotHeroStatusLine,
    active_tab: usize,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
    scroll_ref: ElementRef,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot_name = status.bot.name.clone();
    let status_text = status_line.text.clone();
    let status_dot_color = status_line.dot_color;
    let scroll_ref_tabs = scroll_ref;

    view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(12)
        .bg(theme.inspector_bg)
        .border_b_1()
        .border_color(theme.border_subtle)
        .opacity(move || {
            if sig.compact_header.get() {
                1.0_f32
            } else {
                0.0_f32
            }
        })
        .translate_y(move || {
            if sig.compact_header.get() {
                px(0.0)
            } else {
                px(-8.0)
            }
        })
        .pointer_events(move || {
            if sig.compact_header.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .transition_all()
        .duration(if crate::effective_reduce_motion() {
            0.0
        } else {
            150.0
        })
        .ease_out()
        .child(
            view()
                .w_full()
                .h(px(46.0))
                .pl(px(12.0))
                .pr(px(124.0))
                .flex_row()
                .items_center()
                .child(
                    button()
                        .on_press(move || {
                            sig.more_menu_open.set(false);
                            sig.compact_header.set(false);
                            sig.work_scroll_y.set(0.0);
                            scroll_ref.scroll_to(
                                Point::new(px(0.0), px(0.0)),
                                !crate::effective_reduce_motion(),
                            );
                        })
                        .w_full()
                        .min_w(px(0.0))
                        .py(px(4.0))
                        .px(px(4.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(view().flex_shrink_0().child(bot_avatar_circle(
                            hero_avatar,
                            status.expression,
                            24.0,
                            theme.dark,
                            false,
                        )))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(1.0))
                                .child(
                                    text(bot_name)
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            view()
                                                .size(px(5.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(status_dot_color),
                                        )
                                        .child(
                                            text(status_text)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .text_size(px(10.5))
                                                .text_color(theme.fg_muted)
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
                .pb(px(8.0))
                .child(render_work_segmented_tabs(
                    active_tab,
                    locale,
                    theme,
                    sig,
                    scroll_ref_tabs,
                )),
        )
}

/// Floating `More` command dropdown anchored below the top-right action cluster.
pub(crate) fn render_more_menu_overlay(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot_id = status.bot.id.clone();
    let is_paused = status.bot.paused;
    let home_dir = snap
        .direct_memory
        .as_ref()
        .map(|m| m.home_dir.clone())
        .unwrap_or_default();

    when(
        move || sig.more_menu_open.get(),
        move || {
            let b_pause = bridge.clone();
            let bid_pause = bot_id.clone();
            let b_topic = bridge.clone();
            let bid_topic = bot_id.clone();
            let b_soul = bridge.clone();
            let bid_soul = bot_id.clone();
            let b_export = bridge.clone();
            let bid_export = bot_id.clone();
            let b_copy = bridge.clone();
            let home_copy = home_dir.clone();

            let mut menu = view()
                .absolute()
                .top(px(40.0))
                .right(px(12.0))
                .z_index(22)
                .w(px(188.0))
                .p(px(5.0))
                .rounded(px(11.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
                .shadow_xl()
                .gap(px(2.0))
                .on_press_down(|_ev: &PressEvent| {})
                .child(more_menu_item(
                    if is_paused {
                        icons::play()
                    } else {
                        icons::pause()
                    },
                    if is_paused {
                        locale.tr("Resume Bot", "恢复运行", "恢復執行")
                    } else {
                        locale.tr("Pause Bot", "暂停运行", "暫停執行")
                    },
                    if is_paused { theme.success } else { theme.fg },
                    theme,
                    move || {
                        sig.more_menu_open.set(false);
                        b_pause.send(BotSpaceCommand::SetBotPaused {
                            bot_id: bid_pause.clone(),
                            paused: !is_paused,
                        });
                    },
                ))
                .child(more_menu_item(
                    icons::message_plus(),
                    locale.tr("New topic", "新建话题", "新建話題"),
                    theme.fg,
                    theme,
                    move || {
                        sig.more_menu_open.set(false);
                        b_topic.send(BotSpaceCommand::CreateDirectTopic {
                            bot_id: bid_topic.clone(),
                            title: None,
                        });
                    },
                ))
                .child(more_menu_item(
                    icons::sparkles(),
                    locale.tr("Edit SOUL.md", "编辑性格设定", "編輯性格設定"),
                    theme.fg,
                    theme,
                    move || {
                        sig.more_menu_open.set(false);
                        b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone()));
                    },
                ))
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(theme.border_subtle),
                )
                .child(more_menu_item(
                    icons::share_export(),
                    locale.tr("Export Bot", "导出备份", "匯出備份"),
                    theme.fg,
                    theme,
                    move || {
                        sig.more_menu_open.set(false);
                        b_export.send(BotSpaceCommand::ExportBundle(bid_export.clone()));
                    },
                ));

            if !home_copy.trim().is_empty() {
                menu = menu.child(more_menu_item(
                    icons::copy(),
                    locale.tr("Copy workspace path", "复制工作区路径", "複製工作區路徑"),
                    theme.fg,
                    theme,
                    move || {
                        sig.more_menu_open.set(false);
                        b_copy.send(BotSpaceCommand::CopyText(home_copy.clone()));
                    },
                ));
            }

            menu = menu
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(theme.border_subtle),
                )
                .child(more_menu_item(
                    icons::settings(),
                    locale.tr("Bot settings", "Bot 设置", "Bot 設定"),
                    theme.fg,
                    theme,
                    move || {
                        sig.more_menu_open.set(false);
                        sig.compact_header.set(false);
                        sig.route.set(BotInspectorRoute::SettingsRoot);
                    },
                ));

            view()
                .absolute()
                .inset(px(0.0))
                .z_index(20)
                .child(
                    view()
                        .absolute()
                        .inset(px(0.0))
                        .on_press_down(move |_ev: &PressEvent| sig.more_menu_open.set(false)),
                )
                .child(menu)
        },
    )
}

fn more_menu_item(
    icon: nsh_core::element::ImageSrc,
    label: &str,
    fg: Hsla,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .transition_colors()
        .duration(110.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.opacity(0.85))
        .child(svg(icon).size(px(13.5)).flex_shrink_0().text_color(fg))
        .child(
            text(label.to_string())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
}

fn clamp_hero_description(raw: &str, max_chars: usize) -> String {
    let single_line: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}
