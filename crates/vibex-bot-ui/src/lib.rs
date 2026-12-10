//! Native Shell (`nsh`) Bot Space UI crate for the Vibex desktop application.
//!
//! Embedded directly inside `apps/desktop` via `nsh_platform_gpui::AppView`
//! using a typed bidirectional [`BotSpaceBridge`].

pub mod avatar;
pub mod bridge;
pub mod carousel;
pub mod chat;
pub mod color_picker;
pub mod controls;
pub mod forms;
pub mod i18n;
pub mod icons;
pub mod inspector;
pub mod runtime_picker;
pub mod sidebar;
pub mod studio;
pub mod theme;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use vibex_core::{BotId, BotRoomReplyMode};

pub use crate::bridge::{
    BotBrandIcon, BotCreatingSnapshot, BotDocEditorSnapshot, BotDocTarget, BotFavoriteRuntimeModel,
    BotFilePreviewSnapshot, BotIdleCandidate, BotProjectChoice, BotRoomStreamingReply,
    BotRoutinePreset, BotSidebarGroup, BotSpaceAppearance, BotSpaceBridge, BotSpaceCommand,
    BotSpaceLocale, BotSpaceSnapshot, BotSpaceThemePalette, BotSpaceViewTarget, BotWorkspaceChoice,
    BotWorkspaceFileItem, OverlayDismissScope, ThemeRgba,
};

use crate::{
    controls::icon_btn,
    inspector::{BotInspectorSignals, render_bot_inspector, render_room_inspector},
    runtime_picker::{
        BotRuntimePickerSignals, render_runtime_popover_card, resolve_effective_selection,
    },
    sidebar::BotSidebarSignals,
    studio::{
        BotCreateSignals, BotDocEditorSignals, render_create_bot_studio, render_creating_bot_stage,
        render_doc_editor, render_file_preview_modal, render_idle_cleanup_modal,
    },
    theme::{SpaceTheme, with_alpha},
};

/// Returns whether animations should be reduced, combining the host OS
/// preference with Vibex's in-app `appearance.reduced_motion` setting.
pub(crate) fn effective_reduce_motion() -> bool {
    reduce_motion()
        || engine_context::<Arc<BotSpaceBridge>>().is_some_and(|bridge| bridge.reduced_motion())
}

fn use_bridge_snapshot() -> (Arc<BotSpaceBridge>, Signal<BotSpaceSnapshot>) {
    let bridge: Arc<BotSpaceBridge> = engine_context::<Arc<BotSpaceBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| BotSpaceBridge::new(BotSpaceSnapshot::default()).0);

    let snapshot = signal(bridge.latest_snapshot());

    // Stream snapshot updates from the GPUI host with coalescing so bursty
    // streaming tokens never stall the NSH UI thread.
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    (bridge, snapshot)
}

/// Embedded Native Shell sidebar root mounted inside the desktop's existing
/// left sidebar directly below the `Projects | Bots` tab bar.
#[component]
pub fn BotSidebarRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();
    let sidebar_signals = BotSidebarSignals::new();
    let avatar_clock = avatar::use_avatar_clock();

    let mut dismiss_rx = bridge.subscribe_dismiss_overlays();
    spawn(async move {
        while let Some(scope) = dismiss_rx.next().await {
            if matches!(
                scope,
                OverlayDismissScope::Sidebar | OverlayDismissScope::All
            ) {
                sidebar_signals.close_menus();
            }
        }
    });

    let bridge_render = bridge.clone();
    let bridge_overlays = bridge;

    view()
        .relative()
        .size_full()
        .style_with(move |s| {
            let weight = snapshot.with(|snap| snap.appearance.clamped_interface_font_weight());
            s.font_weight(FontWeight(weight))
        })
        .child(dynamic(move || {
            let snap = snapshot.get();
            let theme = SpaceTheme::from_snapshot(&snap);
            sidebar::render_sidebar(
                &snap,
                theme,
                bridge_render.clone(),
                sidebar_signals,
                avatar_clock,
            )
        }))
        .child(sidebar::render_sidebar_overlays(
            snapshot,
            bridge_overlays,
            sidebar_signals,
        ))
}

#[derive(Clone, PartialEq, Eq)]
enum MainStageKey {
    CreatingBot,
    DirectChat(BotId),
    RoomChat(String),
    NewGroup,
    CreateBot { has_existing_bots: bool },
    MemoryDoc,
    FallbackCreateBot,
}

fn resolve_main_stage_key(snap: &BotSpaceSnapshot) -> MainStageKey {
    if snap.creating_bot.is_some() {
        return MainStageKey::CreatingBot;
    }
    let has_existing_bots = !snap.statuses.is_empty() || !snap.rooms.is_empty();
    match &snap.target {
        BotSpaceViewTarget::Bot(bot_id) => {
            if snap.statuses.iter().any(|s| &s.bot.id == bot_id) {
                MainStageKey::DirectChat(bot_id.clone())
            } else {
                MainStageKey::FallbackCreateBot
            }
        }
        BotSpaceViewTarget::Room(room_id) => {
            if snap.rooms.iter().any(|r| &r.id == room_id) {
                MainStageKey::RoomChat(room_id.clone())
            } else {
                MainStageKey::FallbackCreateBot
            }
        }
        BotSpaceViewTarget::NewGroup => MainStageKey::NewGroup,
        BotSpaceViewTarget::CreateBot => MainStageKey::CreateBot { has_existing_bots },
        BotSpaceViewTarget::MemoryDoc => {
            if snap.doc_editor.is_some() {
                MainStageKey::MemoryDoc
            } else {
                MainStageKey::FallbackCreateBot
            }
        }
        BotSpaceViewTarget::None => MainStageKey::FallbackCreateBot,
    }
}

/// Embedded Native Shell main workspace root mounted inside the desktop's
/// center stage when `Bots` tab is active (no duplicate left sidebar).
#[component]
pub fn BotMainRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();

    // Tune Markdown bubble rhythm (matching user-bubble 20.5px line height and
    // comfortable paragraph/list spacing) and propagate user code typography
    // into all inline code spans and fenced code blocks rendered by `text_view`.
    provide_context(
        nsh_base::TextViewParts::new()
            .part(nsh_base::TextViewPart::Root, |s| {
                s.line_height(px(20.5)).gap(px(7.0))
            })
            .part(nsh_base::TextViewPart::Paragraph, |s| {
                s.line_height(px(20.5))
            })
            .part(nsh_base::TextViewPart::List, |s| s.gap(px(3.0)))
            .part(nsh_base::TextViewPart::ListItem, |s| {
                s.line_height(px(20.5))
            })
            .part(nsh_base::TextViewPart::ListItemContent, |s| s.gap(px(4.0)))
            .part(nsh_base::TextViewPart::Code, move |s| {
                let app = snapshot.with(|snap| snap.appearance.clone());
                let mut s = s
                    .text_size(px(app.markdown_inline_code_px()))
                    .font_weight(FontWeight(app.clamped_code_font_weight()));
                if let Some(family) = app
                    .code_font_family
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    s = s.font_family(SharedString::from(family.to_string()));
                }
                s
            })
            .part(nsh_base::TextViewPart::CodeBlockCode, move |s| {
                let app = snapshot.with(|snap| snap.appearance.clone());
                let code_px = app.code_font_base_px();
                let mut s = s
                    .text_size(px(code_px))
                    .line_height(px(code_px * 1.5))
                    .font_weight(FontWeight(app.clamped_code_font_weight()));
                if let Some(family) = app
                    .code_font_family
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    s = s.font_family(SharedString::from(family.to_string()));
                }
                s
            }),
    );

    let composer_text = signal(String::new());
    let reply_quote = signal(Option::<(String, String)>::None);
    let bubble_context_menu = signal(Option::<chat::BubbleContextMenuState>::None);
    let main_stage_size = signal((960.0_f32, 720.0_f32));
    let quick_menu_open = signal(false);
    let runtime_menu_open = signal(false);
    let chat_runtime_picker = BotRuntimePickerSignals::new();
    let inspector_open = signal(false);
    let inspector_signals = BotInspectorSignals::new();
    let create_signals = BotCreateSignals::new();
    let last_stage_key = stored(Option::<MainStageKey>::None);
    let doc_signals = BotDocEditorSignals::new();
    let new_group_selected = signal(Vec::<BotId>::new());
    let new_group_filter = signal(String::new());
    let new_group_title = signal(String::new());
    let new_group_title_focused = signal(false);
    let new_group_reply_mode = signal(BotRoomReplyMode::DefaultBot);
    let selected_idle_bots = signal(Vec::<BotId>::new());
    let avatar_clock = avatar::use_avatar_clock();

    let mut dismiss_rx = bridge.subscribe_dismiss_overlays();
    spawn(async move {
        while let Some(scope) = dismiss_rx.next().await {
            if matches!(scope, OverlayDismissScope::Main | OverlayDismissScope::All)
                && bubble_context_menu.get_untracked().is_some()
            {
                bubble_context_menu.set(None);
            }
        }
    });

    let stage_key = computed(move || snapshot.with(resolve_main_stage_key));
    let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));

    // Reset transient composer overlays when switching between Bot/Group stages,
    // and clear Create Bot wizard state after a successful creation finishes.
    effect(move || {
        let next_key = stage_key.get();
        let prev_key = last_stage_key.with(|slot| slot.replace(next_key.clone()));
        if prev_key.as_ref() != Some(&next_key) {
            if matches!(prev_key, Some(MainStageKey::CreatingBot))
                && snapshot.with_untracked(|s| s.action_error.is_none())
            {
                create_signals.reset();
            }
            if prev_key.is_some() {
                reply_quote.set(None);
                bubble_context_menu.set(None);
                quick_menu_open.set(false);
                runtime_menu_open.set(false);
                chat_runtime_picker.reset();
                inspector_signals.runtime_edit_open.set(false);
                new_group_title_focused.set(false);
            }
        }
    });

    effect(move || {
        if !inspector_open.get() {
            inspector_signals.runtime_edit_open.set(false);
        }
    });

    let toast_memo = computed(move || {
        snapshot.with(|snap| {
            snap.action_error
                .clone()
                .map(|e| (e, true))
                .or_else(|| snap.copy_notice.clone().map(|m| (m, false)))
                .or_else(|| snap.export_notice.clone().map(|m| (m, false)))
        })
    });
    let has_file_preview = computed(move || snapshot.with(|snap| snap.file_preview.is_some()));
    let has_idle_modal =
        computed(move || snapshot.with(|snap| snap.idle_review_open && !snap.idle_bots.is_empty()));

    let bridge_stage = bridge.clone();
    let bridge_inspector_rt = bridge.clone();
    let bridge_toast = bridge.clone();
    let bridge_preview = bridge.clone();
    let bridge_idle = bridge.clone();
    let bridge_bubble_menu = bridge.clone();
    let bridge_dismiss_press = bridge.clone();
    let bridge_dismiss_ctx = bridge;

    let workspace_row = view()
        .size_full()
        .flex_row()
        .bg(move || theme_memo.get().canvas_bg)
        .child(dynamic(move || {
            let b = bridge_stage.clone();
            match stage_key.get() {
                MainStageKey::CreatingBot => {
                    let b_inner = b.clone();
                    dynamic(move || {
                        let snap = snapshot.get();
                        let theme = SpaceTheme::from_snapshot(&snap);
                        if let Some(creating) = &snap.creating_bot {
                            render_creating_bot_stage(creating, snap.locale, theme, avatar_clock)
                                .into_element()
                        } else {
                            render_create_bot_studio(
                                &snap,
                                theme,
                                b_inner.clone(),
                                create_signals,
                                avatar_clock,
                                false,
                            )
                            .into_element()
                        }
                    })
                    .into_element()
                }
                MainStageKey::DirectChat(bot_id) => {
                    let b_inspector = b.clone();
                    let bid_inspector = bot_id.clone();
                    view()
                        .size_full()
                        .flex_row()
                        .child(chat::render_direct_chat_stage(
                            bot_id,
                            snapshot,
                            theme_memo,
                            b,
                            composer_text,
                            reply_quote,
                            bubble_context_menu,
                            quick_menu_open,
                            runtime_menu_open,
                            chat_runtime_picker,
                            inspector_open,
                            inspector_signals.tab,
                            avatar_clock,
                        ))
                        .child(
                            view()
                                .h_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .w(move || {
                                    if inspector_open.get() {
                                        px(328.0)
                                    } else {
                                        px(0.0)
                                    }
                                })
                                .opacity(move || {
                                    if inspector_open.get() {
                                        1.0_f32
                                    } else {
                                        0.0_f32
                                    }
                                })
                                .transition_all()
                                .duration(180.0)
                                .ease_out()
                                .child(when(
                                    move || inspector_open.get(),
                                    move || {
                                        let b_i = b_inspector.clone();
                                        let bid = bid_inspector.clone();
                                        dynamic(move || {
                                            let snap = snapshot.get();
                                            let theme = SpaceTheme::from_snapshot(&snap);
                                            if let Some(status) =
                                                snap.statuses.iter().find(|s| s.bot.id == bid)
                                            {
                                                render_bot_inspector(
                                                    &snap,
                                                    status,
                                                    theme,
                                                    b_i.clone(),
                                                    inspector_signals,
                                                    inspector_open,
                                                    avatar_clock,
                                                )
                                                .into_element()
                                            } else {
                                                view().into_element()
                                            }
                                        })
                                    },
                                )),
                        )
                        .into_element()
                }
                MainStageKey::RoomChat(room_id) => {
                    let b_inspector = b.clone();
                    let rid_inspector = room_id.clone();
                    view()
                        .size_full()
                        .flex_row()
                        .child(chat::render_room_chat_stage(
                            room_id,
                            snapshot,
                            theme_memo,
                            b,
                            composer_text,
                            reply_quote,
                            bubble_context_menu,
                            inspector_open,
                            inspector_signals.tab,
                            avatar_clock,
                        ))
                        .child(
                            view()
                                .h_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .w(move || {
                                    if inspector_open.get() {
                                        px(328.0)
                                    } else {
                                        px(0.0)
                                    }
                                })
                                .opacity(move || {
                                    if inspector_open.get() {
                                        1.0_f32
                                    } else {
                                        0.0_f32
                                    }
                                })
                                .transition_all()
                                .duration(180.0)
                                .ease_out()
                                .child(when(
                                    move || inspector_open.get(),
                                    move || {
                                        let b_i = b_inspector.clone();
                                        let rid = rid_inspector.clone();
                                        dynamic(move || {
                                            let snap = snapshot.get();
                                            let theme = SpaceTheme::from_snapshot(&snap);
                                            if let Some(room) =
                                                snap.rooms.iter().find(|r| r.id == rid)
                                            {
                                                render_room_inspector(
                                                    &snap,
                                                    room,
                                                    theme,
                                                    b_i.clone(),
                                                    inspector_signals,
                                                    inspector_open,
                                                )
                                                .into_element()
                                            } else {
                                                view().into_element()
                                            }
                                        })
                                    },
                                )),
                        )
                        .into_element()
                }
                MainStageKey::NewGroup => dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    chat::render_new_group_composer(
                        &snap,
                        theme,
                        b.clone(),
                        new_group_selected,
                        new_group_filter,
                        new_group_title,
                        new_group_title_focused,
                        new_group_reply_mode,
                    )
                    .into_element()
                })
                .into_element(),
                MainStageKey::CreateBot { has_existing_bots } => dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    render_create_bot_studio(
                        &snap,
                        theme,
                        b.clone(),
                        create_signals,
                        avatar_clock,
                        has_existing_bots,
                    )
                    .into_element()
                })
                .into_element(),
                MainStageKey::MemoryDoc => dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    if let Some(doc) = &snap.doc_editor {
                        render_doc_editor(
                            doc,
                            snap.locale,
                            theme,
                            &snap.appearance,
                            b.clone(),
                            doc_signals,
                        )
                        .into_element()
                    } else {
                        render_create_bot_studio(
                            &snap,
                            theme,
                            b.clone(),
                            create_signals,
                            avatar_clock,
                            false,
                        )
                        .into_element()
                    }
                })
                .into_element(),
                MainStageKey::FallbackCreateBot => dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    render_create_bot_studio(
                        &snap,
                        theme,
                        b.clone(),
                        create_signals,
                        avatar_clock,
                        false,
                    )
                    .into_element()
                })
                .into_element(),
            }
        }));

    let bridge_dismiss_up = bridge_dismiss_press.clone();
    view()
        .size_full()
        .relative()
        .on_layout(move |bounds: &Bounds<Points>| {
            main_stage_size.set((bounds.size.width.0, bounds.size.height.0));
        })
        .on_press_down(move |_ev: &PressEvent| {
            bridge_dismiss_press.dismiss_overlays(OverlayDismissScope::Sidebar);
        })
        .on_mouse_up(move |_ev: &MouseEvent| {
            bridge_dismiss_up.dismiss_overlays(OverlayDismissScope::Sidebar);
        })
        .on_context_menu(move |_ev: &ContextMenuEvent| {
            bridge_dismiss_ctx.dismiss_overlays(OverlayDismissScope::Sidebar);
            if bubble_context_menu.get_untracked().is_some() {
                bubble_context_menu.set(None);
            }
        })
        .style_with(move |s| {
            let weight = snapshot.with(|snap| snap.appearance.clamped_interface_font_weight());
            s.font_weight(FontWeight(weight))
        })
        .child(workspace_row)
        .child(chat::render_bubble_context_menu_overlay(
            snapshot,
            bridge_bubble_menu,
            bubble_context_menu,
            main_stage_size,
            reply_quote,
        ))
        // Floating Agent & Model popover triggered from the Right Inspector
        .child(when(
            move || inspector_open.get() && inspector_signals.runtime_edit_open.get(),
            move || {
                let b_rt = bridge_inspector_rt.clone();
                dynamic(move || {
                    let MainStageKey::DirectChat(bot_id) = stage_key.get() else {
                        return view().into_element();
                    };
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    let Some(status) = snap.statuses.iter().find(|s| s.bot.id == bot_id) else {
                        return view().into_element();
                    };
                    let effective = resolve_effective_selection(
                        snap.runtime_catalog.as_ref(),
                        snap.active_bot_runtime
                            .as_ref()
                            .or(status.bot.default_runtime.as_ref()),
                    );
                    let scope_key = format!("inspector:{}", bot_id.as_str());
                    let b_set = b_rt.clone();
                    let bid_set = bot_id.clone();
                    let b_fav = b_rt.clone();
                    let b_auth = b_rt.clone();
                    let b_ref = b_rt.clone();
                    view()
                        .absolute()
                        .inset(px(0.0))
                        .z_index(25)
                        .flex_col()
                        .items_end()
                        .justify_start()
                        .pt(px(64.0))
                        .pr(px(16.0))
                        .on_press(move || inspector_signals.runtime_edit_open.set(false))
                        .child(render_runtime_popover_card(
                            snap.runtime_catalog.as_ref(),
                            effective.as_ref(),
                            &snap.runtime_agent_icons,
                            &snap.runtime_model_icons,
                            &snap.runtime_source_icons,
                            &snap.favorite_runtime_models,
                            &scope_key,
                            snap.locale,
                            theme,
                            inspector_signals.runtime_picker,
                            move |selection| {
                                b_set.send(BotSpaceCommand::SetBotRuntime {
                                    bot_id: bid_set.clone(),
                                    selection,
                                });
                            },
                            move |agent_id, auth_source, model_key| {
                                b_fav.send(BotSpaceCommand::ToggleRuntimeModelFavorite {
                                    agent_id,
                                    auth_source,
                                    model_key,
                                });
                            },
                            move |agent_id| {
                                inspector_signals.runtime_edit_open.set(false);
                                b_auth.send(BotSpaceCommand::OpenAgentAuthManagement(agent_id));
                            },
                            move || {
                                b_ref.send(BotSpaceCommand::RefreshRuntimeCatalog);
                            },
                            move || {
                                inspector_signals.runtime_edit_open.set(false);
                            },
                        ))
                        .into_element()
                })
            },
        ))
        // Floating toast banner for errors / copy / export notices
        .child(when(
            move || toast_memo.get().is_some(),
            move || {
                let b_clear = bridge_toast.clone();
                dynamic(move || {
                    let Some((msg, is_err)) = toast_memo.get() else {
                        return view().into_element();
                    };
                    let theme = theme_memo.get();
                    let b_btn = b_clear.clone();
                    view()
                        .absolute()
                        .top(px(14.0))
                        .right(px(18.0))
                        .z_index(10)
                        .max_w(px(360.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(12.0))
                        .bg(if is_err {
                            with_alpha(theme.danger, 0.94)
                        } else {
                            theme.surface_elevated
                        })
                        .shadow_lg()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(msg)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_err { theme.danger_fg } else { theme.fg }),
                        )
                        .child(icon_btn(
                            icons::x_mark(),
                            22.0,
                            12.0,
                            if is_err {
                                theme.danger_fg
                            } else {
                                theme.fg_muted
                            },
                            theme.surface_hover,
                            None,
                            move || b_btn.send(BotSpaceCommand::ClearNotice),
                        ))
                        .into_element()
                })
            },
        ))
        // Workspace file preview modal
        .child(when(
            move || has_file_preview.get(),
            move || {
                let b_prev = bridge_preview.clone();
                dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    if let Some(preview) = &snap.file_preview {
                        render_file_preview_modal(
                            preview,
                            snap.locale,
                            theme,
                            &snap.appearance,
                            b_prev.clone(),
                        )
                        .into_element()
                    } else {
                        view().into_element()
                    }
                })
            },
        ))
        // Idle Bots cleanup review modal (triggered from BotSidebarRoot)
        .child(when(
            move || has_idle_modal.get(),
            move || {
                let b_idle = bridge_idle.clone();
                dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    if snap.idle_review_open && !snap.idle_bots.is_empty() {
                        render_idle_cleanup_modal(&snap, theme, b_idle.clone(), selected_idle_bots)
                            .into_element()
                    } else {
                        view().into_element()
                    }
                })
            },
        ))
}
