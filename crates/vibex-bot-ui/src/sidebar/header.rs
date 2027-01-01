//! Compact top header for the Bot left sidebar:
//! - Single slim title row (`Bots` + 3 ghost 26px icon actions: Filter, Search, `+`)
//! - On-demand collapsible search bar (auto-shown when total items >= 6 unless dismissed)
//!   that mounts/unmounts inside `header` without remounting the list's `scroll()` viewport
//! - Inline New Group input & Multi-select batch toolbar

use std::sync::Arc;

use nsh_base::{button, input, tooltip};
use nsh_core::prelude::*;
use vibex_core::BotId;

use crate::{
    bridge::{
        BotSidebarMultiInstanceMode, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale,
        BotSpaceSnapshot, BotSpaceViewTarget,
    },
    controls::{icon_btn, pill_button},
    icons,
    theme::{SpaceTheme, with_alpha},
};

use super::{
    BotSidebarCategoryTab, BotSidebarSignals, BotSidebarSort, BotTopicSort, SidebarSearchHit,
    collect_visible_search_hits, compute_sidebar_category_tabs, create_room_command_for_selection,
    menus::render_menu_row, resolve_effective_category, should_show_search_bar,
};

#[derive(Clone, PartialEq, Eq)]
struct HeaderState {
    locale: BotSpaceLocale,
    total_items: usize,
    can_create: bool,
    is_create_route_active: bool,
    is_non_focal_tab: bool,
    has_non_default_sort: bool,
}

fn derive_header_state(snap: &BotSpaceSnapshot) -> HeaderState {
    let has_non_default_sort =
        snap.sort_mode != BotSidebarSort::Created || snap.topic_sort_mode != BotTopicSort::Created;
    if !snap.runtime_sections.is_empty() {
        match snap.multi_instance_mode {
            BotSidebarMultiInstanceMode::Grouped => {
                let total_items: usize = snap
                    .runtime_sections
                    .iter()
                    .map(|sec| {
                        if sec.is_focal {
                            snap.statuses.len() + snap.rooms.len()
                        } else {
                            sec.statuses.len() + sec.rooms.len()
                        }
                    })
                    .sum();
                return HeaderState {
                    locale: snap.locale,
                    total_items,
                    can_create: true,
                    is_create_route_active: matches!(
                        snap.target,
                        BotSpaceViewTarget::CreateBot | BotSpaceViewTarget::NewGroup
                    ),
                    is_non_focal_tab: false,
                    has_non_default_sort,
                };
            }
            BotSidebarMultiInstanceMode::Tabs => {
                if let Some(section) = snap.selected_runtime_section()
                    && !section.is_focal
                {
                    return HeaderState {
                        locale: snap.locale,
                        total_items: section.statuses.len() + section.rooms.len(),
                        can_create: section.is_online,
                        is_create_route_active: false,
                        is_non_focal_tab: true,
                        has_non_default_sort,
                    };
                }
            }
            BotSidebarMultiInstanceMode::Single => {}
        }
    }

    HeaderState {
        locale: snap.locale,
        total_items: snap.statuses.len() + snap.rooms.len(),
        can_create: true,
        is_create_route_active: matches!(
            snap.target,
            BotSpaceViewTarget::CreateBot | BotSpaceViewTarget::NewGroup
        ),
        is_non_focal_tab: false,
        has_non_default_sort,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct CategoryTabsBarState {
    locale: BotSpaceLocale,
    tabs: Vec<BotSidebarCategoryTab>,
}

fn dispatch_search_hit(hit: SidebarSearchHit, bridge: &Arc<BotSpaceBridge>) {
    match hit {
        SidebarSearchHit::Bot {
            runtime_id: Some(runtime_id),
            bot_id,
        } => {
            bridge.send(BotSpaceCommand::SelectScopedBot { runtime_id, bot_id });
        }
        SidebarSearchHit::Bot {
            runtime_id: None,
            bot_id,
        } => {
            bridge.send(BotSpaceCommand::SelectBot(bot_id));
        }
        SidebarSearchHit::Room {
            runtime_id: Some(runtime_id),
            room_id,
        } => {
            bridge.send(BotSpaceCommand::SelectScopedRoom {
                runtime_id,
                room_id,
            });
        }
        SidebarSearchHit::Room {
            runtime_id: None,
            room_id,
        } => {
            bridge.send(BotSpaceCommand::SelectRoom(room_id));
        }
        SidebarSearchHit::PeerBot {
            instance_id,
            bot_id,
        } => {
            bridge.send(BotSpaceCommand::OpenPeerBotChat {
                instance_id,
                bot_id,
            });
        }
    }
}

fn render_category_pill_bar(
    sidebar_body_memo: Memo<BotSpaceSnapshot>,
    theme_memo: Memo<SpaceTheme>,
    signals: BotSidebarSignals,
) -> impl IntoElement + use<> {
    let cat_bar_memo = computed(move || {
        sidebar_body_memo.with(|snap| CategoryTabsBarState {
            locale: snap.locale,
            tabs: compute_sidebar_category_tabs(snap),
        })
    });

    when(
        move || !cat_bar_memo.with(|state| state.tabs.is_empty()),
        move || {
            view()
                .w_full()
                .child(scroll().horizontal().w_full().child(dynamic(move || {
                    let state = cat_bar_memo.get();
                    let theme = theme_memo.get();
                    let active_cat =
                        resolve_effective_category(signals.active_category.get(), &state.tabs);

                    let mut row = view()
                        .role(AccessibilityRole::Tablist)
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .py(px(1.0));

                    for tab in state.tabs {
                        let is_active = tab.category == active_cat;
                        let label = tab.category.label(state.locale);
                        let cat = tab.category;
                        let bg = if is_active {
                            theme.sidebar_category_pill_active_bg()
                        } else {
                            Hsla::transparent_black()
                        };
                        let border = if is_active {
                            theme.sidebar_category_pill_active_border()
                        } else {
                            Hsla::transparent_black()
                        };
                        let fg = if is_active {
                            theme.sidebar_category_pill_active_fg()
                        } else {
                            theme.fg_secondary
                        };

                        let mut pill = button()
                            .role(AccessibilityRole::Tab)
                            .selected(is_active)
                            .on_press(move || signals.select_category(cat))
                            .flex_shrink_0()
                            .h(px(26.0))
                            .px(px(9.0))
                            .rounded_full()
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(4.5))
                            .cursor_pointer()
                            .transition_all()
                            .duration(120.0)
                            .ease_out()
                            .active(|s| s.scale(0.96));

                        if !is_active {
                            pill = pill.hover(move |s| s.bg(theme.sidebar_hover_surface()));
                        }

                        pill = pill.child(
                            text(label)
                                .text_size(px(12.0))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(fg),
                        );

                        if !is_active && tab.needs_attention > 0 {
                            let tip_text = state.locale.tr_fmt(
                                "{label} · {count} need you",
                                "{label} · {count} 项待确认",
                                "{label} · {count} 項待確認",
                                &[
                                    ("label", label.to_string()),
                                    ("count", tab.needs_attention.to_string()),
                                ],
                            );
                            pill = pill
                                .child(
                                    view()
                                        .size(px(5.5))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(theme.warning),
                                )
                                .tooltip(
                                    tooltip()
                                        .placement(Placement::Bottom)
                                        .delay(600.0)
                                        .offset(Points(6.0))
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(theme.surface_elevated)
                                        .border_1()
                                        .border_color(theme.border)
                                        .shadow_md()
                                        .child(
                                            text(tip_text).text_size(px(11.0)).text_color(theme.fg),
                                        ),
                                );
                        } else if !is_active && tab.unread_count > 0 {
                            let badge_label = if tab.unread_count > 99 {
                                "99+".to_string()
                            } else {
                                tab.unread_count.to_string()
                            };
                            let tip_text = state.locale.tr_fmt(
                                "{label} · {count} unread",
                                "{label} · {count} 条未读",
                                "{label} · {count} 條未讀",
                                &[
                                    ("label", label.to_string()),
                                    ("count", tab.unread_count.to_string()),
                                ],
                            );
                            pill = pill
                                .child(
                                    view()
                                        .min_w(px(15.0))
                                        .h(px(15.0))
                                        .px(px(4.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(theme.sidebar_category_pill_unread_bg())
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(badge_label)
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(
                                                    theme.sidebar_category_pill_unread_fg(),
                                                ),
                                        ),
                                )
                                .tooltip(
                                    tooltip()
                                        .placement(Placement::Bottom)
                                        .delay(600.0)
                                        .offset(Points(6.0))
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(theme.surface_elevated)
                                        .border_1()
                                        .border_color(theme.border)
                                        .shadow_md()
                                        .child(
                                            text(tip_text).text_size(px(11.0)).text_color(theme.fg),
                                        ),
                                );
                        }

                        row = row.child(pill);
                    }

                    row
                })))
        },
    )
}

/// Renders the persistent sidebar header outside the list `scroll()` viewport,
/// so opening/closing search, switching categories, or opening menus never
/// unmounts or jumps scroll.
pub(crate) fn render_sidebar_header(
    snapshot: Signal<Arc<BotSpaceSnapshot>>,
    sidebar_body_memo: Memo<BotSpaceSnapshot>,
    theme_memo: Memo<SpaceTheme>,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let header_memo = computed(move || snapshot.with(|s| derive_header_state(s)));
    let search_visible_memo = computed(move || {
        let total = header_memo.get().total_items;
        let open = signals.search_open.get();
        let dismissed = signals.search_dismissed.get();
        let has_query = signals.search_query.with(|q| !q.is_empty());
        should_show_search_bar(total, open, has_query, dismissed)
    });

    let search_input_ref = element_ref();
    let new_group_input_ref = element_ref();

    // Auto-focus search input whenever the user explicitly opens search.
    effect(move || {
        if signals.search_open.get() {
            spawn(async move {
                search_input_ref.focus();
            });
        }
    });

    // Auto-focus inline new-group input when opened from the `+` create menu.
    effect(move || {
        if signals.new_group_open.get() {
            spawn(async move {
                new_group_input_ref.focus();
            });
        }
    });

    // Filter button with active indicator dot
    let filter_hover = crate::animated_icon::BotIconHover::new("bot-sidebar:filter");
    let filter_enter_hover = filter_hover.clone();
    let filter_leave_hover = filter_hover.clone();
    let filter_btn = view()
        .relative()
        .child(
            button()
                .on_press(move || {
                    signals.context_menu.set(None);
                    signals.create_menu_open.set(false);
                    signals
                        .filter_menu_open
                        .set(!signals.filter_menu_open.get_untracked());
                })
                .on_mouse_enter(move |_ev: &MouseEvent| filter_enter_hover.enter())
                .on_mouse_leave(move |_ev: &MouseEvent| filter_leave_hover.leave())
                .size(px(26.0))
                .flex_shrink_0()
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(move || {
                    let theme = theme_memo.get();
                    let active = signals.filter_menu_open.get()
                        || signals.has_active_filters()
                        || header_memo.get().has_non_default_sort;
                    if active {
                        theme.sidebar_control_active()
                    } else {
                        Hsla::transparent_black()
                    }
                })
                .transition_all()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(theme_memo.get_untracked().sidebar_hover_surface()))
                .active(|s| s.scale(0.93))
                .child(crate::animated_icon::bot_animated_icon_reactive(
                    crate::animated_icon::BotAnimatedIconKind::Funnel,
                    filter_hover,
                    13.0,
                    move || {
                        let theme = theme_memo.get();
                        let active = signals.filter_menu_open.get()
                            || signals.has_active_filters()
                            || header_memo.get().has_non_default_sort;
                        if active {
                            theme.primary
                        } else {
                            theme.fg_secondary
                        }
                    },
                )),
        )
        .child(when(
            move || signals.has_active_filters() || header_memo.get().has_non_default_sort,
            move || {
                view()
                    .absolute()
                    .top(px(3.0))
                    .right(px(3.0))
                    .size(px(5.5))
                    .rounded_full()
                    .bg(move || theme_memo.get().primary)
                    .pointer_events(PointerEvents::None)
            },
        ));

    // Search toggle button
    let search_hover = crate::animated_icon::BotIconHover::new("bot-sidebar:search");
    let search_enter_hover = search_hover.clone();
    let search_leave_hover = search_hover.clone();
    let search_btn = button()
        .on_press(move || {
            signals.close_menus();
            if search_visible_memo.get_untracked() {
                signals.dismiss_search();
            } else {
                signals.search_dismissed.set(false);
                signals.search_open.set(true);
                signals.search_highlight_idx.set(0);
            }
        })
        .on_mouse_enter(move |_ev: &MouseEvent| search_enter_hover.enter())
        .on_mouse_leave(move |_ev: &MouseEvent| search_leave_hover.leave())
        .size(px(26.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(move || {
            let theme = theme_memo.get();
            if search_visible_memo.get() {
                theme.sidebar_control_active()
            } else {
                Hsla::transparent_black()
            }
        })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(theme_memo.get_untracked().sidebar_hover_surface()))
        .active(|s| s.scale(0.93))
        .child(crate::animated_icon::bot_animated_icon_reactive(
            crate::animated_icon::BotAnimatedIconKind::Search,
            search_hover,
            13.5,
            move || {
                let theme = theme_memo.get();
                if search_visible_memo.get() {
                    theme.primary
                } else {
                    theme.fg_secondary
                }
            },
        ));

    // Unified `+` Create dropdown button
    let create_btn = when(
        move || header_memo.get().can_create,
        move || {
            let create_hover = crate::animated_icon::BotIconHover::new("bot-sidebar:create");
            let create_enter_hover = create_hover.clone();
            let create_leave_hover = create_hover.clone();
            button()
                .on_press(move || {
                    signals.context_menu.set(None);
                    signals.filter_menu_open.set(false);
                    signals
                        .create_menu_open
                        .set(!signals.create_menu_open.get_untracked());
                })
                .on_mouse_enter(move |_ev: &MouseEvent| create_enter_hover.enter())
                .on_mouse_leave(move |_ev: &MouseEvent| create_leave_hover.leave())
                .size(px(26.0))
                .flex_shrink_0()
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(move || {
                    let theme = theme_memo.get();
                    let active = signals.create_menu_open.get()
                        || signals.new_group_open.get()
                        || header_memo.get().is_create_route_active;
                    if active {
                        theme.sidebar_control_active()
                    } else {
                        Hsla::transparent_black()
                    }
                })
                .transition_all()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(theme_memo.get_untracked().sidebar_hover_surface()))
                .active(|s| s.scale(0.93))
                .child(crate::animated_icon::bot_animated_icon_reactive(
                    crate::animated_icon::BotAnimatedIconKind::Plus,
                    create_hover,
                    14.5,
                    move || {
                        let theme = theme_memo.get();
                        let active = signals.create_menu_open.get()
                            || signals.new_group_open.get()
                            || header_memo.get().is_create_route_active;
                        if active {
                            theme.primary
                        } else {
                            theme.fg_secondary
                        }
                    },
                ))
        },
    );

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(move || header_memo.get().locale.tr("Bots", "Bots", "Bots"))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme_memo.get().fg_secondary),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(filter_btn)
                .child(search_btn)
                .child(create_btn),
        );

    // Collapsible compact search bar with keyboard ↑ / ↓ / Enter / Esc navigation
    let b_search_submit = bridge.clone();
    let search_bar = when(
        move || search_visible_memo.get(),
        move || {
            let b_submit = b_search_submit.clone();
            let b_kb_enter = b_search_submit.clone();
            let locale = header_memo.get_untracked().locale;
            let theme = theme_memo.get_untracked();

            let nav_keys = when(
                move || signals.search_focused.get(),
                move || {
                    on_key_with(
                        "down",
                        KeyOptions {
                            when: nsh_core::keymap::When::Always,
                            over_focused: nsh_core::keymap::OverFocused::Always,
                            repeat: true,
                            ..Default::default()
                        },
                        move |_| {
                            let hits_len = snapshot.with_untracked(|snap| {
                                collect_visible_search_hits(
                                    snap,
                                    &signals.search_query.get_untracked(),
                                    signals.active_category.get_untracked(),
                                    signals.hide_paused.get_untracked(),
                                    signals.active_only.get_untracked(),
                                    snap.sort_mode,
                                )
                                .len()
                            });
                            if hits_len > 0 {
                                let cur = signals.search_highlight_idx.get_untracked();
                                signals.search_highlight_idx.set((cur + 1) % hits_len);
                            }
                        },
                    );
                    on_key_with(
                        "up",
                        KeyOptions {
                            when: nsh_core::keymap::When::Always,
                            over_focused: nsh_core::keymap::OverFocused::Always,
                            repeat: true,
                            ..Default::default()
                        },
                        move |_| {
                            let hits_len = snapshot.with_untracked(|snap| {
                                collect_visible_search_hits(
                                    snap,
                                    &signals.search_query.get_untracked(),
                                    signals.active_category.get_untracked(),
                                    signals.hide_paused.get_untracked(),
                                    signals.active_only.get_untracked(),
                                    snap.sort_mode,
                                )
                                .len()
                            });
                            if hits_len > 0 {
                                let cur = signals.search_highlight_idx.get_untracked();
                                signals.search_highlight_idx.set(if cur == 0 {
                                    hits_len - 1
                                } else {
                                    cur - 1
                                });
                            }
                        },
                    );
                    on_key_with(
                        "escape",
                        KeyOptions {
                            when: nsh_core::keymap::When::Always,
                            over_focused: nsh_core::keymap::OverFocused::Always,
                            ..Default::default()
                        },
                        move |_| {
                            signals.dismiss_search();
                        },
                    );
                    let _ = &b_kb_enter;
                    view()
                },
            );

            view()
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded_full()
                .bg(move || theme_memo.get().sidebar_subtle_surface())
                .border_1()
                .border_color(move || {
                    let t = theme_memo.get();
                    if signals.search_focused.get() {
                        with_alpha(t.primary, 0.5)
                    } else {
                        t.sidebar_glass_border()
                    }
                })
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(nav_keys)
                .child(
                    svg(icons::search())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(move || theme_memo.get().fg_muted),
                )
                .child(
                    input()
                        .element_ref(&search_input_ref)
                        .flex_1()
                        .min_w(px(0.0))
                        .value(move || signals.search_query.get())
                        .placeholder(locale.tr(
                            "Search bots, tags & groups",
                            "搜索 Bot、标签与群聊",
                            "搜尋 Bot、標籤與群聊",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .on_focus(move || signals.search_focused.set(true))
                        .on_blur(move || signals.search_focused.set(false))
                        .on_change(move |val: &str| {
                            signals.search_query.set(val.to_string());
                            signals.search_highlight_idx.set(0);
                        })
                        .on_key_press(move |key: &str| {
                            if key == "Escape" {
                                signals.dismiss_search();
                            }
                        })
                        .on_submit(move |val: &str| {
                            let hits = snapshot.with_untracked(|snap| {
                                collect_visible_search_hits(
                                    snap,
                                    val,
                                    signals.active_category.get_untracked(),
                                    signals.hide_paused.get_untracked(),
                                    signals.active_only.get_untracked(),
                                    snap.sort_mode,
                                )
                            });
                            if !hits.is_empty() {
                                let idx = signals
                                    .search_highlight_idx
                                    .get_untracked()
                                    .min(hits.len() - 1);
                                dispatch_search_hit(hits[idx].clone(), &b_submit);
                            }
                        }),
                )
                .child(when(
                    move || signals.search_query.with(|q| !q.is_empty()),
                    move || {
                        let t = theme_memo.get_untracked();
                        icon_btn(
                            icons::x_mark(),
                            18.0,
                            11.0,
                            t.fg_muted,
                            t.surface_hover,
                            None,
                            move || {
                                signals.search_query.set(String::new());
                                signals.search_highlight_idx.set(0);
                                search_input_ref.focus();
                            },
                        )
                    },
                ))
        },
    );

    // Inline New Group creation input (opened from `+` menu)
    let b_group = bridge.clone();
    let new_group_bar = when(
        move || signals.new_group_open.get() && !header_memo.get().is_non_focal_tab,
        move || {
            let locale = header_memo.get_untracked().locale;
            let theme = theme_memo.get_untracked();
            let b_submit = b_group.clone();
            let b_btn = b_group.clone();
            view()
                .w_full()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(theme.sidebar_subtle_surface())
                .border_1()
                .border_color(theme.primary)
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    svg(icons::folder())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    input()
                        .element_ref(&new_group_input_ref)
                        .flex_1()
                        .min_w(px(0.0))
                        .value(move || signals.new_group_draft.get())
                        .placeholder(locale.tr("New group name", "新建分组名称", "新建分組名稱"))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.new_group_draft.set(val.to_string()))
                        .on_key_press(move |key: &str| {
                            if key == "Escape" {
                                signals.new_group_draft.set(String::new());
                                signals.new_group_open.set(false);
                            }
                        })
                        .on_submit(move |val: &str| {
                            let name = val.trim().to_string();
                            if !name.is_empty() {
                                b_submit.send(BotSpaceCommand::CreateBotGroup { name });
                                signals.new_group_draft.set(String::new());
                                signals.new_group_open.set(false);
                            }
                        }),
                )
                .child(icon_btn(
                    icons::check(),
                    20.0,
                    12.0,
                    theme.primary,
                    theme.surface_hover,
                    None,
                    move || {
                        let name = signals.new_group_draft.get_untracked().trim().to_string();
                        if !name.is_empty() {
                            b_btn.send(BotSpaceCommand::CreateBotGroup { name });
                            signals.new_group_draft.set(String::new());
                            signals.new_group_open.set(false);
                        }
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    20.0,
                    11.5,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        signals.new_group_draft.set(String::new());
                        signals.new_group_open.set(false);
                    },
                ))
        },
    );

    // Multi-select batch action bar (single-instance / focal mode)
    let b_multi = bridge;
    let multi_bar = when(
        move || signals.multi_select_mode.get() && !header_memo.get().is_non_focal_tab,
        move || {
            let b = b_multi.clone();
            dynamic(move || {
                let snap = snapshot.get();
                let theme = SpaceTheme::from_snapshot(&snap);
                let query = signals.search_query.get().trim().to_ascii_lowercase();
                let active_category = signals.active_category.get();
                let visible_bot_ids: Vec<BotId> = collect_visible_search_hits(
                    &snap,
                    &query,
                    active_category,
                    signals.hide_paused.get(),
                    signals.active_only.get(),
                    snap.sort_mode,
                )
                .into_iter()
                .filter_map(|h| match h {
                    SidebarSearchHit::Bot { bot_id, .. } => Some(bot_id),
                    SidebarSearchHit::Room { .. } | SidebarSearchHit::PeerBot { .. } => None,
                })
                .collect();
                let valid_selected_ids: Vec<BotId> = signals
                    .selected_bot_ids
                    .get()
                    .into_iter()
                    .filter(|id| snap.statuses.iter().any(|s| &s.bot.id == id))
                    .collect();
                render_multi_select_bar(
                    &snap,
                    &valid_selected_ids,
                    &visible_bot_ids,
                    snap.locale,
                    theme,
                    b.clone(),
                    signals,
                )
            })
        },
    );

    let category_pill_bar = render_category_pill_bar(sidebar_body_memo, theme_memo, signals);

    view()
        .w_full()
        .px(px(12.0))
        .pt(px(8.0))
        .pb(px(6.0))
        .gap(px(6.0))
        .child(title_row)
        .child(search_bar)
        .child(category_pill_bar)
        .child(new_group_bar)
        .child(multi_bar)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_multi_select_bar(
    snap: &BotSpaceSnapshot,
    selected_ids: &[BotId],
    visible_bot_ids: &[BotId],
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement + use<> {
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
        .rounded(px(10.0))
        .bg(theme.sidebar_selected_card())
        .border_1()
        .border_color(theme.sidebar_glass_border())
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
                                .bg(theme.sidebar_subtle_surface())
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.sidebar_hover_surface()))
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
                                .bg(theme.sidebar_subtle_surface())
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.sidebar_hover_surface()))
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
                    theme.sidebar_control_active()
                } else {
                    theme.sidebar_subtle_surface()
                },
                theme.sidebar_hover_surface(),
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
                theme.sidebar_subtle_surface(),
                theme.sidebar_hover_surface(),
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
                theme.sidebar_subtle_surface(),
                theme.sidebar_hover_surface(),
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
                .bg(theme.sidebar_subtle_surface())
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
