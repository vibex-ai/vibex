//! Floating overlays for the Bot left sidebar:
//! - Filter & sort popover
//! - Unified `+ Create` dropdown menu (`New Bot`, `New Group Chat`, `New Group`, `Import from Disk`)
//! - Right-click / `⋯` context menus for Bots, Topics, Rooms, Custom Groups, Runtime Sections, and Blank Area

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::BotId;

use crate::{
    bridge::{
        BotSidebarMultiInstanceMode, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale,
        BotSpaceSnapshot, RevealInspectorRequest, RevealInspectorTarget,
    },
    controls::is_default_bot_home_title,
    icons,
    theme::{SpaceTheme, with_alpha},
};

use super::{
    BotSidebarSignals, BotSidebarSort, BotTopicSort, SidebarContextMenuState, SidebarContextTarget,
    clamp_menu_position, create_room_command_for_selection, toggle_bot_selection,
};

pub(crate) fn render_menu_divider(theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .h(px(1.0))
        .my(px(4.0))
        .bg(theme.border_subtle)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_menu_row(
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

fn render_disabled_menu_row(
    label: impl Into<String>,
    subtitle: impl Into<String>,
    icon: nsh_core::element::ImageSrc,
    theme: SpaceTheme,
) -> impl IntoElement {
    view()
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .opacity(0.55)
        .flex_row()
        .items_start()
        .gap(px(7.0))
        .child(
            svg(icon)
                .size(px(13.0))
                .mt(px(2.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.5))
                .child(
                    text(label.into())
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(
                    text(subtitle.into())
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
}

pub(crate) fn render_create_menu_overlay(
    snap: &BotSpaceSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let backdrop = view()
        .absolute()
        .inset(px(0.0))
        .on_press_down(move |_ev: &PressEvent| signals.create_menu_open.set(false))
        .on_context_menu(move |_ev: &ContextMenuEvent| signals.create_menu_open.set(false));

    let non_focal_section = (snap.multi_instance_mode == BotSidebarMultiInstanceMode::Tabs)
        .then(|| snap.selected_runtime_section())
        .flatten()
        .filter(|sec| !sec.is_focal);

    let available_bot_count = if let Some(sec) = non_focal_section {
        sec.statuses.len()
    } else {
        snap.statuses.len() + snap.remote_peer_bots.values().map(Vec::len).sum::<usize>()
    };
    let can_create_room = available_bot_count >= 2;

    let mut menu = view()
        .absolute()
        .top(px(38.0))
        .right(px(12.0))
        .z_index(1)
        .w(px(206.0))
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

    // 1. New Bot
    {
        let b = bridge.clone();
        let non_focal_rt = non_focal_section.map(|s| s.runtime_id.clone());
        menu = menu.child(render_menu_row(
            locale.tr("New Bot", "新建 Bot", "新建 Bot"),
            Some(icons::sparkles()),
            false,
            false,
            theme,
            move || {
                signals.create_menu_open.set(false);
                if let Some(rt) = &non_focal_rt {
                    b.send(BotSpaceCommand::OpenCreateBotForRuntime {
                        runtime_id: rt.clone(),
                    });
                } else {
                    b.send(BotSpaceCommand::OpenCreateBot);
                }
            },
        ));
    }

    // 2. New Group Chat (disabled with clear reason when fewer than 2 Bots exist)
    if can_create_room {
        let b = bridge.clone();
        let non_focal_rt = non_focal_section.map(|s| s.runtime_id.clone());
        menu = menu.child(render_menu_row(
            locale.tr("New Group Chat", "新建群聊", "新建群聊"),
            Some(icons::users()),
            false,
            false,
            theme,
            move || {
                signals.create_menu_open.set(false);
                if let Some(rt) = &non_focal_rt {
                    b.send(BotSpaceCommand::OpenNewGroupForRuntime {
                        runtime_id: rt.clone(),
                    });
                } else {
                    b.send(BotSpaceCommand::OpenNewGroup);
                }
            },
        ));
    } else {
        menu = menu.child(render_disabled_menu_row(
            locale.tr("New Group Chat", "新建群聊", "新建群聊"),
            locale.tr(
                "Requires at least 2 Bots",
                "至少需要 2 个 Bot",
                "至少需要 2 個 Bot",
            ),
            icons::users(),
            theme,
        ));
    }

    // 3. Link Colleague, New Sidebar Group & Import from Disk (local/focal mode)
    if non_focal_section.is_none() {
        let b_colleague = bridge.clone();
        menu = menu.child(render_menu_row(
            locale.tr("Bot Link", "Bot 互联", "Bot 互聯"),
            Some(icons::link_chain()),
            false,
            false,
            theme,
            move || {
                signals.create_menu_open.set(false);
                b_colleague.send(BotSpaceCommand::OpenColleagueLinkDialog);
            },
        ));

        let b_cloud = bridge.clone();
        menu = menu.child(render_menu_row(
            locale.tr("Connect Cloud Assistant", "接入云端助手", "接入雲端助手"),
            Some(icons::cloud()),
            false,
            false,
            theme,
            move || {
                signals.create_menu_open.set(false);
                b_cloud.send(BotSpaceCommand::OpenCloudAssistantDialog {
                    reconnect_account_id: None,
                    connector_id: None,
                });
            },
        ));

        let supports_custom_groups = snap.runtime_sections.is_empty()
            || snap.multi_instance_mode != BotSidebarMultiInstanceMode::Grouped;
        if supports_custom_groups {
            menu = menu.child(render_menu_row(
                locale.tr("New Group", "新建分组", "新建分組"),
                Some(icons::folder_plus()),
                false,
                false,
                theme,
                move || {
                    signals.create_menu_open.set(false);
                    signals.new_group_draft.set(String::new());
                    signals.new_group_open.set(true);
                },
            ));
        }

        let b_import = bridge;
        menu = menu
            .child(render_menu_divider(theme))
            .child(render_menu_row(
                locale.tr("Import from Disk", "从本地导入", "從本機匯入"),
                Some(icons::download_import()),
                false,
                false,
                theme,
                move || {
                    signals.create_menu_open.set(false);
                    b_import.send(BotSpaceCommand::ImportBundleFromDisk);
                },
            ));
    }

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(32)
        .child(backdrop)
        .child(menu)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_filter_menu_overlay(
    active_filter: usize,
    hide_paused: bool,
    active_only: bool,
    active_sort: BotSidebarSort,
    active_topic_sort: BotTopicSort,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let backdrop = view()
        .absolute()
        .inset(px(0.0))
        .on_press_down(move |_ev: &PressEvent| signals.filter_menu_open.set(false))
        .on_context_menu(move |_ev: &ContextMenuEvent| signals.filter_menu_open.set(false));

    let has_resettable = active_filter != 0
        || hide_paused
        || active_only
        || active_sort != BotSidebarSort::Created
        || active_topic_sort != BotTopicSort::Created;

    let b_sort_created = bridge.clone();
    let b_sort_manual = bridge.clone();
    let b_sort_name = bridge.clone();
    let b_sort_updated = bridge.clone();
    let b_topic_created = bridge.clone();
    let b_topic_updated = bridge.clone();
    let b_topic_name = bridge.clone();
    let b_reset = bridge;

    let sidebar_h = signals.sidebar_size.get().1;
    let max_menu_h = if sidebar_h.is_finite() && sidebar_h > 0.0 {
        (sidebar_h - 46.0).max(160.0)
    } else {
        520.0
    };

    let mut menu_items = view()
        .w_full()
        .p(px(6.0))
        .gap(px(2.0))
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
                text(locale.tr("Status filter", "状态筛选", "狀態篩選"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            ),
        )
        .child(render_menu_row(
            locale.tr("Hide paused Bots", "隐藏已暂停 Bot", "隱藏已暫停 Bot"),
            Some(icons::pause()),
            hide_paused,
            false,
            theme,
            move || {
                signals.hide_paused.set(!hide_paused);
            },
        ))
        .child(render_menu_row(
            locale.tr(
                "Active & needs you only",
                "仅看活跃与待办",
                "僅看活躍與待辦",
            ),
            Some(icons::zap()),
            active_only,
            false,
            theme,
            move || {
                signals.active_only.set(!active_only);
            },
        ))
        .child(render_menu_divider(theme))
        .child(
            view().px(px(8.0)).pt(px(2.0)).pb(px(4.0)).child(
                text(locale.tr("Sort list", "列表排序", "列表排序"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            ),
        )
        .child(render_menu_row(
            locale.tr("Creation time", "创建时间", "建立時間"),
            None,
            active_sort == BotSidebarSort::Created,
            false,
            theme,
            move || {
                b_sort_created.send(BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Created));
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Manual order", "手动排序", "手動排序"),
            None,
            active_sort == BotSidebarSort::Manual,
            false,
            theme,
            move || {
                b_sort_manual.send(BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Manual));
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
                b_sort_name.send(BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Name));
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Last updated", "更新时间", "更新時間"),
            None,
            active_sort == BotSidebarSort::Updated,
            false,
            theme,
            move || {
                b_sort_updated.send(BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Updated));
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_divider(theme))
        .child(
            view().px(px(8.0)).pt(px(2.0)).pb(px(4.0)).child(
                text(locale.tr("Sort topics", "话题排序", "話題排序"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            ),
        )
        .child(render_menu_row(
            locale.tr("Creation time", "创建时间", "建立時間"),
            None,
            active_topic_sort == BotTopicSort::Created,
            false,
            theme,
            move || {
                b_topic_created.send(BotSpaceCommand::SetBotTopicSort(BotTopicSort::Created));
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Last updated", "更新时间", "更新時間"),
            None,
            active_topic_sort == BotTopicSort::Updated,
            false,
            theme,
            move || {
                b_topic_updated.send(BotSpaceCommand::SetBotTopicSort(BotTopicSort::Updated));
                signals.filter_menu_open.set(false);
            },
        ))
        .child(render_menu_row(
            locale.tr("Name", "名称", "名稱"),
            None,
            active_topic_sort == BotTopicSort::Name,
            false,
            theme,
            move || {
                b_topic_name.send(BotSpaceCommand::SetBotTopicSort(BotTopicSort::Name));
                signals.filter_menu_open.set(false);
            },
        ));

    if has_resettable {
        menu_items = menu_items
            .child(render_menu_divider(theme))
            .child(render_menu_row(
                locale.tr("Clear filters", "清除筛选", "清除篩選"),
                Some(icons::x_mark()),
                false,
                false,
                theme,
                move || {
                    signals.clear_filters();
                    if active_sort != BotSidebarSort::Created {
                        b_reset.send(BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Created));
                    }
                    if active_topic_sort != BotTopicSort::Created {
                        b_reset.send(BotSpaceCommand::SetBotTopicSort(BotTopicSort::Created));
                    }
                    signals.filter_menu_open.set(false);
                },
            ));
    }

    let menu = view()
        .absolute()
        .top(px(38.0))
        .right(px(12.0))
        .z_index(1)
        .w(px(212.0))
        .rounded(px(12.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.border)
        .shadow_xl()
        .overflow_hidden()
        .on_press_down(|_ev: &PressEvent| {})
        .on_press(|_ev: &PressEvent| {})
        .on_context_menu(|_ev: &ContextMenuEvent| {})
        .child(scroll().w_full().max_h(px(max_menu_h)).child(menu_items));

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(30)
        .child(backdrop)
        .child(menu)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TopicContextMenuCapabilities {
    pub can_rename: bool,
    pub can_archive_or_restore: bool,
    pub can_delete: bool,
}

impl TopicContextMenuCapabilities {
    pub(crate) const fn has_any(self) -> bool {
        self.can_rename || self.can_archive_or_restore || self.can_delete
    }
}

/// Resolves which sidebar context-menu actions are legal for a direct topic row.
///
/// - Local Bot topics: home supports rename; active side topics support rename +
///   archive; archived side topics support rename + restore + delete.
/// - Cloud Assistant topics: home/primary topic has no context menu (non-archivable,
///   remote title authoritative); non-home side-chat topics support archive / restore
///   only (no local rename or hard delete).
pub(crate) const fn topic_context_menu_capabilities(
    is_cloud_bot: bool,
    is_home: bool,
    is_archived: bool,
) -> TopicContextMenuCapabilities {
    if is_cloud_bot {
        TopicContextMenuCapabilities {
            can_rename: false,
            can_archive_or_restore: !is_home,
            can_delete: false,
        }
    } else {
        TopicContextMenuCapabilities {
            can_rename: true,
            can_archive_or_restore: !is_home,
            can_delete: !is_home && is_archived,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_context_menu_overlay(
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
        SidebarContextTarget::Bot(_) => 282.0 + (snap.custom_groups.len() as f32) * 30.0,
        SidebarContextTarget::Topic { bot_id, session_id } => {
            let is_cloud_bot = snap
                .statuses
                .iter()
                .find(|s| &s.bot.id == bot_id)
                .is_some_and(|s| s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant);
            let topic = snap
                .topics_for_bot(bot_id)
                .iter()
                .find(|t| &t.session_id == session_id);
            let caps = topic_context_menu_capabilities(
                is_cloud_bot,
                topic.is_some_and(|t| t.is_home),
                topic.is_some_and(|t| t.archived_at_ms.is_some()),
            );
            if is_cloud_bot {
                48.0
            } else if caps.can_delete {
                126.0
            } else {
                86.0
            }
        }
        SidebarContextTarget::Room(_) => 128.0,
        SidebarContextTarget::Group(gid) => {
            let addable = snap
                .statuses
                .iter()
                .filter(|s| {
                    snap.bot_group_assignments
                        .get(&s.bot.id)
                        .map(String::as_str)
                        != Some(gid.as_str())
                })
                .take(5)
                .count();
            216.0 + (addable as f32) * 30.0
        }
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
                let is_cloud_bot =
                    status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
                let cloud_account_id = if is_cloud_bot {
                    crate::cloud_assistant::account_for_bot(snap, bot_id)
                        .map(|acc| acc.account_id.clone())
                } else {
                    None
                };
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

                if !is_cloud_bot {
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
                }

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

                let b_settings = bridge.clone();
                let bid_settings = bot_id.clone();
                card = card.child(render_menu_row(
                    locale.tr("Settings", "设置", "設定"),
                    Some(icons::settings()),
                    false,
                    false,
                    theme,
                    move || {
                        b_settings.send(BotSpaceCommand::SelectBot(bid_settings.clone()));
                        b_settings.reveal_inspector(RevealInspectorRequest {
                            bot_id: bid_settings.clone(),
                            target: RevealInspectorTarget::SettingsRoot,
                        });
                        signals.context_menu.set(None);
                    },
                ));

                if !is_cloud_bot && (!snap.custom_groups.is_empty() || current_group.is_some()) {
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
                let del_label = if is_cloud_bot {
                    if delete_armed {
                        locale.tr("Confirm disconnect?", "确认断开账号？", "確認中斷帳號？")
                    } else {
                        locale.tr("Disconnect account", "断开账号", "中斷帳號")
                    }
                } else if delete_armed {
                    locale.tr("Confirm delete?", "确认删除 Bot？", "確認刪除 Bot？")
                } else {
                    locale.tr("Delete Bot", "删除 Bot", "刪除 Bot")
                };
                card = card.child(render_menu_row(
                    del_label,
                    Some(icons::trash()),
                    false,
                    true,
                    theme,
                    move || {
                        if delete_armed {
                            if let Some(ref acc_id) = cloud_account_id {
                                b_del.send(BotSpaceCommand::DisconnectCloudAssistant {
                                    account_id: acc_id.clone(),
                                });
                            } else {
                                b_del.send(BotSpaceCommand::DeleteBot(bid_del.clone()));
                            }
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
            let is_cloud_bot = snap
                .statuses
                .iter()
                .find(|s| &s.bot.id == bot_id)
                .is_some_and(|s| s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant);
            let Some(topic) = snap
                .topics_for_bot(bot_id)
                .iter()
                .find(|t| &t.session_id == session_id)
            else {
                return view();
            };
            let is_archived = topic.archived_at_ms.is_some();
            let caps = topic_context_menu_capabilities(is_cloud_bot, topic.is_home, is_archived);
            if !caps.has_any() {
                return view();
            }

            if caps.can_rename {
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
            }

            if caps.can_archive_or_restore {
                let bid_arch = bot_id.clone();
                let sid_arch = session_id.clone();
                let b_arch = bridge.clone();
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
                        // Keep the Bot's topic tree open after archiving or restoring so
                        // dropping from 2 -> 1 active topic never auto-collapses the tree.
                        signals.expand_bot_topics(&bid_arch);
                        b_arch.send(BotSpaceCommand::ArchiveDirectTopic {
                            bot_id: bid_arch.clone(),
                            session_id: sid_arch.clone(),
                            archived: !is_archived,
                        });
                        signals.context_menu.set(None);
                    },
                ));
            }

            if caps.can_delete {
                card = card.child(render_menu_divider(theme));
                let delete_armed = menu_state.delete_armed;
                let menu_clone = menu_state.clone();
                let bid_del = bot_id.clone();
                let sid_del = session_id.clone();
                let b_del = bridge;
                card = card.child(render_menu_row(
                    if delete_armed {
                        locale.tr("Confirm delete?", "确认删除话题？", "確認刪除話題？")
                    } else {
                        locale.tr("Delete topic", "删除话题", "刪除話題")
                    },
                    Some(icons::trash()),
                    false,
                    true,
                    theme,
                    move || {
                        if delete_armed {
                            signals.expand_bot_topics(&bid_del);
                            b_del.send(BotSpaceCommand::DeleteDirectTopic {
                                bot_id: bid_del.clone(),
                                session_id: sid_del.clone(),
                            });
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
            if let Some((group_idx, group)) = snap
                .custom_groups
                .iter()
                .enumerate()
                .find(|(_, g)| &g.id == group_id)
            {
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

                if group_idx > 0 {
                    let gid_up = group.id.clone();
                    let b_up = bridge.clone();
                    card = card.child(render_menu_row(
                        locale.tr("Move up", "上移分组", "上移分組"),
                        Some(icons::chevron_up()),
                        false,
                        false,
                        theme,
                        move || {
                            b_up.send(BotSpaceCommand::MoveBotGroup {
                                group_id: gid_up.clone(),
                                delta: -1,
                            });
                            signals.context_menu.set(None);
                        },
                    ));
                }

                if group_idx + 1 < snap.custom_groups.len() {
                    let gid_down = group.id.clone();
                    let b_down = bridge.clone();
                    card = card.child(render_menu_row(
                        locale.tr("Move down", "下移分组", "下移分組"),
                        Some(icons::chevron_down()),
                        false,
                        false,
                        theme,
                        move || {
                            b_down.send(BotSpaceCommand::MoveBotGroup {
                                group_id: gid_down.clone(),
                                delta: 1,
                            });
                            signals.context_menu.set(None);
                        },
                    ));
                }

                let addable_bots: Vec<_> = snap
                    .statuses
                    .iter()
                    .filter(|s| {
                        snap.bot_group_assignments
                            .get(&s.bot.id)
                            .map(String::as_str)
                            != Some(group.id.as_str())
                    })
                    .take(5)
                    .collect();
                if !addable_bots.is_empty() {
                    card = card.child(render_menu_divider(theme)).child(
                        view().px(px(8.0)).pt(px(2.0)).pb(px(3.0)).child(
                            text(locale.tr("Add Bot", "添加 Bot", "新增 Bot"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        ),
                    );
                    for candidate in addable_bots {
                        let bid_add = candidate.bot.id.clone();
                        let gid_add = group.id.clone();
                        let b_add = bridge.clone();
                        card = card.child(render_menu_row(
                            candidate.bot.name.clone(),
                            Some(icons::plus()),
                            false,
                            false,
                            theme,
                            move || {
                                b_add.send(BotSpaceCommand::AssignBotGroup {
                                    bot_id: bid_add.clone(),
                                    group_id: Some(gid_add.clone()),
                                });
                                signals.context_menu.set(None);
                            },
                        ));
                    }
                }

                card = card.child(render_menu_divider(theme));
                let delete_armed = menu_state.delete_armed;
                if delete_armed {
                    card = card.child(
                        view().w_full().px(px(8.0)).py(px(3.0)).child(
                            text(locale.tr(
                                "Only dissolves the group; Bots stay intact",
                                "仅解散分组，不会删除组内 Bot",
                                "僅解散分組，不會刪除組內 Bot",
                            ))
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                    );
                }
                let menu_clone = menu_state.clone();
                let gid_del = group.id.clone();
                let b_del = bridge;
                card = card.child(render_menu_row(
                    if delete_armed {
                        locale.tr("Confirm delete group", "确认删除分组", "確認刪除分組")
                    } else {
                        locale.tr("Delete group", "删除分组", "刪除分組")
                    },
                    Some(icons::trash()),
                    false,
                    true,
                    theme,
                    move || {
                        if delete_armed {
                            b_del.send(BotSpaceCommand::DeleteBotGroup {
                                group_id: gid_del.clone(),
                            });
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

/// Independent overlay layer mounted as a sibling of `render_sidebar_root` inside
/// `BotSidebarRoot`, so live streaming snapshot ticks never rebuild or drop an
/// open create/filter popover or context menu mid-click.
pub(crate) fn render_sidebar_overlays(
    snapshot: Signal<Arc<BotSpaceSnapshot>>,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement + use<> {
    dynamic(move || {
        let filter_open = signals.filter_menu_open.get();
        let create_open = signals.create_menu_open.get();
        let active_menu = signals.context_menu.get();
        if !filter_open && !create_open && active_menu.is_none() {
            return view().into_element();
        }
        let snap = snapshot.get_untracked();
        let theme = SpaceTheme::from_snapshot(&snap);
        let locale = snap.locale;
        let active_filter = signals.filter_tab.get().min(2);
        let hide_paused = signals.hide_paused.get();
        let active_only = signals.active_only.get();
        let (active_sort, active_topic_sort) = snapshot.with(|s| (s.sort_mode, s.topic_sort_mode));
        let multi_select_active = signals.multi_select_mode.get_untracked();
        let valid_selected_ids: Vec<BotId> = signals
            .selected_bot_ids
            .get_untracked()
            .into_iter()
            .filter(|id| snap.statuses.iter().any(|s| &s.bot.id == id))
            .collect();

        on_key_with(
            "escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                signals.close_menus();
            },
        );

        let mut layer = view().absolute().inset(px(0.0)).z_index(30);
        if filter_open {
            layer = layer.child(render_filter_menu_overlay(
                active_filter,
                hide_paused,
                active_only,
                active_sort,
                active_topic_sort,
                locale,
                theme,
                bridge.clone(),
                signals,
            ));
        }
        if create_open {
            layer = layer.child(render_create_menu_overlay(
                &snap,
                locale,
                theme,
                bridge.clone(),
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use nsh_core::{
        AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size, TextEngine,
        TextLayout,
        element::{Root, component},
    };
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotExpressionState,
        BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle, BotStatusSnapshot,
        SessionToolSettings, VibexSessionId, WorkspaceId,
    };

    use super::*;

    struct FixedTextEngine;
    impl TextEngine for FixedTextEngine {
        type Prepared = usize;
        fn prepare(&self, text: &AttributedText) -> usize {
            text.text.chars().count()
        }
        fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
            Size {
                width: Points((chars as f32) * 7.0),
                height: Points(18.0),
            }
        }
        fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
            TextLayout(Arc::new(()))
        }
    }

    type MenuFactory = Box<dyn FnOnce() -> View>;

    thread_local! {
        static TEST_MENU_FACTORY: RefCell<Option<MenuFactory>> = const { RefCell::new(None) };
    }

    #[component]
    fn MenuHarness() -> impl IntoElement {
        let factory = TEST_MENU_FACTORY
            .with(|slot| slot.borrow_mut().take())
            .expect("test menu factory populated");
        factory()
    }

    fn make_status(bot_id: BotId) -> BotStatusSnapshot {
        BotStatusSnapshot {
            bot: BotRecord {
                id: bot_id,
                slug: "capsule".to_string(),
                name: "胶囊".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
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
                home_session_id: Some(VibexSessionId::parse("session_capsule_home").unwrap()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                peer_link_preset: Default::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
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
    fn bot_context_menu_settings_action_selects_bot_and_reveals_settings_root() {
        let bot_id = BotId::parse("bot_ctx_settings").unwrap();
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(make_status(bot_id.clone()));
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());
        let mut reveal_rx = bridge.subscribe_reveal_inspector();

        let menu_state = SidebarContextMenuState {
            target: SidebarContextTarget::Bot(bot_id.clone()),
            x: 120.0,
            y: 220.0,
            delete_armed: false,
        };
        let bridge_for_view = bridge.clone();
        TEST_MENU_FACTORY.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let signals = BotSidebarSignals::new();
                signals.context_menu.set(Some(menu_state.clone()));
                let theme = SpaceTheme::for_mode(false);
                view().size_full().child(render_context_menu_overlay(
                    &menu_state,
                    &snap,
                    &[],
                    false,
                    snap.locale,
                    theme,
                    bridge_for_view,
                    signals,
                ))
            }));
        });

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(800.0),
                height: Points(600.0),
            },
        );
        let root = Root::new::<MenuHarness>(|| ());
        core.mount_root(&root);

        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut pressable: HashSet<NodeId> = HashSet::new();
        let mut ordered_texts: Vec<(NodeId, String)> = Vec::new();
        for _ in 0..4 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                match item {
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Text { id, text, .. } => {
                        ordered_texts.push((id, text.text.to_string()));
                    }
                    MountItem::Events { id, events } => {
                        if events.contains(EventKind::Press) {
                            pressable.insert(id);
                        } else {
                            pressable.remove(&id);
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut cur = ordered_texts
            .iter()
            .find_map(|(id, text)| (text == "设置").then_some(*id))
            .expect("Bot sidebar context menu should include a Settings entry");
        while !pressable.contains(&cur) {
            cur = *parents
                .get(&cur)
                .expect("Settings label should live inside a clickable menu row");
        }
        core.component_event(cur, EventKind::Press, &EventPayload::None);
        let _ = core.commit();

        let cmd = cmd_rx
            .try_recv()
            .expect("clicking Settings should select the Bot");
        assert!(matches!(cmd, BotSpaceCommand::SelectBot(id) if id == bot_id));

        let reveal = reveal_rx
            .try_recv()
            .expect("clicking Settings should request revealing SettingsRoot");
        assert_eq!(reveal.bot_id, bot_id);
        assert_eq!(reveal.target, RevealInspectorTarget::SettingsRoot);
    }

    #[test]
    fn filter_menu_dispatches_list_and_topic_sort_commands() {
        let snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());
        let bridge_for_view = bridge.clone();

        TEST_MENU_FACTORY.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let signals = BotSidebarSignals::new();
                signals.sidebar_size.set((260.0, 560.0));
                signals.filter_menu_open.set(true);
                let theme = SpaceTheme::for_mode(false);
                view().size_full().child(render_filter_menu_overlay(
                    0,
                    false,
                    false,
                    BotSidebarSort::Created,
                    BotTopicSort::Created,
                    snap.locale,
                    theme,
                    bridge_for_view,
                    signals,
                ))
            }));
        });

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(800.0),
                height: Points(560.0),
            },
        );
        let root = Root::new::<MenuHarness>(|| ());
        core.mount_root(&root);

        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut pressable: HashSet<NodeId> = HashSet::new();
        let mut ordered_texts: Vec<(NodeId, String)> = Vec::new();
        let mut scroll_count = 0usize;
        for _ in 0..4 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                match item {
                    MountItem::Create { kind, .. } if format!("{kind:?}").contains("Scroll") => {
                        scroll_count += 1;
                    }
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Text { id, text, .. } => {
                        ordered_texts.push((id, text.text.to_string()));
                    }
                    MountItem::Events { id, events } => {
                        if events.contains(EventKind::Press) {
                            pressable.insert(id);
                        } else {
                            pressable.remove(&id);
                        }
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(
            scroll_count, 1,
            "filter/sort popover must wrap items in a bounded scroll() container"
        );

        let labels: Vec<&str> = ordered_texts.iter().map(|(_, t)| t.as_str()).collect();
        assert!(labels.contains(&"列表排序"));
        assert!(labels.contains(&"话题排序"));
        assert!(labels.contains(&"手动排序"));

        // Click "手动排序" (Manual order) in List sort section.
        let mut cur = ordered_texts
            .iter()
            .find_map(|(id, text)| (text == "手动排序").then_some(*id))
            .expect("Manual order option should be present");
        while !pressable.contains(&cur) {
            cur = *parents
                .get(&cur)
                .expect("Manual order inside pressable row");
        }
        core.component_event(cur, EventKind::Press, &EventPayload::None);
        let _ = core.commit();

        let cmd = cmd_rx
            .try_recv()
            .expect("clicking Manual order should emit SetBotSidebarSort");
        assert!(matches!(
            cmd,
            BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Manual)
        ));

        // Both "更新时间" (Last updated) rows (List sort + Topic sort) dispatch their respective commands.
        let updated_ids: Vec<NodeId> = ordered_texts
            .iter()
            .filter_map(|(id, text)| (text == "更新时间").then_some(*id))
            .collect();
        assert_eq!(updated_ids.len(), 2);
        let mut updated_cmds = Vec::new();
        for id in updated_ids {
            let mut cur = id;
            while !pressable.contains(&cur) {
                cur = *parents
                    .get(&cur)
                    .expect("Updated option inside pressable row");
            }
            core.component_event(cur, EventKind::Press, &EventPayload::None);
            let _ = core.commit();
            updated_cmds.push(
                cmd_rx
                    .try_recv()
                    .expect("clicking Updated should emit a sort command"),
            );
        }
        assert!(
            updated_cmds.iter().any(|cmd| matches!(
                cmd,
                BotSpaceCommand::SetBotSidebarSort(BotSidebarSort::Updated)
            )),
            "expected List sort Updated command, got {updated_cmds:?}"
        );
        assert!(
            updated_cmds
                .iter()
                .any(|cmd| matches!(cmd, BotSpaceCommand::SetBotTopicSort(BotTopicSort::Updated))),
            "expected Topic sort Updated command, got {updated_cmds:?}"
        );
    }

    #[test]
    fn topic_context_menu_capabilities_enforces_cloud_and_local_rules() {
        // Cloud Assistant home topic has no context menu actions.
        let cloud_home = topic_context_menu_capabilities(true, true, false);
        assert!(!cloud_home.has_any());
        assert!(!cloud_home.can_rename);
        assert!(!cloud_home.can_archive_or_restore);
        assert!(!cloud_home.can_delete);

        // Cloud Assistant non-home side topics allow archive / restore only.
        let cloud_side_active = topic_context_menu_capabilities(true, false, false);
        assert!(cloud_side_active.has_any());
        assert!(!cloud_side_active.can_rename);
        assert!(cloud_side_active.can_archive_or_restore);
        assert!(!cloud_side_active.can_delete);

        let cloud_side_archived = topic_context_menu_capabilities(true, false, true);
        assert!(cloud_side_archived.has_any());
        assert!(!cloud_side_archived.can_rename);
        assert!(cloud_side_archived.can_archive_or_restore);
        assert!(!cloud_side_archived.can_delete);

        // Local Bot topics retain full local lifecycle actions.
        let local_home = topic_context_menu_capabilities(false, true, false);
        assert!(local_home.can_rename);
        assert!(!local_home.can_archive_or_restore);
        assert!(!local_home.can_delete);

        let local_side_active = topic_context_menu_capabilities(false, false, false);
        assert!(local_side_active.can_rename);
        assert!(local_side_active.can_archive_or_restore);
        assert!(!local_side_active.can_delete);

        let local_side_archived = topic_context_menu_capabilities(false, false, true);
        assert!(local_side_archived.can_rename);
        assert!(local_side_archived.can_archive_or_restore);
        assert!(local_side_archived.can_delete);
    }

    #[test]
    fn cloud_assistant_topic_context_menu_guards_home_and_supports_archive_and_restore() {
        use vibex_core::{
            AgentSessionState, BotBackingKind, BotHomeSessionSummary, CloudAssistantAccountId,
        };

        let bot_id = BotId::parse("bot_cloud_ctx").unwrap();
        let home_sid = VibexSessionId::parse("session_cloud_home").unwrap();
        let active_side_sid = VibexSessionId::parse("session_cloud_side_active").unwrap();
        let archived_side_sid = VibexSessionId::parse("session_cloud_side_archived").unwrap();

        let mut status = make_status(bot_id.clone());
        status.bot.backing_kind = BotBackingKind::CloudAssistant;
        status.bot.cloud_assistant_account_id =
            Some(CloudAssistantAccountId::parse("ca_acc_ctx").unwrap());
        status.bot.home_session_id = Some(home_sid.clone());

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status);
        snap.bot_topics.insert(
            bot_id.clone(),
            vec![
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: home_sid.clone(),
                    is_home: true,
                    title: "Muse".to_string(),
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    message_count: 0,
                    preview: None,
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: active_side_sid.clone(),
                    is_home: false,
                    title: "Active Side Thread".to_string(),
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    message_count: 0,
                    preview: None,
                    created_at_ms: 2_000,
                    updated_at_ms: 2_500,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: archived_side_sid.clone(),
                    is_home: false,
                    title: "Archived Side Thread".to_string(),
                    state: AgentSessionState::Archived,
                    unread_count: 0,
                    pending_attention_count: 0,
                    message_count: 0,
                    preview: None,
                    created_at_ms: 3_000,
                    updated_at_ms: 3_500,
                    archived_at_ms: Some(4_000),
                    pending_context_reset_at_ms: None,
                },
            ],
        );

        let mount_menu = |target_sid: VibexSessionId| {
            let (bridge, cmd_rx) = BotSpaceBridge::new(snap.clone());
            let menu_state = SidebarContextMenuState {
                target: SidebarContextTarget::Topic {
                    bot_id: bot_id.clone(),
                    session_id: target_sid,
                },
                x: 100.0,
                y: 160.0,
                delete_armed: false,
            };
            let snap_clone = snap.clone();
            let bridge_for_view = bridge.clone();
            TEST_MENU_FACTORY.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(move || {
                    let signals = BotSidebarSignals::new();
                    signals.context_menu.set(Some(menu_state.clone()));
                    let theme = SpaceTheme::for_mode(false);
                    view().size_full().child(render_context_menu_overlay(
                        &menu_state,
                        &snap_clone,
                        &[],
                        false,
                        snap_clone.locale,
                        theme,
                        bridge_for_view,
                        signals,
                    ))
                }));
            });
            let mut core = Core::new(
                FixedTextEngine,
                Size {
                    width: Points(800.0),
                    height: Points(600.0),
                },
            );
            let root = Root::new::<MenuHarness>(|| ());
            core.mount_root(&root);

            let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
            let mut pressable: HashSet<NodeId> = HashSet::new();
            let mut ordered_texts: Vec<(NodeId, String)> = Vec::new();
            for _ in 0..4 {
                let Some(batch) = core.commit() else {
                    break;
                };
                for item in batch.items {
                    match item {
                        MountItem::Insert { parent, child, .. } => {
                            parents.insert(child, parent);
                        }
                        MountItem::Text { id, text, .. } => {
                            ordered_texts.push((id, text.text.to_string()));
                        }
                        MountItem::Events { id, events } => {
                            if events.contains(EventKind::Press) {
                                pressable.insert(id);
                            } else {
                                pressable.remove(&id);
                            }
                        }
                        _ => {}
                    }
                }
            }
            (core, cmd_rx, parents, pressable, ordered_texts)
        };

        // 1. Primary/home Cloud Assistant topic renders no menu rows.
        let (_core_home, _rx_home, _p_home, _pr_home, home_texts) = mount_menu(home_sid);
        assert!(
            home_texts.is_empty(),
            "Cloud Assistant home topic must remain non-archivable with no menu items: {home_texts:?}"
        );

        // 2. Active Cloud Assistant side topic shows ONLY "归档话题" and emits ArchiveDirectTopic(true).
        let (mut core_act, mut rx_act, p_act, pr_act, act_texts) =
            mount_menu(active_side_sid.clone());
        let act_labels: Vec<&str> = act_texts.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(act_labels, vec!["归档话题"]);
        let mut cur = act_texts[0].0;
        while !pr_act.contains(&cur) {
            cur = *p_act.get(&cur).expect("Archive row inside button");
        }
        core_act.component_event(cur, EventKind::Press, &EventPayload::None);
        let _ = core_act.commit();
        let cmd = rx_act
            .try_recv()
            .expect("clicking Archive topic should emit ArchiveDirectTopic");
        assert!(matches!(
            cmd,
            BotSpaceCommand::ArchiveDirectTopic {
                bot_id: ref bid,
                session_id: ref sid,
                archived: true,
            } if bid == &bot_id && sid == &active_side_sid
        ));

        // 3. Archived Cloud Assistant side topic shows ONLY "恢复话题" (no Delete) and emits ArchiveDirectTopic(false).
        let (mut core_arch, mut rx_arch, p_arch, pr_arch, arch_texts) =
            mount_menu(archived_side_sid.clone());
        let arch_labels: Vec<&str> = arch_texts.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(arch_labels, vec!["恢复话题"]);
        let mut cur = arch_texts[0].0;
        while !pr_arch.contains(&cur) {
            cur = *p_arch.get(&cur).expect("Restore row inside button");
        }
        core_arch.component_event(cur, EventKind::Press, &EventPayload::None);
        let _ = core_arch.commit();
        let cmd = rx_arch
            .try_recv()
            .expect("clicking Restore topic should emit ArchiveDirectTopic");
        assert!(matches!(
            cmd,
            BotSpaceCommand::ArchiveDirectTopic {
                bot_id: ref bid,
                session_id: ref sid,
                archived: false,
            } if bid == &bot_id && sid == &archived_side_sid
        ));
    }
}
