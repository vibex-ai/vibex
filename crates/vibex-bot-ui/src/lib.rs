//! Native Shell (`nsh`) Bot Space UI crate for the Vibex desktop application.
//!
//! Embedded directly inside `apps/desktop` via `nsh_platform_gpui::AppView`
//! using a typed bidirectional [`BotSpaceBridge`].

pub mod avatar;
pub mod bridge;
pub mod carousel;
pub mod chat;
pub mod controls;
pub mod icons;
pub mod inspector;
pub mod sidebar;
pub mod studio;
pub mod theme;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use vibex_core::BotId;

pub use crate::bridge::{
    BotDocEditorSnapshot, BotDocTarget, BotFilePreviewSnapshot, BotIdleCandidate, BotProjectChoice,
    BotRoutinePreset, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    BotSpaceThemePalette, BotSpaceViewTarget, BotWorkspaceFileItem, ThemeRgba,
};

use crate::{
    controls::{gradient_button, icon_btn},
    inspector::{BotInspectorSignals, render_bot_inspector, render_room_inspector},
    studio::{
        BotCreateSignals, BotDocEditorSignals, render_create_bot_studio, render_doc_editor,
        render_file_preview_modal, render_idle_cleanup_modal,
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
    let bridge_render = bridge.clone();

    view().size_full().child(dynamic(move || {
        let snap = snapshot.get();
        let theme = SpaceTheme::from_snapshot(&snap);
        sidebar::render_sidebar(&snap, theme, bridge_render.clone(), search_query)
    }))
}

/// Embedded Native Shell main workspace root mounted inside the desktop's
/// center stage when `Bots` tab is active (no duplicate left sidebar).
#[component]
pub fn BotMainRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();

    let composer_text = signal(String::new());
    let inspector_open = signal(true);
    let inspector_signals = BotInspectorSignals::new();
    let create_signals = BotCreateSignals::new();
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
        let show_inspector = inspector_open.get();

        // Main center + optional right inspector (sidebar lives in the desktop left sidebar)
        let mut workspace_row = view().size_full().flex_row().bg(theme.canvas_bg);

        match &snap.target {
            BotSpaceViewTarget::Bot(bot_id) => {
                if let Some(status) = snap.statuses.iter().find(|s| &s.bot.id == bot_id) {
                    workspace_row = workspace_row.child(chat::render_direct_chat(
                        &snap,
                        status,
                        theme,
                        b.clone(),
                        composer_text,
                        inspector_open,
                        inspector_signals.tab,
                        avatar_clock,
                    ));
                    if show_inspector {
                        workspace_row = workspace_row.child(render_bot_inspector(
                            &snap,
                            status,
                            theme,
                            b.clone(),
                            inspector_signals,
                            avatar_clock,
                        ));
                    }
                } else {
                    workspace_row =
                        workspace_row.child(render_empty_center(&snap, theme, b.clone()));
                }
            }
            BotSpaceViewTarget::Room(room_id) => {
                if let Some(room) = snap.rooms.iter().find(|r| &r.id == room_id) {
                    workspace_row = workspace_row.child(chat::render_room_chat(
                        &snap,
                        room,
                        theme,
                        b.clone(),
                        composer_text,
                        inspector_open,
                    ));
                    if show_inspector {
                        workspace_row = workspace_row.child(render_room_inspector(
                            &snap,
                            room,
                            theme,
                            b.clone(),
                            inspector_signals,
                        ));
                    }
                } else {
                    workspace_row =
                        workspace_row.child(render_empty_center(&snap, theme, b.clone()));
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
                    workspace_row =
                        workspace_row.child(render_empty_center(&snap, theme, b.clone()));
                }
            }
            BotSpaceViewTarget::None => {
                workspace_row = workspace_row.child(render_empty_center(&snap, theme, b.clone()));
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

fn render_empty_center(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let b_create = bridge.clone();

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .items_center()
        .justify_center()
        .p(px(32.0))
        .gap(px(14.0))
        .child(
            view()
                .size(px(68.0))
                .rounded_full()
                .bg_linear_to_br()
                .gradient_from(theme.primary)
                .gradient_to(theme.primary_hover)
                .shadow_md()
                .items_center()
                .justify_center()
                .child(
                    svg(icons::sparkles())
                        .size(px(30.0))
                        .text_color(theme.primary_fg),
                ),
        )
        .child(
            text(locale.tr(
                "Welcome to Vibex Bots",
                "欢迎来到 Vibex Bots",
                "歡迎來到 Vibex Bots",
            ))
            .text_size(px(21.0))
            .font_weight(FontWeight::BOLD)
            .text_color(theme.fg),
        )
        .child(
            text(locale.tr(
                "Persistent specialist AI teammates with memory, routines, and group collaboration.",
                "拥有长期记忆、例行任务与多 Bot 群聊协作能力的专属 AI 队友。",
                "擁有長期記憶、例行任務與多 Bot 群聊協作能力的專屬 AI 隊友。",
            ))
            .text_size(px(13.5))
            .text_color(theme.fg_muted),
        )
        .child(
            view().pt(px(6.0)).child(gradient_button(
                locale.tr("Create your first Bot", "创建第一个 Bot", "建立第一個 Bot"),
                Some(icons::plus()),
                theme.primary,
                theme.primary_hover,
                theme.primary_fg,
                false,
                move || b_create.send(BotSpaceCommand::OpenCreateBot),
            )),
        )
}
