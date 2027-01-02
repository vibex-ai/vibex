//! Native Shell (`nsh`) Bot Space UI crate for the Vibex desktop application.
//!
//! Embedded directly inside `apps/desktop` via `nsh_platform_gpui::AppView`
//! using a typed bidirectional [`BotSpaceBridge`].

pub mod animated_icon;
pub mod avatar;
pub mod bridge;
pub mod carousel;
pub mod chat;
pub mod cloud_assistant;
pub mod colleague_link;
pub mod color_picker;
pub mod composer_extras;
pub mod controls;
pub mod forms;
pub mod i18n;
pub mod icons;
pub mod inline_token;
pub mod inspector;
pub mod live_pill;
pub mod reply_cards;
pub mod runtime_picker;
pub mod sidebar;
pub mod studio;
pub mod theme;

use std::{collections::HashMap, sync::Arc};

use futures_util::StreamExt as _;
use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{BotId, BotRoomReplyMode};

pub use crate::bridge::{
    BOT_HTML_CANVAS_COMPONENT, BotBrandIcon, BotComposerQueueItem, BotCreateRemoteGrantDraft,
    BotCreatingSnapshot, BotDeviceAttentionState, BotDeviceStageCapabilities, BotDocEditorSnapshot,
    BotDocTarget, BotFavoriteRuntimeModel, BotFilePreviewSnapshot, BotIdleCandidate,
    BotLiveDeviceControl, BotMentionSessionChoice, BotPredictedInput, BotProjectChoice,
    BotRoomStreamingReply, BotRoutinePreset, BotRuntimeHealthTone, BotRuntimeSectionSnapshot,
    BotSidebarGroup, BotSidebarMultiInstanceMode, BotSidebarSort, BotSpaceAppearance,
    BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, BotSpaceThemePalette,
    BotSpaceViewTarget, BotStageModality, BotTopicSort, BotUiSurfaceInlineState,
    BotUiSurfaceSnapshotState, BotWorkspaceChoice, BotWorkspaceFileItem,
    DEFAULT_BOT_INSPECTOR_WIDTH, MAX_BOT_INSPECTOR_WIDTH, MIN_BOT_CHAT_PANE_WIDTH,
    MIN_BOT_INSPECTOR_WIDTH, OverlayDismissScope, PrefillComposerRequest, RevealInspectorRequest,
    RevealInspectorTarget, SharedMap, SharedVec, SidebarHoverPreview, SidebarHoverTarget,
    ThemeRgba, clamp_bot_inspector_width,
};
pub use crate::live_pill::{
    BotLiveDockEdge, BotLivePillBridge, BotLivePillCommand, BotLivePillRoot, BotLivePillSnapshot,
    BotLivePillTranscriptLine, PILL_COLLAPSED_HEIGHT_PX, PILL_COLLAPSED_WIDTH_PX,
    PILL_DOCK_SIDE_HEIGHT_PX, PILL_DOCK_SIDE_WIDTH_PX, PILL_DOCK_TOP_HEIGHT_PX,
    PILL_DOCK_TOP_WIDTH_PX, PILL_DRAG_THRESHOLD_PX, PILL_EDGE_SNAP_THRESHOLD_PX,
    PILL_EXPANDED_HEIGHT_PX, PILL_EXPANDED_WIDTH_PX, PILL_HOVER_HEIGHT_PX, PILL_HOVER_WIDTH_PX,
    PILL_MASCOT_DRAG_HEIGHT_PX, PILL_MASCOT_DRAG_WIDTH_PX, PILL_MASCOT_TOP_PAD_PX,
    PILL_MAX_FLOATING_SUBTITLES, PILL_SIDE_HOVER_INNER_WIDTH_PX, PILL_SIDE_HOVER_INSET_PX,
    PILL_SUBTITLE_COLLAPSED_HEIGHT_PX, PILL_SUBTITLE_HOVER_HEIGHT_PX, compute_mascot_drag_rect,
    compute_pill_active_region, compute_pill_active_region_in, format_subtitle_excerpt,
    is_in_pill_drag_zone, recent_floating_subtitles, resolve_dock_edge_snap,
};

use crate::{
    controls::icon_btn,
    inspector::{
        BotInspectorRoute, BotInspectorSignals, render_bot_inspector, render_room_inspector,
    },
    runtime_picker::{
        BotRuntimePickerSignals, RuntimePickerViewInput, render_reactive_runtime_popover_card,
        resolve_effective_selection,
    },
    sidebar::BotSidebarSignals,
    studio::{
        BotCreateSignals, BotDocEditorSignals, render_create_bot_studio, render_creating_bot_stage,
        render_doc_editor, render_idle_cleanup_modal, render_inspector_file_preview,
    },
    theme::{SpaceTheme, with_alpha},
};

/// Returns whether animations should be reduced, combining the host OS
/// preference with Vibex's in-app `appearance.reduced_motion` setting.
pub(crate) fn effective_reduce_motion() -> bool {
    reduce_motion()
        || engine_context::<Arc<BotSpaceBridge>>().is_some_and(|bridge| bridge.reduced_motion())
}

fn use_bridge_snapshot() -> (Arc<BotSpaceBridge>, Signal<Arc<BotSpaceSnapshot>>) {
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
    let bridge_dismiss_hover = bridge.clone();
    spawn(async move {
        while let Some(scope) = dismiss_rx.next().await {
            if matches!(
                scope,
                OverlayDismissScope::Sidebar | OverlayDismissScope::All
            ) {
                sidebar_signals.close_menus();
                sidebar_signals.clear_renames();
                bridge_dismiss_hover.set_sidebar_hover_preview(None);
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
        .child(sidebar::render_sidebar_root(
            snapshot,
            bridge_render,
            sidebar_signals,
            avatar_clock,
        ))
        .child(sidebar::render_sidebar_overlays(
            snapshot,
            bridge_overlays,
            sidebar_signals,
        ))
}

/// Input snapshot evaluated by the 4-tier global `Esc` unwind chain inside
/// [`BotMainRoot`]. Strictly respects higher-priority modals and composer
/// popovers, and never cancels an active streaming Bot generation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotSpaceEscapeState {
    pub has_idle_modal: bool,
    pub has_chat_composer_overlay: bool,
    pub has_floating_overlay: bool,
    pub has_doc_editor: bool,
    pub has_file_preview: bool,
    pub inspector_open: bool,
    pub inspector_route: BotInspectorRoute,
    pub room_settings_open: bool,
}

/// Deterministic action chosen by [`resolve_bot_space_escape_action`]:
/// 1. `CloseFloatingOverlay`
/// 2. `CloseDocEditor` / `CloseFilePreview` / `ExitSettingsSubpage` / `ExitItemDetail`
/// 3. `ExitSettingsRoot` (or `ExitRoomSettings`)
/// 4. `CloseInspector`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotSpaceEscapeAction {
    CloseFloatingOverlay,
    CloseDocEditor,
    CloseFilePreview,
    ExitSettingsSubpage,
    ExitItemDetail,
    ExitSettingsRoot,
    CloseInspector,
}

/// Evaluates the 4-tier global `Esc` priority chain for `BotMainRoot`.
pub fn resolve_bot_space_escape_action(
    state: &BotSpaceEscapeState,
) -> Option<BotSpaceEscapeAction> {
    if state.has_idle_modal || state.has_chat_composer_overlay {
        return None;
    }
    // Tier 1: floating overlays, menus, pickers, inline editors
    if state.has_floating_overlay {
        return Some(BotSpaceEscapeAction::CloseFloatingOverlay);
    }
    if !state.inspector_open {
        return None;
    }
    // Tier 2: subpages & inspector document/file overlays
    if state.has_doc_editor {
        return Some(BotSpaceEscapeAction::CloseDocEditor);
    }
    if state.has_file_preview {
        return Some(BotSpaceEscapeAction::CloseFilePreview);
    }
    match state.inspector_route {
        BotInspectorRoute::SettingsSubpage(_) => {
            return Some(BotSpaceEscapeAction::ExitSettingsSubpage);
        }
        BotInspectorRoute::ItemDetail(_) => {
            return Some(BotSpaceEscapeAction::ExitItemDetail);
        }
        BotInspectorRoute::SettingsRoot => {
            // Tier 3: settings root -> WorkTabs
            return Some(BotSpaceEscapeAction::ExitSettingsRoot);
        }
        BotInspectorRoute::WorkTabs => {}
    }
    if state.room_settings_open {
        return Some(BotSpaceEscapeAction::ExitSettingsRoot);
    }
    // Tier 4: collapse Right Inspector drawer
    Some(BotSpaceEscapeAction::CloseInspector)
}

#[derive(Clone, PartialEq, Eq)]
enum MainStageKey {
    CreatingBot,
    DirectChat(BotId),
    RoomChat(String),
    PeerBotChat { instance_id: String, bot_id: BotId },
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
        BotSpaceViewTarget::PeerBot {
            instance_id,
            bot_id,
        } => MainStageKey::PeerBotChat {
            instance_id: instance_id.clone(),
            bot_id: bot_id.clone(),
        },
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

fn resolve_active_draft_scope_key(snap: &BotSpaceSnapshot) -> Option<String> {
    if snap.creating_bot.is_some() {
        return None;
    }
    match &snap.target {
        BotSpaceViewTarget::Bot(bot_id) if snap.statuses.iter().any(|s| &s.bot.id == bot_id) => {
            Some(snap.direct_scope_key_for(bot_id))
        }
        BotSpaceViewTarget::Room(room_id) if snap.rooms.iter().any(|r| &r.id == room_id) => {
            Some(BotSpaceSnapshot::room_scope_key(room_id))
        }
        _ => None,
    }
}

/// Embedded Native Shell main workspace root mounted inside the desktop's
/// center stage when `Bots` tab is active (no duplicate left sidebar).
#[component]
pub fn BotMainRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot();

    #[derive(Clone, PartialEq)]
    struct CodeTypographyMemo {
        inline_code_px: f32,
        code_block_px: f32,
        code_font_weight: u16,
        code_font_family: Option<SharedString>,
        inline_code_highlight_enabled: bool,
        inline_code_fg: Hsla,
        inline_code_bg: Hsla,
    }

    let code_typography_memo = computed(move || {
        snapshot.with(|snap| {
            let app = &snap.appearance;
            let theme = SpaceTheme::from_snapshot(snap);
            CodeTypographyMemo {
                inline_code_px: app.markdown_inline_code_px(),
                code_block_px: app.code_font_base_px(),
                code_font_weight: app.clamped_code_font_weight(),
                code_font_family: app
                    .code_font_family
                    .as_deref()
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                    .map(|f| SharedString::from(f.to_string())),
                inline_code_highlight_enabled: app.inline_code_highlight_enabled,
                inline_code_fg: theme.inline_code_fg,
                inline_code_bg: theme.inline_code_bg,
            }
        })
    });

    provide_context(reply_cards::BotReplyCardStore::new());

    // Tune Markdown bubble rhythm (matching user-bubble 20.5px line height and
    // comfortable paragraph/list spacing) and propagate user code typography
    // into all inline code spans and fenced code blocks rendered by `text_view`.
    // Reading through `code_typography_memo` prevents unrelated background
    // conversation snapshot ticks from invalidating and rebuilding every
    // mounted `TextView` block.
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
                let typo = code_typography_memo.get();
                let mut s = s
                    .text_size(px(typo.inline_code_px))
                    .font_weight(FontWeight(typo.code_font_weight));
                if let Some(family) = typo.code_font_family {
                    s = s.font_family(family);
                }
                if typo.inline_code_highlight_enabled {
                    s = s
                        .text_color(typo.inline_code_fg)
                        .bg(typo.inline_code_bg)
                        .rounded(px(4.0))
                        .px(px(4.0))
                        .py(px(0.5));
                }
                s
            })
            .part(nsh_base::TextViewPart::CodeBlockCode, move |s| {
                let typo = code_typography_memo.get();
                let mut s = s
                    .text_size(px(typo.code_block_px))
                    .line_height(px(typo.code_block_px * 1.5))
                    .font_weight(FontWeight(typo.code_font_weight));
                if let Some(family) = typo.code_font_family {
                    s = s.font_family(family);
                }
                s
            }),
    );

    let initial_draft_scope = snapshot.with_untracked(|s| resolve_active_draft_scope_key(s));
    let initial_composer_text = initial_draft_scope
        .as_deref()
        .map(|scope| snapshot.with_untracked(|s| s.composer_draft_for(scope).to_string()))
        .unwrap_or_default();
    let initial_draft_cache: HashMap<String, String> =
        snapshot.with_untracked(|s| s.composer_drafts.clone());
    let composer_text = signal(initial_composer_text);
    let active_draft_scope = stored(initial_draft_scope);
    let draft_cache = stored(initial_draft_cache);
    let reply_quote = signal(Option::<(String, String)>::None);
    let bubble_context_menu = signal(Option::<chat::BubbleContextMenuState>::None);
    let main_stage_size = signal((960.0_f32, 720.0_f32));
    let quick_menu_open = signal(false);
    let runtime_menu_open = signal(false);
    let history_menu_open = signal(false);
    let renaming_topic = signal(false);
    let chat_runtime_picker = BotRuntimePickerSignals::new();
    let inspector_open = signal(false);
    let initial_inspector_width = snapshot.with_untracked(|s| {
        clamp_bot_inspector_width(
            s.inspector_width.unwrap_or(DEFAULT_BOT_INSPECTOR_WIDTH),
            0.0,
        )
    });
    let inspector_width = signal(initial_inspector_width);
    let inspector_resizing = signal(false);
    let inspector_signals = BotInspectorSignals::new();
    let create_signals = BotCreateSignals::new();
    let last_stage_key = stored(Option::<MainStageKey>::None);
    let doc_signals = BotDocEditorSignals::new();
    let new_group_selected = signal(Vec::<BotId>::new());
    let new_group_remote_refs = signal(Vec::<vibex_core::QualifiedBotRef>::new());
    let new_group_filter = signal(String::new());
    let new_group_title = signal(String::new());
    let new_group_title_focused = signal(false);
    let new_group_reply_mode = signal(BotRoomReplyMode::DefaultBot);
    let new_group_linked_expanded = signal(false);
    let selected_idle_bots = signal(Vec::<BotId>::new());
    let colleague_dialog_signals = colleague_link::ColleagueLinkDialogSignals::new();
    let cloud_dialog_signals = cloud_assistant::CloudAssistantDialogSignals::new();
    let peer_direct_draft = signal(String::new());
    let avatar_clock = avatar::use_avatar_clock();

    let mut dismiss_rx = bridge.subscribe_dismiss_overlays();
    spawn(async move {
        while let Some(scope) = dismiss_rx.next().await {
            if matches!(scope, OverlayDismissScope::Main | OverlayDismissScope::All) {
                if bubble_context_menu.get_untracked().is_some() {
                    bubble_context_menu.set(None);
                }
                if history_menu_open.get_untracked() {
                    history_menu_open.set(false);
                }
                if renaming_topic.get_untracked() {
                    renaming_topic.set(false);
                }
            }
        }
    });

    let pending_reveal = signal(Option::<RevealInspectorRequest>::None);
    let mut reveal_rx = bridge.subscribe_reveal_inspector();
    spawn(async move {
        while let Some(req) = reveal_rx.next().await {
            pending_reveal.set(Some(req));
        }
    });

    let stage_key = computed(move || snapshot.with(|s| resolve_main_stage_key(s)));
    let draft_scope_key = computed(move || snapshot.with(|s| resolve_active_draft_scope_key(s)));
    let theme_memo = computed(move || snapshot.with(|s| SpaceTheme::from_snapshot(s)));

    // Keep Right Inspector's narrow-width signal (`< 300px`) synced with live width.
    effect(move || {
        inspector_signals.panel_width.set(inspector_width.get());
    });

    // Sync persisted inspector width from host snapshots when not actively dragging.
    effect(move || {
        let persisted = snapshot.with(|s| s.inspector_width);
        if !inspector_resizing.get_untracked()
            && let Some(width) = persisted
        {
            let clamped = clamp_bot_inspector_width(width, 0.0);
            if (inspector_width.get_untracked() - clamped).abs() >= 0.5 {
                inspector_width.set(clamped);
            }
        }
    });

    // Reset transient composer overlays, swap per-(bot_id, session_id) / room
    // drafts, and clear stale bubble selection when switching stages or parallel
    // direct topics; also clear Create Bot wizard state after creation finishes.
    let bridge_stage_switch = bridge.clone();
    effect(move || {
        let next_key = stage_key.get();
        let next_scope = draft_scope_key.get();
        let prev_key = last_stage_key.with(|slot| slot.replace(next_key.clone()));
        let stage_changed = prev_key.as_ref() != Some(&next_key);
        let prev_scope = active_draft_scope.with(|slot| slot.clone());
        let scope_changed = prev_scope != next_scope;

        if stage_changed
            && matches!(prev_key, Some(MainStageKey::CreatingBot))
            && snapshot.with_untracked(|s| s.action_error.is_none())
        {
            create_signals.reset();
        }

        if prev_key.is_some() && (stage_changed || scope_changed) {
            bridge_stage_switch.clear_active_bubble_selection();

            if scope_changed {
                let current_text = composer_text.get_untracked();
                let next_existing = next_scope
                    .as_deref()
                    .map(|scope| {
                        draft_cache.with(|cache| {
                            cache.get(scope).cloned().unwrap_or_else(|| {
                                snapshot.with_untracked(|s| s.composer_draft_for(scope).to_string())
                            })
                        })
                    })
                    .unwrap_or_default();
                let migrating_initial_session = prev_scope
                    .as_deref()
                    .zip(next_scope.as_deref())
                    .is_some_and(|(prev, next)| {
                        !prev.contains(":session:")
                            && next.starts_with(prev)
                            && next[prev.len()..].starts_with(":session:")
                    });

                if migrating_initial_session && !current_text.is_empty() && next_existing.is_empty()
                {
                    if let Some(prev_scope_key) = prev_scope {
                        draft_cache.with(|cache| {
                            cache.insert(prev_scope_key.clone(), String::new());
                        });
                        bridge_stage_switch.update_latest_composer_draft(&prev_scope_key, "");
                        bridge_stage_switch.send(BotSpaceCommand::SetComposerDraft {
                            scope_key: prev_scope_key,
                            text: String::new(),
                        });
                    }
                    active_draft_scope.with(|slot| *slot = next_scope.clone());
                    if let Some(next_scope_key) = next_scope {
                        draft_cache.with(|cache| {
                            cache.insert(next_scope_key.clone(), current_text.clone());
                        });
                        bridge_stage_switch
                            .update_latest_composer_draft(&next_scope_key, &current_text);
                        bridge_stage_switch.send(BotSpaceCommand::SetComposerDraft {
                            scope_key: next_scope_key,
                            text: current_text,
                        });
                    }
                } else {
                    if let Some(prev_scope_key) = prev_scope {
                        let changed = draft_cache.with(|cache| {
                            let prev_saved =
                                cache.get(&prev_scope_key).map(String::as_str).unwrap_or("");
                            if prev_saved == current_text {
                                false
                            } else {
                                // Keep an explicit empty entry when cleared so a
                                // stale host snapshot cannot resurrect the old draft.
                                cache.insert(prev_scope_key.clone(), current_text.clone());
                                true
                            }
                        });
                        if changed {
                            bridge_stage_switch
                                .update_latest_composer_draft(&prev_scope_key, &current_text);
                            bridge_stage_switch.send(BotSpaceCommand::SetComposerDraft {
                                scope_key: prev_scope_key,
                                text: current_text,
                            });
                        }
                    }
                    active_draft_scope.with(|slot| *slot = next_scope.clone());
                    if composer_text.get_untracked() != next_existing {
                        composer_text.set(next_existing);
                    }
                }
            }

            reply_quote.set(None);
            bubble_context_menu.set(None);
            quick_menu_open.set(false);
            runtime_menu_open.set(false);
            history_menu_open.set(false);
            renaming_topic.set(false);
            chat_runtime_picker.reset();
            if stage_changed {
                inspector_signals.reset_transient_overlays();
                inspector_signals.route.set(BotInspectorRoute::WorkTabs);
                inspector_resizing.set(false);
                new_group_title_focused.set(false);
                new_group_linked_expanded.set(false);
                peer_direct_draft.set(String::new());
                if matches!(next_key, MainStageKey::PeerBotChat { .. }) {
                    inspector_open.set(false);
                }
            }
        }
    });

    // Apply pending cross-panel reveal requests once the target Bot stage is active.
    let bridge_reveal = bridge.clone();
    effect(move || {
        let Some(req) = pending_reveal.get() else {
            return;
        };
        if let MainStageKey::DirectChat(active_bot_id) = stage_key.get()
            && active_bot_id == req.bot_id
        {
            pending_reveal.set(None);
            inspector_signals.reset_transient_overlays();
            let (has_doc, has_preview) = snapshot
                .with_untracked(|snap| (snap.doc_editor.is_some(), snap.file_preview.is_some()));
            if has_doc {
                bridge_reveal.send(BotSpaceCommand::CloseDocEditor);
            }
            if has_preview {
                bridge_reveal.send(BotSpaceCommand::CloseFilePreview);
            }
            let highlight = match req.target {
                RevealInspectorTarget::Activity => {
                    inspector_signals.open_work_tab(0);
                    true
                }
                RevealInspectorTarget::Item(item_id) => {
                    inspector_signals
                        .route_preserved_for_bot
                        .set(Some(req.bot_id.clone()));
                    inspector_signals
                        .route
                        .set(BotInspectorRoute::ItemDetail(item_id));
                    true
                }
                RevealInspectorTarget::SettingsRoot => {
                    inspector_signals.settings_root_scroll_y.set(0.0);
                    inspector_signals.restore_settings_scroll.set(false);
                    inspector_signals
                        .route_preserved_for_bot
                        .set(Some(req.bot_id.clone()));
                    inspector_signals.route.set(BotInspectorRoute::SettingsRoot);
                    false
                }
                RevealInspectorTarget::Settings(page) => {
                    inspector_signals
                        .route_preserved_for_bot
                        .set(Some(req.bot_id.clone()));
                    inspector_signals
                        .route
                        .set(BotInspectorRoute::SettingsSubpage(page));
                    true
                }
            };
            if highlight {
                inspector_signals.trigger_reveal_highlight();
            }
            inspector_open.set(true);
        }
    });

    // Persist live composer edits to the host under the active scope so drafts
    // survive Bot/Room switches and leaving the Bots tab.
    let bridge_draft_sync = bridge.clone();
    effect(move || {
        let text = composer_text.get();
        let Some(scope_key) = active_draft_scope.with(|slot| slot.clone()) else {
            return;
        };
        let changed = draft_cache.with(|cache| {
            let prev = cache.get(&scope_key).map(String::as_str).unwrap_or("");
            if prev == text {
                false
            } else {
                // Keep an explicit empty entry when cleared so switching scopes
                // before the host drains SetComposerDraft never resurrects it.
                cache.insert(scope_key.clone(), text.clone());
                true
            }
        });
        if changed {
            bridge_draft_sync.update_latest_composer_draft(&scope_key, &text);
            bridge_draft_sync.send(BotSpaceCommand::SetComposerDraft { scope_key, text });
        }
    });

    let bridge_inspector_close = bridge.clone();
    let bridge_subview_sel = bridge.clone();
    let had_inspector_subview = stored(false);
    effect(move || {
        let has_subview =
            snapshot.with(|snap| snap.doc_editor.is_some() || snap.file_preview.is_some());
        let prev = had_inspector_subview.with(|slot| std::mem::replace(slot, has_subview));
        if has_subview != prev {
            bridge_subview_sel.clear_active_bubble_selection();
        }
        if has_subview && !prev {
            inspector_open.set(true);
        }
    });

    effect(move || {
        let _tab = inspector_signals.tab.get();
        if inspector_signals.route.get_untracked() != BotInspectorRoute::WorkTabs {
            inspector_signals.runtime_edit_open.set(false);
            inspector_signals.route.set(BotInspectorRoute::WorkTabs);
        }
        if inspector_signals.room_settings_open.get_untracked() {
            inspector_signals.room_settings_open.set(false);
        }
    });

    effect(move || {
        if !inspector_open.get() {
            inspector_signals.reset_transient_overlays();
            inspector_signals.route.set(BotInspectorRoute::WorkTabs);
            inspector_resizing.set(false);
            let (has_doc, has_preview) = snapshot
                .with_untracked(|snap| (snap.doc_editor.is_some(), snap.file_preview.is_some()));
            if has_doc {
                bridge_inspector_close.send(BotSpaceCommand::CloseDocEditor);
            }
            if has_preview {
                bridge_inspector_close.send(BotSpaceCommand::CloseFilePreview);
            }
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
    let has_idle_modal =
        computed(move || snapshot.with(|snap| snap.idle_review_open && !snap.idle_bots.is_empty()));
    let has_colleague_link_dialog =
        computed(move || snapshot.with(|snap| snap.colleague_link_dialog.open));
    let has_cloud_assistant_dialog =
        computed(move || snapshot.with(|snap| snap.cloud_assistant_dialog.open));
    effect(move || {
        if !has_cloud_assistant_dialog.get() {
            cloud_dialog_signals.reset();
        }
    });

    let bridge_stage = bridge.clone();
    let bridge_inspector_rt = bridge.clone();
    let bridge_hover = bridge.clone();
    let bridge_escape = bridge.clone();
    let bridge_toast = bridge.clone();
    let bridge_idle = bridge.clone();
    let bridge_colleague_dlg = bridge.clone();
    let bridge_cloud_dlg = bridge.clone();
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
                    let b_resize = b.clone();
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
                            history_menu_open,
                            renaming_topic,
                            chat_runtime_picker,
                            inspector_open,
                            inspector_signals.tab,
                            avatar_clock,
                        ))
                        .child(render_inspector_drawer(
                            inspector_open,
                            inspector_width,
                            inspector_resizing,
                            main_stage_size,
                            theme_memo,
                            b_resize,
                            move || {
                                let b_i = b_inspector.clone();
                                let bid = bid_inspector.clone();
                                let inspector_snap_memo =
                                    computed(move || snapshot.with(|s| s.inspector_projection()));
                                dynamic(move || {
                                    let snap = inspector_snap_memo.get();
                                    let theme = SpaceTheme::from_snapshot(&snap);
                                    if let Some(doc) =
                                        snap.doc_editor.as_ref().filter(|d| d.bot_id == bid)
                                    {
                                        return render_doc_editor(
                                            doc,
                                            snap.locale,
                                            theme,
                                            &snap.appearance,
                                            b_i.clone(),
                                            doc_signals,
                                        )
                                        .into_element();
                                    }
                                    if let Some(preview) = snap.file_preview.as_ref() {
                                        let bot_name = snap
                                            .statuses
                                            .iter()
                                            .find(|s| s.bot.id == bid)
                                            .map(|s| s.bot.name.as_str())
                                            .unwrap_or("Bot");
                                        return render_inspector_file_preview(
                                            bot_name,
                                            preview,
                                            snap.locale,
                                            theme,
                                            &snap.appearance,
                                            b_i.clone(),
                                        )
                                        .into_element();
                                    }
                                    if let Some(status) =
                                        snap.statuses.iter().find(|s| s.bot.id == bid)
                                    {
                                        render_bot_inspector(
                                            &snap,
                                            status,
                                            theme,
                                            b_i.clone(),
                                            inspector_signals,
                                            avatar_clock,
                                        )
                                        .into_element()
                                    } else {
                                        view().into_element()
                                    }
                                })
                            },
                        ))
                        .into_element()
                }
                MainStageKey::RoomChat(room_id) => {
                    let b_inspector = b.clone();
                    let b_resize = b.clone();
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
                        .child(render_inspector_drawer(
                            inspector_open,
                            inspector_width,
                            inspector_resizing,
                            main_stage_size,
                            theme_memo,
                            b_resize,
                            move || {
                                let b_i = b_inspector.clone();
                                let rid = rid_inspector.clone();
                                let inspector_snap_memo =
                                    computed(move || snapshot.with(|s| s.inspector_projection()));
                                dynamic(move || {
                                    let snap = inspector_snap_memo.get();
                                    let theme = SpaceTheme::from_snapshot(&snap);
                                    if let Some(preview) = snap.file_preview.as_ref() {
                                        let room_title = snap
                                            .rooms
                                            .iter()
                                            .find(|r| r.id == rid)
                                            .map(|r| r.title.as_str())
                                            .unwrap_or("Room");
                                        return render_inspector_file_preview(
                                            room_title,
                                            preview,
                                            snap.locale,
                                            theme,
                                            &snap.appearance,
                                            b_i.clone(),
                                        )
                                        .into_element();
                                    }
                                    if let Some(room) = snap.rooms.iter().find(|r| r.id == rid) {
                                        render_room_inspector(
                                            &snap,
                                            room,
                                            theme,
                                            b_i.clone(),
                                            inspector_signals,
                                            avatar_clock,
                                        )
                                        .into_element()
                                    } else {
                                        view().into_element()
                                    }
                                })
                            },
                        ))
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
                        new_group_remote_refs,
                        new_group_filter,
                        new_group_title,
                        new_group_title_focused,
                        new_group_reply_mode,
                        new_group_linked_expanded,
                        avatar_clock,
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
                MainStageKey::PeerBotChat {
                    instance_id,
                    bot_id,
                } => chat::render_peer_bot_chat_stage(
                    instance_id,
                    bot_id,
                    snapshot,
                    theme_memo,
                    b,
                    peer_direct_draft,
                    bubble_context_menu,
                    avatar_clock,
                )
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
    let escape_action_memo = computed(move || {
        let (has_doc_editor, has_file_preview) =
            snapshot.with(|snap| (snap.doc_editor.is_some(), snap.file_preview.is_some()));
        let has_floating_overlay = has_colleague_link_dialog.get()
            || has_cloud_assistant_dialog.get()
            || bubble_context_menu.with(|m| m.is_some())
            || history_menu_open.get()
            || renaming_topic.get()
            || inspector_signals.runtime_edit_open.get()
            || inspector_signals.items_snooze_picker.with(|p| p.is_some())
            || inspector_signals.item_detail_status_menu_open.get()
            || inspector_signals.item_detail_snooze_menu_open.get()
            || inspector_signals.routine_add_menu_open.get()
            || inspector_signals.routine_menu_open.with(|m| m.is_some())
            || inspector_signals.routine_delete_armed.with(|m| m.is_some())
            || inspector_signals.items_cancel_stale_armed.get()
            || inspector_signals.hero_name_editing.get()
            || inspector_signals.room_name_editing.get()
            || inspector_signals.room_member_dropdown_open.get()
            || inspector_signals.items_search_open.get();
        resolve_bot_space_escape_action(&BotSpaceEscapeState {
            has_idle_modal: has_idle_modal.get(),
            has_chat_composer_overlay: runtime_menu_open.get() || quick_menu_open.get(),
            has_floating_overlay,
            has_doc_editor,
            has_file_preview,
            inspector_open: inspector_open.get(),
            inspector_route: inspector_signals.route.get(),
            room_settings_open: inspector_signals.room_settings_open.get(),
        })
    });

    let global_escape_binding = when(
        move || escape_action_memo.get().is_some(),
        move || {
            let b_esc = bridge_escape.clone();
            on_key_with(
                "escape",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| {
                    let Some(action) = escape_action_memo.get_untracked() else {
                        return;
                    };
                    match action {
                        BotSpaceEscapeAction::CloseFloatingOverlay => {
                            if has_cloud_assistant_dialog.get_untracked() {
                                cloud_dialog_signals.reset();
                                b_esc.send(BotSpaceCommand::CloseCloudAssistantDialog);
                                return;
                            }
                            if has_colleague_link_dialog.get_untracked() {
                                b_esc.send(BotSpaceCommand::CloseColleagueLinkDialog);
                                return;
                            }
                            if bubble_context_menu.get_untracked().is_some() {
                                bubble_context_menu.set(None);
                            }
                            history_menu_open.set(false);
                            renaming_topic.set(false);
                            inspector_signals.runtime_edit_open.set(false);
                            inspector_signals.items_snooze_picker.set(None);
                            inspector_signals.item_detail_status_menu_open.set(false);
                            inspector_signals.item_detail_snooze_menu_open.set(false);
                            inspector_signals.routine_add_menu_open.set(false);
                            inspector_signals.routine_menu_open.set(None);
                            inspector_signals.routine_delete_armed.set(None);
                            inspector_signals.items_cancel_stale_armed.set(false);
                            inspector_signals.hero_name_editing.set(false);
                            inspector_signals.room_name_editing.set(false);
                            inspector_signals.room_member_dropdown_open.set(false);
                            inspector_signals.items_search_open.set(false);
                            inspector_signals.items_search_query.set(String::new());
                        }
                        BotSpaceEscapeAction::CloseDocEditor => {
                            b_esc.send(BotSpaceCommand::CloseDocEditor);
                        }
                        BotSpaceEscapeAction::CloseFilePreview => {
                            b_esc.send(BotSpaceCommand::CloseFilePreview);
                        }
                        BotSpaceEscapeAction::ExitSettingsSubpage => {
                            inspector_signals.restore_settings_scroll.set(true);
                            inspector_signals.route.set(BotInspectorRoute::SettingsRoot);
                        }
                        BotSpaceEscapeAction::ExitItemDetail => {
                            inspector_signals.route.set(BotInspectorRoute::WorkTabs);
                        }
                        BotSpaceEscapeAction::ExitSettingsRoot => {
                            inspector_signals.route.set(BotInspectorRoute::WorkTabs);
                            inspector_signals.room_settings_open.set(false);
                        }
                        BotSpaceEscapeAction::CloseInspector => {
                            inspector_open.set(false);
                        }
                    }
                },
            );
            view()
        },
    );

    view()
        .size_full()
        .relative()
        .child(global_escape_binding)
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
        .child(when(
            move || inspector_resizing.get(),
            move || {
                view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(40)
                    .cursor(Cursor::ColResize)
            },
        ))
        .child(chat::render_bubble_context_menu_overlay(
            snapshot,
            bridge_bubble_menu,
            bubble_context_menu,
            main_stage_size,
            reply_quote,
        ))
        // Cross-root zero-clip Hover Summary Card triggered from BotSidebarRoot
        .child(sidebar::render_sidebar_hover_overlay(
            snapshot,
            bridge_hover,
            main_stage_size,
        ))
        // Floating Agent & Model popover triggered from the Right Inspector
        .child(when(
            move || inspector_open.get() && inspector_signals.runtime_edit_open.get(),
            move || {
                let MainStageKey::DirectChat(bot_id) = stage_key.get_untracked() else {
                    return view().into_element();
                };
                let b_rt = bridge_inspector_rt.clone();
                let bid_read = bot_id.clone();
                let bid_untracked = bot_id.clone();
                let scope_read = format!("inspector:{}", bot_id.as_str());
                let scope_untracked = scope_read.clone();

                let build_input = |snap: &BotSpaceSnapshot, bid: &BotId, scope: &str| {
                    let theme = SpaceTheme::from_snapshot(snap);
                    let default_rt = snap
                        .statuses
                        .iter()
                        .find(|s| &s.bot.id == bid)
                        .and_then(|s| s.bot.default_runtime.as_ref());
                    let active_selection = resolve_effective_selection(
                        snap.runtime_catalog.as_deref(),
                        snap.active_bot_runtime.as_ref().or(default_rt),
                    );
                    RuntimePickerViewInput {
                        catalog: snap.runtime_catalog.clone(),
                        active_selection,
                        saved_runtime_selections_by_agent: snap
                            .saved_runtime_selections_by_agent
                            .clone(),
                        agent_icons: snap.runtime_agent_icons.clone(),
                        model_icons: snap.runtime_model_icons.clone(),
                        source_icons: snap.runtime_source_icons.clone(),
                        favorites: snap.favorite_runtime_models.clone(),
                        runtime_selection_usage: snap.runtime_selection_usage.clone(),
                        runtime_agent_order: snap.runtime_agent_order.clone(),
                        runtime_route_group_order: snap.runtime_route_group_order.clone(),
                        scope_key: scope.to_string(),
                        locale: snap.locale,
                        theme,
                    }
                };

                let b_set = b_rt.clone();
                let bid_set = bot_id;
                let b_fav = b_rt.clone();
                let b_auth = b_rt.clone();
                let b_ref = b_rt;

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
                    .child(render_reactive_runtime_popover_card(
                        move || snapshot.with(|s| build_input(s, &bid_read, &scope_read)),
                        move || {
                            snapshot.with_untracked(|s| {
                                build_input(s, &bid_untracked, &scope_untracked)
                            })
                        },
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
        // Compact 1-step `Bot 互联` (`Bot Link`) pairing dialog
        .child(when(
            move || has_colleague_link_dialog.get(),
            move || {
                let b_dlg = bridge_colleague_dlg.clone();
                dynamic(move || {
                    let snap = snapshot.get();
                    if snap.colleague_link_dialog.open {
                        let theme = SpaceTheme::from_snapshot(&snap);
                        colleague_link::render_colleague_link_dialog(
                            &snap,
                            theme,
                            b_dlg.clone(),
                            colleague_dialog_signals,
                        )
                        .into_element()
                    } else {
                        view().into_element()
                    }
                })
            },
        ))
        // 1-step Connect / Reconnect Cloud Assistant dialog
        .child(when(
            move || has_cloud_assistant_dialog.get(),
            move || {
                let b_dlg = bridge_cloud_dlg.clone();
                dynamic(move || {
                    let snap = snapshot.get();
                    if snap.cloud_assistant_dialog.open {
                        let theme = SpaceTheme::from_snapshot(&snap);
                        cloud_assistant::render_cloud_assistant_connect_dialog(
                            &snap,
                            theme,
                            b_dlg.clone(),
                            cloud_dialog_signals,
                            avatar_clock,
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

fn render_inspector_drawer<F, E>(
    inspector_open: Signal<bool>,
    inspector_width: Signal<f32>,
    inspector_resizing: Signal<bool>,
    main_stage_size: Signal<(f32, f32)>,
    theme_memo: Memo<SpaceTheme>,
    bridge: Arc<BotSpaceBridge>,
    render_inner: F,
) -> impl IntoElement
where
    F: Fn() -> E + 'static,
    E: IntoElement + 'static,
{
    view()
        .relative()
        .h_full()
        .flex_shrink_0()
        .w(move || {
            if inspector_open.get() {
                px(clamp_bot_inspector_width(
                    inspector_width.get(),
                    main_stage_size.get().0,
                ))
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
        .duration(move || {
            if inspector_resizing.get() {
                0.0_f32
            } else {
                180.0_f32
            }
        })
        .ease_out()
        .child(
            view()
                .size_full()
                .overflow_hidden()
                .child(when(move || inspector_open.get(), render_inner)),
        )
        .child(when(
            move || inspector_open.get(),
            move || {
                let close_hovered = signal(false);
                button()
                    .on_press(move || inspector_open.set(false))
                    .on_mouse_enter(move |_ev: &MouseEvent| close_hovered.set(true))
                    .on_mouse_leave(move |_ev: &MouseEvent| close_hovered.set(false))
                    .absolute()
                    .top(px(10.0))
                    .right(px(10.0))
                    .z_index(15)
                    .size(px(26.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(move || {
                        if close_hovered.get() {
                            theme_memo.get().surface_hover
                        } else {
                            Hsla::transparent_black()
                        }
                    })
                    .transition_all()
                    .duration(140.0)
                    .ease_out()
                    .active(|s| s.scale(0.92).opacity(0.8))
                    .child(
                        svg(icons::x_mark())
                            .size(px(13.5))
                            .text_color(move || theme_memo.get().fg_muted),
                    )
            },
        ))
        .child(when(
            move || inspector_open.get(),
            move || {
                let handle_hovered = signal(false);
                let drag_start = stored(Option::<(f32, f32)>::None);
                let last_tap_ms = stored(Option::<f64>::None);
                let b_release = bridge.clone();
                let b_terminate = bridge.clone();

                view()
                    .absolute()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .left(px(-4.0))
                    .w(px(9.0))
                    .z_index(12)
                    .cursor(Cursor::ColResize)
                    .items_center()
                    .justify_center()
                    .on_mouse_enter(move |_ev: &MouseEvent| handle_hovered.set(true))
                    .on_mouse_leave(move |_ev: &MouseEvent| handle_hovered.set(false))
                    .claim_touches(TouchClaim::on_start())
                    .keep_touches(true)
                    .on_responder_grant(move |ev: &ResponderEvent| {
                        let stage_w = main_stage_size.get_untracked().0;
                        let start_w =
                            clamp_bot_inspector_width(inspector_width.get_untracked(), stage_w);
                        drag_start.with(|slot| *slot = Some((ev.page.x.0, start_w)));
                        inspector_resizing.set(true);
                    })
                    .on_responder_move(move |ev: &ResponderEvent| {
                        let Some((start_x, start_w)) = drag_start.with(|slot| *slot) else {
                            return;
                        };
                        let delta_x = ev.page.x.0 - start_x;
                        let stage_w = main_stage_size.get_untracked().0;
                        let next_w = clamp_bot_inspector_width(start_w - delta_x, stage_w);
                        inspector_width.set(next_w);
                    })
                    .on_responder_release(move |ev: &ResponderEvent| {
                        let start = drag_start.with(|slot| slot.take());
                        inspector_resizing.set(false);
                        let Some((start_x, start_w)) = start else {
                            return;
                        };
                        let moved = (ev.page.x.0 - start_x).abs();
                        let stage_w = main_stage_size.get_untracked().0;
                        if moved < 3.0 {
                            let is_double_click = last_tap_ms.with(|slot| {
                                let hit = slot.is_some_and(|prev| ev.timestamp - prev <= 350.0);
                                *slot = if hit { None } else { Some(ev.timestamp) };
                                hit
                            });
                            if is_double_click {
                                let reset_w =
                                    clamp_bot_inspector_width(DEFAULT_BOT_INSPECTOR_WIDTH, stage_w);
                                inspector_width.set(reset_w);
                                b_release.send(BotSpaceCommand::SetInspectorWidth(
                                    DEFAULT_BOT_INSPECTOR_WIDTH,
                                ));
                            }
                            return;
                        }
                        last_tap_ms.with(|slot| *slot = None);
                        let final_w =
                            clamp_bot_inspector_width(start_w - (ev.page.x.0 - start_x), stage_w);
                        inspector_width.set(final_w);
                        if (final_w - start_w).abs() >= 1.0 {
                            b_release.send(BotSpaceCommand::SetInspectorWidth(final_w));
                        }
                    })
                    .on_responder_terminate(move |_ev: &ResponderEvent| {
                        let start = drag_start.with(|slot| slot.take());
                        inspector_resizing.set(false);
                        if let Some((_, start_w)) = start {
                            let cur = inspector_width.get_untracked();
                            if (cur - start_w).abs() >= 1.0 {
                                b_terminate.send(BotSpaceCommand::SetInspectorWidth(cur));
                            }
                        }
                    })
                    .child(view().w(px(2.0)).h_full().bg(move || {
                        let theme = theme_memo.get();
                        if inspector_resizing.get() {
                            theme.primary
                        } else if handle_hovered.get() {
                            with_alpha(theme.fg, 0.22)
                        } else {
                            with_alpha(theme.fg, 0.0)
                        }
                    }))
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_drawer_close_button_persists_across_streaming_updates() {
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, Root, component},
        };

        use std::cell::RefCell;
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        };

        #[derive(Default)]
        struct FixedTextEngine;

        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 8.0),
                    height: Points(16.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        type DrawerSetup = (
            Arc<BotSpaceSnapshot>,
            Arc<BotSpaceBridge>,
            Arc<Mutex<Option<Arc<BotSpaceSnapshot>>>>,
            Arc<AtomicBool>,
        );
        thread_local! {
            static DRAWER_SETUP: RefCell<Option<DrawerSetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn DrawerHarness() -> impl IntoElement {
            let (initial_snap, bridge, pending_snap, open_mirror) = DRAWER_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("drawer setup populated");
            let snapshot = signal(initial_snap);
            let inspector_open = signal(true);
            effect(move || {
                open_mirror.store(inspector_open.get(), Ordering::SeqCst);
            });
            let theme_memo = computed(move || snapshot.with(|s| SpaceTheme::from_snapshot(s)));
            let inspector_width = signal(DEFAULT_BOT_INSPECTOR_WIDTH);
            let inspector_resizing = signal(false);
            let main_stage_size = signal((900.0f32, 680.0f32));
            let inspector_snapshot = computed(move || snapshot.with(|s| s.inspector_projection()));

            view()
                .size_full()
                .on_press(move || {
                    if let Some(next) = pending_snap.lock().unwrap().take() {
                        snapshot.set(next);
                    }
                })
                .child(render_inspector_drawer(
                    inspector_open,
                    inspector_width,
                    inspector_resizing,
                    main_stage_size,
                    theme_memo,
                    bridge,
                    move || {
                        let _proj = inspector_snapshot.get();
                        view().w_full().h_full().into_element()
                    },
                ))
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(900.0),
                height: Points(680.0),
            },
        );

        let initial_snap = BotSpaceSnapshot::default();
        let (bridge, _rx) = BotSpaceBridge::new(initial_snap.clone());
        let pending_snap: Arc<Mutex<Option<Arc<BotSpaceSnapshot>>>> = Arc::new(Mutex::new(None));
        let open_mirror = Arc::new(AtomicBool::new(true));

        DRAWER_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((
                Arc::new(initial_snap.clone()),
                bridge,
                pending_snap.clone(),
                open_mirror.clone(),
            ));
        });
        let root = Root::new::<DrawerHarness>(|| ());
        core.mount_root(&root);

        let mut button_ids: Vec<NodeId> = Vec::new();
        for _ in 0..4 {
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Create {
                        id,
                        kind: nsh_core::ViewKind::View,
                    } = item
                    {
                        button_ids.push(id);
                    }
                }
            }
        }
        let trigger_id = button_ids[0];

        // Push a streaming delta snapshot while the drawer is open and verify
        // zero nodes are destroyed/recreated inside the drawer.
        let mut streaming_snap = initial_snap;
        streaming_snap.revision = 42;
        streaming_snap
            .direct_timeline
            .push(vibex_core::TimelineItem {
                id: vibex_core::TimelineItemId::new(),
                session_id: vibex_core::VibexSessionId::new(),
                sequence: 1,
                timestamp_ms: 1000,
                source: vibex_core::TimelineSource::Agent,
                kind: vibex_core::TimelineItemKind::AgentMessageDelta,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: vibex_core::TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Summary,
                payload: vibex_core::TimelinePayload::AgentMessageDelta(
                    vibex_core::AgentMessageDeltaPayload {
                        text_delta: "streaming token".to_string(),
                        chunk_index: 0,
                        phase: Some(vibex_core::AgentMessagePhase::FinalAnswer),
                    },
                ),
            });
        *pending_snap.lock().unwrap() = Some(Arc::new(streaming_snap));
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);

        let mut removed_during_stream = 0usize;
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if matches!(item, MountItem::Remove { .. } | MountItem::Delete { .. }) {
                    removed_during_stream += 1;
                }
            }
        }
        assert_eq!(
            removed_during_stream, 0,
            "streaming deltas must not unmount inspector drawer or its close button"
        );

        // Dispatch Press across the mounted view nodes — the persistent close
        // button must flip `inspector_open` to false immediately.
        for id in button_ids.into_iter().skip(1) {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            let _ = core.commit();
            if !open_mirror.load(Ordering::SeqCst) {
                break;
            }
        }
        assert!(
            !open_mirror.load(Ordering::SeqCst),
            "clicking the persistent inspector close button mid-stream must close the right sidebar"
        );
    }

    #[test]
    fn escape_unwind_follows_four_tier_priority_and_respects_modals() {
        let mut state = BotSpaceEscapeState {
            has_idle_modal: true,
            has_floating_overlay: true,
            inspector_open: true,
            inspector_route: BotInspectorRoute::SettingsSubpage(
                inspector::BotSettingsPage::Automation,
            ),
            ..Default::default()
        };
        // Higher-priority idle modal / chat composer overlays own Escape
        assert_eq!(resolve_bot_space_escape_action(&state), None);

        state.has_idle_modal = false;
        state.has_chat_composer_overlay = true;
        assert_eq!(resolve_bot_space_escape_action(&state), None);

        // Tier 1: floating overlays first
        state.has_chat_composer_overlay = false;
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::CloseFloatingOverlay)
        );

        // Tier 2: subpages & doc/file previews
        state.has_floating_overlay = false;
        state.has_doc_editor = true;
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::CloseDocEditor)
        );
        state.has_doc_editor = false;
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::ExitSettingsSubpage)
        );
        state.inspector_route =
            BotInspectorRoute::ItemDetail(vibex_core::BotItemId::parse("bot_item_1").unwrap());
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::ExitItemDetail)
        );

        // Tier 3: settings root -> WorkTabs
        state.inspector_route = BotInspectorRoute::SettingsRoot;
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::ExitSettingsRoot)
        );
        state.inspector_route = BotInspectorRoute::WorkTabs;
        state.room_settings_open = true;
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::ExitSettingsRoot)
        );

        // Tier 4: collapse Right Inspector drawer
        state.room_settings_open = false;
        assert_eq!(
            resolve_bot_space_escape_action(&state),
            Some(BotSpaceEscapeAction::CloseInspector)
        );
        state.inspector_open = false;
        assert_eq!(resolve_bot_space_escape_action(&state), None);
    }

    #[test]
    fn narrow_chat_stage_compacts_top_bar_only_when_inspector_closed_under_780px() {
        assert!(!chat::should_compact_chat_top_actions(false, 0.0));
        assert!(chat::should_compact_chat_top_actions(false, 720.0));
        assert!(!chat::should_compact_chat_top_actions(false, 780.0));
        assert!(!chat::should_compact_chat_top_actions(true, 620.0));
    }

    #[test]
    fn bot_main_root_unrelated_background_snapshot_causes_zero_mount_churn() {
        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout,
            element::{EngineContext, Root},
        };
        use vibex_core::{
            AgentMessagePayload, AgentSessionSafety, BotAutonomyPreset, BotAvatar,
            BotExecutionPolicy, BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig,
            BotRecord, BotReplyStyle, BotStatusSnapshot, SessionToolSettings, TimelineItem,
            TimelineItemId, TimelineItemKind, TimelinePayload, TimelinePayloadDepth,
            TimelineRedactionState, TimelineSource, UserMessagePayload, VibexSessionId,
            WorkspaceId,
        };

        struct SimpleTextEngine;
        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;

            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }

            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars.max(1) as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => {
                        let lines = (natural_w / max).ceil().max(1.0);
                        Size {
                            width: Points(max),
                            height: Points(lines * 20.0),
                        }
                    }
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }

            fn layout(&self, _prepared: &usize, _size: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_a = BotId::parse("bot_churn_a").unwrap();
        let bot_b = BotId::parse("bot_churn_b").unwrap();
        let sid_a = VibexSessionId::new();
        let sid_b = VibexSessionId::new();

        let make_status = |id: BotId, name: &str, sid: VibexSessionId| BotStatusSnapshot {
            bot: BotRecord {
                id,
                slug: name.to_ascii_lowercase(),
                name: name.to_string(),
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
                home_session_id: Some(sid),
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
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let mut snap = BotSpaceSnapshot {
            revision: 1,
            target: BotSpaceViewTarget::Bot(bot_a.clone()),
            ..BotSpaceSnapshot::default()
        };
        snap.statuses
            .push(make_status(bot_a.clone(), "Alpha", sid_a.clone()));
        snap.statuses
            .push(make_status(bot_b.clone(), "Beta", sid_b.clone()));
        snap.direct_timeline = vec![
            TimelineItem {
                id: TimelineItemId::new(),
                session_id: sid_a.clone(),
                sequence: 1,
                timestamp_ms: 1_000,
                source: TimelineSource::User,
                kind: TimelineItemKind::UserMessage,
                payload: TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Check `TextViewParts` with @Alpha".into(),
                    ..Default::default()
                }),
                payload_depth: TimelinePayloadDepth::Summary,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                correlation_id: None,
                provider_correlation_id: None,
            },
            TimelineItem {
                id: TimelineItemId::new(),
                session_id: sid_a,
                sequence: 2,
                timestamp_ms: 1_100,
                source: TimelineSource::Agent,
                kind: TimelineItemKind::AgentMessage,
                payload: TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Inspecting `code_typography_memo` and @Alpha:\n\n```\nlet x = 42;\n```"
                        .into(),
                    is_final: true,
                }),
                payload_depth: TimelinePayloadDepth::Summary,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                correlation_id: None,
                provider_correlation_id: None,
            },
        ]
        .into();

        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
        let _ctx = EngineContext::default().with(bridge.clone()).enter();
        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(900.0),
                height: Points(700.0),
            },
        );
        let root = Root::new::<BotMainRoot>(|| ());
        core.mount_root(&root);
        let _ = core.commit();
        let _ = core.commit();

        // Push unrelated background Bot streaming ticks (status expression, preview, timestamp).
        for tick in 1..=3_u64 {
            let mut next = snap.clone();
            next.revision = 1 + tick;
            next.statuses[1].expression = BotExpressionState::Working;
            next.statuses[1].unread_count = tick as usize;
            next.bot_last_activity_ms
                .insert(bot_b.clone(), 2_000 + (tick as i64) * 1_000);
            next.bot_previews
                .insert(bot_b.clone(), format!("Background chunk {tick}"));
            bridge.push_snapshot(next);

            let batch_items = core.commit().map(|b| b.items).unwrap_or_default();
            let mut creates = 0usize;
            let mut removes = 0usize;
            let mut deletes = 0usize;
            for item in &batch_items {
                match item {
                    MountItem::Create { .. } => creates += 1,
                    MountItem::Remove { .. } => removes += 1,
                    MountItem::Delete { .. } => deletes += 1,
                    _ => {}
                }
            }
            assert_eq!(
                (creates, removes, deletes),
                (0, 0, 0),
                "unrelated background Bot snapshot tick #{tick} must not recreate TextView or composer nodes (batch len={})",
                batch_items.len()
            );
        }
    }

    #[test]
    fn switching_bot_after_capsule_paint_patch_keeps_floating_capsule_visible() {
        use std::{collections::HashMap, sync::Arc};

        use nsh_core::{
            AttributedText, Core, MountItem, NodeId, Points, Size, TextEngine, TextLayout,
            element::{EngineContext, Root},
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, TimelineItem, TimelineItemId,
            TimelineItemKind, TimelinePayload, TimelinePayloadDepth, TimelineRedactionState,
            TimelineSource, UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::bridge::{BotSpaceBridge, BotSpaceSnapshot, BotSpaceViewTarget};

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;

            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }

            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => {
                        let lines = (natural_w / max).ceil().max(1.0);
                        Size {
                            width: Points(max),
                            height: Points(lines * 20.0),
                        }
                    }
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }

            fn layout(&self, _prepared: &usize, _size: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_a = BotId::parse("bot_local_a").unwrap();
        let bot_b = BotId::parse("bot_remote_b").unwrap();
        let sid_a = VibexSessionId::new();
        let sid_b = VibexSessionId::new();

        let make_status = |id: BotId, name: &str, sid: VibexSessionId| BotStatusSnapshot {
            bot: BotRecord {
                id,
                slug: name.to_ascii_lowercase(),
                name: name.to_string(),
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
                home_session_id: Some(sid),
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
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "remote".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let make_user_msg = |sid: &VibexSessionId, seq: i64, body: &str| TimelineItem {
            id: TimelineItemId::new(),
            session_id: sid.clone(),
            sequence: seq,
            timestamp_ms: 1_000 + seq,
            source: TimelineSource::User,
            kind: TimelineItemKind::UserMessage,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text: body.into(),
                ..Default::default()
            }),
            payload_depth: TimelinePayloadDepth::Summary,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            correlation_id: None,
            provider_correlation_id: None,
        };

        #[derive(Default)]
        struct MountedTree {
            parents: HashMap<NodeId, NodeId>,
            opacities: HashMap<NodeId, f32>,
            texts: HashMap<NodeId, String>,
        }

        impl MountedTree {
            fn apply_commit(&mut self, core: &mut Core<SimpleTextEngine>) {
                for _ in 0..3 {
                    core.run_component_tasks();
                    let Some(batch) = core.commit() else {
                        continue;
                    };
                    for item in batch.items {
                        match item {
                            MountItem::Create { id, .. } => {
                                self.opacities.insert(id, 1.0);
                            }
                            MountItem::Insert { parent, child, .. } => {
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.opacities.remove(&id);
                                self.texts.remove(&id);
                            }
                            MountItem::ViewStyle { id, style } => {
                                self.opacities.insert(id, style.opacity);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn effective_opacity_of_text(&self, needle: &str) -> Option<f32> {
                let (&text_id, _) = self.texts.iter().find(|(_, t)| t.as_str() == needle)?;
                let mut opacity = self.opacities.get(&text_id).copied().unwrap_or(1.0);
                let mut cur = text_id;
                while let Some(&parent) = self.parents.get(&cur) {
                    opacity *= self.opacities.get(&parent).copied().unwrap_or(1.0);
                    cur = parent;
                }
                Some(opacity)
            }
        }

        // Step 1: Open Local Bot A with messages so its top floating capsule
        // mounts visible (`opacity == 1.0`).
        let mut snap = BotSpaceSnapshot {
            revision: 1,
            target: BotSpaceViewTarget::Bot(bot_a.clone()),
            statuses: vec![make_status(bot_a.clone(), "LocalBotA", sid_a.clone())],
            direct_timeline: vec![make_user_msg(&sid_a, 1, "hello local")].into(),
            ..BotSpaceSnapshot::default()
        };
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
        let _ctx = EngineContext::default().with(bridge.clone()).enter();
        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(700.0),
            },
        );
        let root = Root::new::<BotMainRoot>(|| ());
        core.mount_root(&root);
        let mut tree = MountedTree::default();
        tree.apply_commit(&mut core);
        assert_eq!(
            tree.effective_opacity_of_text("LocalBotA"),
            Some(1.0),
            "initial Bot A floating capsule must be fully visible"
        );

        // Step 2: Simulate an intermediate frame where Bot A's capsule fades to
        // `opacity == 0.0` via reactive paint-only patching (for example a
        // transient empty state or hidden capsule before switching Bots).
        snap.revision = 2;
        snap.direct_timeline = Vec::new().into();
        snap.direct_timeline_loading = false;
        bridge.push_snapshot(snap.clone());
        tree.apply_commit(&mut core);

        // Step 3: Switch to Remote Bot B (first loading, then timeline arrives).
        snap.revision = 3;
        snap.target = BotSpaceViewTarget::Bot(bot_b.clone());
        snap.statuses = vec![make_status(bot_b.clone(), "RemoteBotB", sid_b.clone())];
        snap.direct_timeline = Vec::new().into();
        snap.direct_timeline_loading = true;
        bridge.push_snapshot(snap.clone());
        tree.apply_commit(&mut core);

        snap.revision = 4;
        snap.direct_timeline = vec![make_user_msg(&sid_b, 1, "hello remote")].into();
        snap.direct_timeline_loading = false;
        bridge.push_snapshot(snap);
        tree.apply_commit(&mut core);

        assert_eq!(
            tree.effective_opacity_of_text("RemoteBotB"),
            Some(1.0),
            "Remote Bot B's top floating capsule must not stick invisible (opacity 0.0) after switching from a paint-patched Bot A capsule"
        );
    }
}
