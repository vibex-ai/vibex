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
use vibex_core::BotId;

pub use crate::bridge::{
    BotCreatingSnapshot, BotDocEditorSnapshot, BotDocTarget, BotFilePreviewSnapshot,
    BotIdleCandidate, BotProjectChoice, BotRoomStreamingReply, BotRoutinePreset, BotSpaceBridge,
    BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, BotSpaceThemePalette, BotSpaceViewTarget,
    BotWorkspaceFileItem, ThemeRgba,
};

use crate::{
    controls::icon_btn,
    inspector::{BotInspectorSignals, render_bot_inspector, render_room_inspector},
    runtime_picker::BotRuntimePickerSignals,
    studio::{
        BotCreateSignals, BotDocEditorSignals, render_create_bot_studio, render_creating_bot_stage,
        render_doc_editor, render_file_preview_modal, render_idle_cleanup_modal,
    },
    theme::{SpaceTheme, with_alpha},
};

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
    let search_query = signal(String::new());
    let filter_tab = signal(0usize);
    let avatar_clock = avatar::use_avatar_clock();
    let bridge_render = bridge.clone();

    view().size_full().child(dynamic(move || {
        let snap = snapshot.get();
        let theme = SpaceTheme::from_snapshot(&snap);
        sidebar::render_sidebar(
            &snap,
            theme,
            bridge_render.clone(),
            search_query,
            filter_tab,
            avatar_clock,
        )
    }))
}

fn target_scope_key(target: &BotSpaceViewTarget) -> String {
    match target {
        BotSpaceViewTarget::Bot(id) => format!("bot:{}", id.as_str()),
        BotSpaceViewTarget::Room(id) => format!("room:{id}"),
        BotSpaceViewTarget::NewGroup => "new-group".to_string(),
        BotSpaceViewTarget::CreateBot => "create-bot".to_string(),
        BotSpaceViewTarget::MemoryDoc => "memory-doc".to_string(),
        BotSpaceViewTarget::None => "none".to_string(),
    }
}

/// Embedded Native Shell main workspace root mounted inside the desktop's
/// center stage when `Bots` tab is active (no duplicate left sidebar).
#[component]
pub fn BotMainRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();

    let composer_text = signal(String::new());
    let reply_quote = signal(Option::<(String, String)>::None);
    let quick_menu_open = signal(false);
    let runtime_menu_open = signal(false);
    let chat_runtime_picker = BotRuntimePickerSignals::new();
    let last_target_key = signal(String::new());
    let inspector_open = signal(false);
    let inspector_signals = BotInspectorSignals::new();
    let create_signals = BotCreateSignals::new();
    let was_creating_bot = stored(false);
    let doc_signals = BotDocEditorSignals::new();
    let new_group_selected = signal(Vec::<BotId>::new());
    let new_group_filter = signal(String::new());
    let new_group_title = signal(String::new());
    let selected_idle_bots = signal(Vec::<BotId>::new());
    let avatar_clock = avatar::use_avatar_clock();

    let bridge_render = bridge.clone();

    view().size_full().relative().child(dynamic(move || {
        let snap = snapshot.get();
        let theme = SpaceTheme::from_snapshot(&snap);
        let b = bridge_render.clone();

        // Reset transient composer overlays when switching Bot or Group conversations.
        let scope_key = target_scope_key(&snap.target);
        if last_target_key.with_untracked(|k| k != &scope_key) {
            last_target_key.set(scope_key);
            reply_quote.set(None);
            quick_menu_open.set(false);
            runtime_menu_open.set(false);
            chat_runtime_picker.reset();
        }

        // Main center + optional right inspector (sidebar lives in the desktop left sidebar).
        // The inspector is mounted inside a reactive `when(...)` rather than reading
        // `inspector_open.get()` in this outer `dynamic`, so toggling the inspector
        // keeps the chat stage mounted and lets the floating Bot avatar + name pill
        // animate smoothly in and out.
        let mut workspace_row = view().size_full().flex_row().bg(theme.canvas_bg);
        let has_existing_bots = !snap.statuses.is_empty() || !snap.rooms.is_empty();

        if let Some(creating) = &snap.creating_bot {
            was_creating_bot.with(|flag| *flag = true);
            workspace_row = workspace_row.child(render_creating_bot_stage(
                creating,
                snap.locale,
                theme,
                avatar_clock,
            ));
        } else {
            let finished_creating = was_creating_bot.with(|flag| {
                let prev = *flag;
                *flag = false;
                prev
            });
            if finished_creating && snap.action_error.is_none() {
                create_signals.reset();
            }

            match &snap.target {
                BotSpaceViewTarget::Bot(bot_id) => {
                    if let Some(status) = snap.statuses.iter().find(|s| &s.bot.id == bot_id) {
                        let snap_for_inspector = snap.clone();
                        let status_for_inspector = status.clone();
                        let b_for_inspector = b.clone();
                        workspace_row = workspace_row
                            .child(chat::render_direct_chat(
                                &snap,
                                status,
                                theme,
                                b.clone(),
                                composer_text,
                                reply_quote,
                                quick_menu_open,
                                runtime_menu_open,
                                chat_runtime_picker,
                                inspector_open,
                                inspector_signals.tab,
                                avatar_clock,
                            ))
                            .child(when(
                                move || inspector_open.get(),
                                move || {
                                    render_bot_inspector(
                                        &snap_for_inspector,
                                        &status_for_inspector,
                                        theme,
                                        b_for_inspector.clone(),
                                        inspector_signals,
                                        inspector_open,
                                        avatar_clock,
                                    )
                                },
                            ));
                    } else {
                        workspace_row = workspace_row.child(render_create_bot_studio(
                            &snap,
                            theme,
                            b.clone(),
                            create_signals,
                            avatar_clock,
                            false,
                        ));
                    }
                }
                BotSpaceViewTarget::Room(room_id) => {
                    if let Some(room) = snap.rooms.iter().find(|r| &r.id == room_id) {
                        let snap_for_inspector = snap.clone();
                        let room_for_inspector = room.clone();
                        let b_for_inspector = b.clone();
                        workspace_row = workspace_row
                            .child(chat::render_room_chat(
                                &snap,
                                room,
                                theme,
                                b.clone(),
                                composer_text,
                                reply_quote,
                                inspector_open,
                                inspector_signals.tab,
                            ))
                            .child(when(
                                move || inspector_open.get(),
                                move || {
                                    render_room_inspector(
                                        &snap_for_inspector,
                                        &room_for_inspector,
                                        theme,
                                        b_for_inspector.clone(),
                                        inspector_signals,
                                        inspector_open,
                                    )
                                },
                            ));
                    } else {
                        workspace_row = workspace_row.child(render_create_bot_studio(
                            &snap,
                            theme,
                            b.clone(),
                            create_signals,
                            avatar_clock,
                            false,
                        ));
                    }
                }
                BotSpaceViewTarget::NewGroup => {
                    workspace_row = workspace_row.child(chat::render_new_group_composer(
                        &snap,
                        theme,
                        b.clone(),
                        new_group_selected,
                        new_group_filter,
                        new_group_title,
                    ));
                }
                BotSpaceViewTarget::CreateBot => {
                    workspace_row = workspace_row.child(render_create_bot_studio(
                        &snap,
                        theme,
                        b.clone(),
                        create_signals,
                        avatar_clock,
                        has_existing_bots,
                    ));
                }
                BotSpaceViewTarget::MemoryDoc => {
                    if let Some(doc) = &snap.doc_editor {
                        workspace_row = workspace_row.child(render_doc_editor(
                            doc,
                            snap.locale,
                            theme,
                            b.clone(),
                            doc_signals,
                        ));
                    } else {
                        workspace_row = workspace_row.child(render_create_bot_studio(
                            &snap,
                            theme,
                            b.clone(),
                            create_signals,
                            avatar_clock,
                            false,
                        ));
                    }
                }
                BotSpaceViewTarget::None => {
                    workspace_row = workspace_row.child(render_create_bot_studio(
                        &snap,
                        theme,
                        b.clone(),
                        create_signals,
                        avatar_clock,
                        false,
                    ));
                }
            }
        }

        let mut root = view().size_full().relative().child(workspace_row);

        // Floating toast banner for errors / copy / export notices
        let toast_msg: Option<(String, bool)> = snap
            .action_error
            .clone()
            .map(|e| (e, true))
            .or_else(|| snap.copy_notice.clone().map(|m| (m, false)))
            .or_else(|| snap.export_notice.clone().map(|m| (m, false)));

        if let Some((msg, is_err)) = toast_msg {
            let b_clear = b.clone();
            root = root.child(
                view()
                    .absolute()
                    .top(px(14.0))
                    .right(px(18.0))
                    .max_w(px(360.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(12.0))
                    .bg(if is_err {
                        with_alpha(theme.danger, 0.94)
                    } else {
                        theme.surface_elevated
                    })
                    .border_1()
                    .border_color(if is_err { theme.danger } else { theme.border })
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
                        move || b_clear.send(BotSpaceCommand::ClearNotice),
                    )),
            );
        }

        // Workspace file preview modal
        if let Some(preview) = &snap.file_preview {
            root = root.child(render_file_preview_modal(
                preview,
                snap.locale,
                theme,
                b.clone(),
            ));
        }

        // Idle Bots cleanup review modal (triggered from BotSidebarRoot)
        if snap.idle_review_open && !snap.idle_bots.is_empty() {
            root = root.child(render_idle_cleanup_modal(
                &snap,
                theme,
                b.clone(),
                selected_idle_bots,
            ));
        }

        root
    }))
}
