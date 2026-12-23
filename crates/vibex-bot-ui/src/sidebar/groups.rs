//! Custom Bot group headers and multi-instance runtime section headers/banners.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;

use crate::{
    bridge::{
        BotRuntimeHealthTone, BotRuntimeSectionSnapshot, BotSidebarGroup, BotSpaceBridge,
        BotSpaceCommand, BotSpaceLocale, OverlayDismissScope,
    },
    controls::icon_btn,
    icons,
    theme::{SpaceTheme, mix_hsla, scale_alpha, with_alpha},
};

use super::{
    BotSidebarSignals, RuntimeSectionDragPayload, SidebarContextMenuState, SidebarContextTarget,
    SidebarHoveredRow,
};

/// Read-only custom Bot group header mirrored for non-focal / offline runtime
/// tabs so cached group structure stays visible without flashing on reconnect.
pub(crate) fn render_mirrored_custom_group_header(
    group: &BotSidebarGroup,
    bot_count: usize,
    is_expanded: bool,
    online: bool,
    theme: SpaceTheme,
) -> impl IntoElement {
    let label = if !is_expanded && bot_count > 0 {
        format!("{} · {bot_count}", group.name)
    } else {
        group.name.clone()
    };
    let fg = if online {
        theme.fg_muted
    } else {
        with_alpha(theme.fg_muted, 0.72)
    };
    view()
        .w_full()
        .px(px(8.0))
        .pt(px(8.0))
        .pb(px(3.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(
            svg(if is_expanded {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            })
            .size(px(11.0))
            .flex_shrink_0()
            .text_color(fg),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_custom_group_header(
    group: &BotSidebarGroup,
    bot_count: usize,
    needs_you_count: usize,
    first_needs_you_bot: Option<vibex_core::BotId>,
    unread_count: usize,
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
        return view()
            .w_full()
            .px(px(6.0))
            .pt(px(6.0))
            .pb(px(3.0))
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
                            .value(move || signals.renaming_group_draft.get())
                            .placeholder(locale.tr("Group name", "分组名称", "分組名稱"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                signals.renaming_group_draft.set(v.to_string())
                            })
                            .on_key_press(move |key: &str| {
                                if key == "Escape" {
                                    signals.renaming_group_id.set(None);
                                }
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

    let hover_key = SidebarHoveredRow::Group(group.id.clone());
    let hover_key_memo = hover_key.clone();
    let hover_key_enter = hover_key.clone();
    let hover_key_move = hover_key.clone();
    let hover_key_leave = hover_key;
    let hovered = computed(move || signals.is_row_hovered(&hover_key_memo));
    let gid_toggle = group.id.clone();
    let gid_ctx = group.id.clone();
    let gid_more = group.id.clone();
    let gid_bg = group.id.clone();
    let gid_ctx_vis = group.id.clone();
    let b_ctx = bridge.clone();
    let b_more = bridge.clone();
    let b_toggle = bridge.clone();
    let b_ny = bridge;

    let label = if !is_expanded && bot_count > 0 {
        format!("{} · {bot_count}", group.name)
    } else {
        group.name.clone()
    };
    let collapsed_has_unread = !is_expanded && unread_count > 0;

    let mut header = view()
        .on_mouse_enter(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_enter.clone()))
        .on_mouse_move(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_move.clone()))
        .on_mouse_leave(move |_ev: &MouseEvent| signals.clear_hovered_row_if(&hover_key_leave))
        .on_context_menu(move |ev: &ContextMenuEvent| {
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.cancel_drag();
            signals.filter_menu_open.set(false);
            signals.create_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Group(gid_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .w_full()
        .px(px(4.0))
        .pt(px(6.0))
        .pb(px(2.0))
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
                Hsla::transparent_black()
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
                        .font_weight(if collapsed_has_unread {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_drop_hovered || collapsed_has_unread {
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
        let mut trailing = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(3.0));

        // Collapsed group attention summary: clickable pill expands group & focuses Bot
        if !is_expanded && needs_you_count > 0 {
            let gid_expand = group.id.clone();
            let target_bot = first_needs_you_bot;
            trailing = trailing.child(
                button()
                    .on_press(move || {
                        signals.close_menus();
                        b_ny.send(BotSpaceCommand::ToggleBotGroupCollapsed {
                            group_id: gid_expand.clone(),
                        });
                        if let Some(bid) = &target_bot {
                            b_ny.send(BotSpaceCommand::SelectBot(bid.clone()));
                        }
                    })
                    .h(px(18.0))
                    .px(px(5.5))
                    .rounded_full()
                    .bg(with_alpha(theme.warning, 0.16))
                    .hover(move |s| s.bg(with_alpha(theme.warning, 0.24)))
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        text(locale.tr_fmt(
                            "{count} need you",
                            "{count} 待确认",
                            "{count} 待確認",
                            &[("count", needs_you_count.to_string())],
                        ))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.warning),
                    ),
            );
        }

        // Hover-revealed `⋯` menu trigger (replaces permanent pencil + trash icons)
        trailing = trailing.child(when(
            move || {
                hovered.get()
                    || signals.context_menu.with(|m| {
                        matches!(
                            m,
                            Some(SidebarContextMenuState {
                                target: SidebarContextTarget::Group(id),
                                ..
                            }) if *id == gid_ctx_vis
                        )
                    })
            },
            move || {
                let gid_m = gid_more.clone();
                let b_m = b_more.clone();
                view()
                    .on_press(move |ev: &PressEvent| {
                        signals.cancel_drag();
                        b_m.dismiss_overlays(OverlayDismissScope::Main);
                        signals.filter_menu_open.set(false);
                        signals.create_menu_open.set(false);
                        signals.context_menu.set(Some(SidebarContextMenuState {
                            target: SidebarContextTarget::Group(gid_m.clone()),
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
                    )
            },
        ));

        header = header.child(trailing);
    }

    header
}

pub(crate) fn render_runtime_status_banner(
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
pub(crate) fn render_runtime_section_header(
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

    let hover_key = SidebarHoveredRow::RuntimeSection(section.runtime_id.clone());
    let hover_key_memo = hover_key.clone();
    let hover_key_enter = hover_key.clone();
    let hover_key_move = hover_key.clone();
    let hover_key_leave = hover_key;
    let hovered = computed(move || signals.is_row_hovered(&hover_key_memo));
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
            if is_ctx || (hovered.get() && !signals.runtime_drag_active.get()) {
                header_hover
            } else {
                header_bg
            }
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
        .on_mouse_enter(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_enter.clone()))
        .on_mouse_move(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_move.clone()))
        .on_mouse_leave(move |_ev: &MouseEvent| signals.clear_hovered_row_if(&hover_key_leave))
        .on_context_menu(move |ev: &ContextMenuEvent| {
            signals.cancel_drag();
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
            signals.create_menu_open.set(false);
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
                                signals.create_menu_open.set(false);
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
