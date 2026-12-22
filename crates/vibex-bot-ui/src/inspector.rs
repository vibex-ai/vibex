//! Right Inspector panel for Direct Bots (`Details` | `Library` | `Computer`)
//! and Multi-Bot Group Rooms (`Details` | `Library` | `Members`) in NSH.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_bot::{build_smart_snooze_presets, is_item_stale, partition_bot_items};
use vibex_core::{
    AgentSessionState, BotAutonomyPreset, BotAvatar, BotAvatarColor, BotAvatarKind,
    BotExecutionPolicy, BotExpressionState, BotHomeSessionSummary, BotId, BotItemFilter, BotItemId,
    BotItemStatus, BotLiveBackendSelection, BotLiveBrainSource, BotLiveCapabilitySupport,
    BotLiveCaptureScope, BotLiveCoPilotConfig, BotLiveCoPilotMode, BotLiveCoPilotPhase,
    BotLiveSttConfig, BotLiveTtsConfig, BotManagedSessionOrigin, BotManagedSessionState,
    BotMemoryScope, BotPeerMessageKind, BotRemoteDelegationKind, BotRemoteDelegationStatus,
    BotRemoteGrantKind, BotReplyStyle, BotRoomRecord, BotRoomReplyMode, BotSilhouetteSpec,
    BotStatusSnapshot, BotSuggestionStatus, BotTodayDigest, BotWait, BotWaitId, BotWaitKind,
    ComputerPlatform, QualifiedBotRef, REMOTE_CAPABILITY_BOT_EVENTS_V1,
    REMOTE_CAPABILITY_PEER_FEDERATION_V1, ScheduledTaskStatus, VibexSessionId, WorkspaceMode,
    default_bot_silhouette, unix_timestamp_ms,
};
use vibex_ui::bot_avatar::{parse_silhouette_json, to_silhouette_json};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_circle, bot_avatar_live, bot_group_avatar},
    bridge::{BotRoutinePreset, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    carousel::{AvatarCarouselSignals, avatar_preset_carousel},
    color_picker::{ColorPickerSignals, rainbow_color_trigger, render_color_picker_panel},
    controls::{
        badge_pill, choice_pill, direct_topic_display_title, format_bytes, format_message_count,
        format_schedule_label, format_session_timestamp, gradient_button,
        home_session_display_label, icon_btn, pill_button, section_header, segmented_tabs,
        toggle_switch,
    },
    icons,
    runtime_picker::{
        BotRuntimePickerSignals, render_brand_icon, resolve_effective_selection,
        resolve_runtime_summary_icon, runtime_status_badge, summarize_runtime,
    },
    theme::{
        ALL_AVATAR_COLORS, BotPalette, SpaceTheme, autonomy_label, bot_palette, reply_style_label,
        room_reply_mode_label, with_alpha,
    },
};

/// Local reactive editing state for the Bot Inspector.
#[derive(Clone, Copy)]
pub struct BotInspectorSignals {
    pub tab: Signal<usize>,
    pub history_expanded: Signal<bool>,
    pub runtime_edit_open: Signal<bool>,
    pub runtime_picker: BotRuntimePickerSignals,
    pub routine_form_open: Signal<bool>,
    pub routine_title: Signal<String>,
    pub routine_prompt: Signal<String>,
    pub routine_preset: Signal<BotRoutinePreset>,
    pub profile_edit_open: Signal<bool>,
    pub profile_synced_bot: Signal<Option<BotId>>,
    pub profile_synced_avatar_revision: Signal<u64>,
    pub profile_name: Signal<String>,
    pub profile_desc: Signal<String>,
    pub profile_custom_silhouette: Signal<Option<BotSilhouetteSpec>>,
    pub profile_json_open: Signal<bool>,
    pub profile_json_text: Signal<String>,
    pub profile_json_error: Signal<Option<String>>,
    pub profile_color: Signal<BotAvatarColor>,
    pub profile_color_picker_open: Signal<bool>,
    pub color_picker: ColorPickerSignals,
    pub profile_reply: Signal<BotReplyStyle>,
    pub profile_autonomy: Signal<BotAutonomyPreset>,
    pub profile_delegate: Signal<bool>,
    pub carousel: AvatarCarouselSignals,
    pub confirm_delete_bot: Signal<Option<BotId>>,
    pub tag_draft: Signal<String>,
    pub tag_synced_value: Signal<String>,
    pub new_group_open: Signal<bool>,
    pub new_group_draft: Signal<String>,
    pub room_synced_id: Signal<Option<String>>,
    pub room_title: Signal<String>,
    pub confirm_delete_room: Signal<Option<String>>,
    pub forget_query: Signal<String>,
    pub peer_target_bot: Signal<Option<BotId>>,
    pub peer_kind: Signal<BotPeerMessageKind>,
    pub peer_message: Signal<String>,
    pub live_synced_bot: Signal<Option<BotId>>,
    pub live_synced_backend_key: Signal<String>,
    pub live_advanced_open: Signal<bool>,
    pub live_endpoint_draft: Signal<String>,
    pub live_model_draft: Signal<String>,
    pub items_expanded: Signal<bool>,
    pub waits_expanded: Signal<bool>,
    pub today_expanded: Signal<bool>,
    pub org_edit_open: Signal<bool>,
    pub collab_open: Signal<bool>,
    pub forget_open: Signal<bool>,
    pub journal_expanded: Signal<bool>,
    pub readiness_expanded: Signal<bool>,
    pub projects_expanded: Signal<bool>,
    pub expanded_remote_peers: Signal<HashSet<String>>,
    pub handover_expanded: Signal<bool>,
    pub files_expanded: Signal<bool>,
    pub managed_expanded: Signal<bool>,
}

impl BotInspectorSignals {
    pub fn new() -> Self {
        Self {
            tab: signal(0usize),
            history_expanded: signal(false),
            runtime_edit_open: signal(false),
            runtime_picker: BotRuntimePickerSignals::new(),
            routine_form_open: signal(false),
            routine_title: signal(String::new()),
            routine_prompt: signal(String::new()),
            routine_preset: signal(BotRoutinePreset::DailyMorning),
            profile_edit_open: signal(false),
            profile_synced_bot: signal(None),
            profile_synced_avatar_revision: signal(0u64),
            profile_name: signal(String::new()),
            profile_desc: signal(String::new()),
            profile_custom_silhouette: signal(None),
            profile_json_open: signal(false),
            profile_json_text: signal(String::new()),
            profile_json_error: signal(None),
            profile_color: signal(BotAvatarColor::Sky),
            profile_color_picker_open: signal(false),
            color_picker: ColorPickerSignals::new(),
            profile_reply: signal(BotReplyStyle::WarmDetailed),
            profile_autonomy: signal(BotAutonomyPreset::StandardEngineering),
            profile_delegate: signal(true),
            carousel: AvatarCarouselSignals::new(),
            confirm_delete_bot: signal(None),
            tag_draft: signal(String::new()),
            tag_synced_value: signal(String::new()),
            new_group_open: signal(false),
            new_group_draft: signal(String::new()),
            room_synced_id: signal(None),
            room_title: signal(String::new()),
            confirm_delete_room: signal(None),
            forget_query: signal(String::new()),
            peer_target_bot: signal(None),
            peer_kind: signal(BotPeerMessageKind::Consult),
            peer_message: signal(String::new()),
            live_synced_bot: signal(None),
            live_synced_backend_key: signal(String::new()),
            live_advanced_open: signal(false),
            live_endpoint_draft: signal(String::new()),
            live_model_draft: signal(String::new()),
            items_expanded: signal(false),
            waits_expanded: signal(false),
            today_expanded: signal(false),
            org_edit_open: signal(false),
            collab_open: signal(false),
            forget_open: signal(false),
            journal_expanded: signal(false),
            readiness_expanded: signal(false),
            projects_expanded: signal(false),
            expanded_remote_peers: signal(HashSet::new()),
            handover_expanded: signal(false),
            files_expanded: signal(false),
            managed_expanded: signal(false),
        }
    }

    fn sync_avatar_fields(&self, avatar: &BotAvatar) {
        match &avatar.kind {
            BotAvatarKind::Silhouette { spec } => {
                self.profile_custom_silhouette.set(Some(spec.clone()));
                self.profile_json_text.set(to_silhouette_json(spec));
            }
            BotAvatarKind::CustomImage { .. } | BotAvatarKind::Emoji { .. } => {
                self.profile_custom_silhouette.set(None);
                self.profile_json_text.set(String::new());
            }
        }
        self.profile_json_error.set(None);
        self.profile_color.set(avatar.tile_color);
        self.profile_synced_avatar_revision.set(avatar.revision);
    }

    pub fn sync_for_bot(&self, status: &BotStatusSnapshot, current_tag: &str) {
        if self.profile_synced_bot.get().as_ref() != Some(&status.bot.id) {
            self.profile_synced_bot.set(Some(status.bot.id.clone()));
            self.history_expanded.set(false);
            self.runtime_edit_open.set(false);
            self.runtime_picker.reset();
            self.profile_edit_open.set(false);
            self.profile_name.set(status.bot.name.clone());
            self.profile_desc.set(status.bot.description.clone());
            self.sync_avatar_fields(&status.bot.avatar);
            self.profile_json_open.set(false);
            self.profile_color_picker_open.set(false);
            self.color_picker.reset();
            self.profile_reply.set(status.bot.reply_style);
            self.profile_autonomy.set(status.bot.autonomy_preset);
            self.profile_delegate.set(matches!(
                status.bot.execution_policy,
                BotExecutionPolicy::DelegateCodeWork
            ));
            self.carousel.reset();
            self.confirm_delete_bot.set(None);
            self.routine_form_open.set(false);
            self.tag_draft.set(current_tag.to_string());
            self.tag_synced_value.set(current_tag.to_string());
            self.new_group_open.set(false);
            self.new_group_draft.set(String::new());
            self.live_advanced_open.set(false);
            self.items_expanded.set(false);
            self.waits_expanded.set(false);
            self.today_expanded.set(false);
            self.org_edit_open.set(false);
            self.collab_open.set(false);
            self.forget_open.set(false);
            self.journal_expanded.set(false);
            self.readiness_expanded.set(false);
            self.projects_expanded.set(false);
            self.expanded_remote_peers.set(HashSet::new());
            self.handover_expanded.set(false);
            self.files_expanded.set(false);
            self.managed_expanded.set(false);
        } else {
            if self.profile_synced_avatar_revision.get() != status.bot.avatar.revision {
                self.sync_avatar_fields(&status.bot.avatar);
            }
            if self.tag_synced_value.get() != current_tag {
                self.tag_synced_value.set(current_tag.to_string());
                self.tag_draft.set(current_tag.to_string());
            }
        }
    }

    pub fn sync_for_room(&self, room: &BotRoomRecord) {
        if self.room_synced_id.get().as_deref() != Some(room.id.as_str()) {
            self.room_synced_id.set(Some(room.id.clone()));
            self.room_title.set(room.title.clone());
            self.confirm_delete_room.set(None);
        }
    }
}

impl Default for BotInspectorSignals {
    fn default() -> Self {
        Self::new()
    }
}

fn contact_action_tile(
    icon: nsh_core::element::ImageSrc,
    label: &str,
    fg: Hsla,
    bg_override: Option<Hsla>,
    badge_dot: Option<Hsla>,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let rest_bg = bg_override.unwrap_or(theme.surface_subtle);
    let hover_bg = if bg_override.is_some() {
        with_alpha(fg, 0.20)
    } else {
        theme.surface_hover
    };
    let label_fg = if bg_override.is_some() {
        fg
    } else {
        theme.fg_secondary
    };
    let mut tile = button()
        .on_press(on_press)
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .py(px(8.0))
        .px(px(6.0))
        .rounded(px(12.0))
        .bg(rest_bg)
        .border_1()
        .border_color(if bg_override.is_some() {
            with_alpha(fg, 0.26)
        } else {
            theme.border_subtle
        })
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.95))
        .child(svg(icon).size(px(15.0)).text_color(fg))
        .child(
            text(label.to_string())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(label_fg)
                .truncate(),
        );

    if let Some(dot) = badge_dot {
        tile = tile.child(
            view()
                .absolute()
                .top(px(6.0))
                .right(px(8.0))
                .size(px(6.0))
                .rounded_full()
                .bg(dot),
        );
    }

    tile
}

/// Renders the right Contact-Sheet Inspector for a Direct Bot.
pub fn render_bot_inspector(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement + use<> {
    let current_tag = snap
        .bot_tags
        .get(&status.bot.id)
        .map(String::as_str)
        .unwrap_or("");
    sig.sync_for_bot(status, current_tag);

    let locale = snap.locale;
    let bot = &status.bot;
    let preview_color = sig.profile_color.get();
    let preview_custom = sig.profile_custom_silhouette.get();
    let active_tab = sig.tab.get().min(2);
    let has_soul_drift = snap
        .direct_memory
        .as_ref()
        .is_some_and(|m| m.soul_drift.is_some());
    let is_working = matches!(status.expression, BotExpressionState::Working)
        || !status.active_workers.is_empty();

    let hero_avatar = BotAvatar {
        kind: match preview_custom {
            Some(spec) => BotAvatarKind::Silhouette { spec },
            None => bot.avatar.kind.clone(),
        },
        tile_color: preview_color,
        outfit: bot.avatar.outfit,
        revision: bot.avatar.revision,
    };

    let b_pause = bridge.clone();
    let bid_pause = bot.id.clone();
    let is_paused = bot.paused;
    let b_fresh = bridge.clone();
    let bid_fresh = bot.id.clone();
    let b_soul = bridge.clone();
    let bid_soul = bot.id.clone();
    let b_export = bridge.clone();
    let bid_export = bot.id.clone();

    let (status_label, status_bg, status_fg) = if bot.paused {
        (
            locale.tr("Paused", "已暂停", "已暫停"),
            with_alpha(theme.warning, 0.14),
            theme.warning,
        )
    } else if is_working {
        (
            locale.tr("Working", "处理中", "處理中"),
            theme.surface_subtle,
            theme.fg_secondary,
        )
    } else {
        (
            locale.tr("Active", "在线", "在線"),
            with_alpha(theme.success, 0.13),
            theme.success,
        )
    };

    let pin_key = format!("bot:{}", bot.id.as_str());
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let b_pin = bridge.clone();

    let mut identity_block = view().w_full().items_center().gap(px(4.0)).child(
        view()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(
                text(bot.name.clone())
                    .text_size(px(16.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(badge_pill(status_label, status_bg, status_fg)),
    );
    if !current_tag.trim().is_empty() {
        identity_block = identity_block.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .bg(theme.surface_subtle)
                .child(svg(icons::tag()).size(px(10.5)).text_color(theme.fg_muted))
                .child(
                    text(current_tag.trim().to_string())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    }
    let desc_text = if bot.description.trim().is_empty() {
        locale.tr("Specialist Bot", "专属助手 Bot", "專屬助手 Bot")
    } else {
        bot.description.as_str()
    };
    identity_block = identity_block.child(
        text(desc_text.to_string())
            .w_full()
            .whitespace_normal()
            .text_center()
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
    );

    let needs_you_count = status
        .open_items
        .iter()
        .filter(|i| i.status == BotItemStatus::NeedsYou)
        .count();
    let active_worker_count = status.active_workers.len();
    let managed_active_count = status
        .managed_sessions
        .iter()
        .filter(|m| m.custody_state == BotManagedSessionState::Controlled)
        .count();
    let pending_wait_count = status.pending_waits.len();
    let has_status_summary = needs_you_count > 0
        || active_worker_count > 0
        || managed_active_count > 0
        || pending_wait_count > 0;

    let mut status_ribbon = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(5.0));
    if needs_you_count > 0 {
        let lbl = locale.tr_fmt(
            "{count} need you",
            "{count} 待确认",
            "{count} 待確認",
            &[("count", needs_you_count.to_string())],
        );
        status_ribbon = status_ribbon.child(
            button()
                .on_press(move || sig.tab.set(0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded_full()
                .bg(with_alpha(theme.warning, 0.14))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(move |s| s.bg(with_alpha(theme.warning, 0.22)))
                .child(view().size(px(5.5)).rounded_full().bg(theme.warning))
                .child(
                    text(lbl)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.warning),
                ),
        );
    }
    if active_worker_count > 0 {
        let lbl = locale.tr_fmt(
            "{count} running",
            "{count} 任务运行中",
            "{count} 任務執行中",
            &[("count", active_worker_count.to_string())],
        );
        status_ribbon = status_ribbon.child(
            button()
                .on_press(move || sig.tab.set(2))
                .px(px(8.0))
                .py(px(3.0))
                .rounded_full()
                .bg(with_alpha(theme.success, 0.13))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(move |s| s.bg(with_alpha(theme.success, 0.20)))
                .child(
                    view()
                        .size(px(5.5))
                        .rounded_full()
                        .bg(theme.success)
                        .animate_pulse(),
                )
                .child(
                    text(lbl)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.success),
                ),
        );
    }
    if managed_active_count > 0 {
        let lbl = locale.tr_fmt(
            "{count} managed",
            "{count} 托管会话",
            "{count} 託管會話",
            &[("count", managed_active_count.to_string())],
        );
        status_ribbon = status_ribbon.child(
            button()
                .on_press(move || sig.tab.set(2))
                .px(px(8.0))
                .py(px(3.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(lbl)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );
    }
    if pending_wait_count > 0 && active_worker_count == 0 {
        let lbl = locale.tr_fmt(
            "{count} watching",
            "{count} 监听中",
            "{count} 監聽中",
            &[("count", pending_wait_count.to_string())],
        );
        status_ribbon = status_ribbon.child(
            button()
                .on_press(move || sig.tab.set(0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    svg(icons::clock())
                        .size(px(10.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(lbl)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    // Contact-Sheet Hero: borderless live avatar + identity + compact 3-action strip + tabs
    let mut hero = view()
        .w_full()
        .relative()
        .px(px(16.0))
        .pt(px(14.0))
        .pb(px(12.0))
        .items_center()
        .gap(px(9.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .absolute()
                .top(px(10.0))
                .right(px(38.0))
                .z_index(10)
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(icon_btn(
                    icons::share_export(),
                    26.0,
                    13.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_export.send(BotSpaceCommand::ExportBundle(bid_export.clone())),
                ))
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
                    move || b_pin.send(BotSpaceCommand::TogglePin(pin_key.clone())),
                )),
        )
        .child(
            view()
                .p(px(2.0))
                .transition_all()
                .duration(140.0)
                .hover(|s| s.scale(1.05))
                .child(bot_avatar_live(
                    bot.id.as_str(),
                    &hero_avatar,
                    status.expression,
                    74.0,
                    theme.dark,
                    false,
                    avatar_clock,
                )),
        )
        .child(identity_block);

    if has_status_summary {
        hero = hero.child(status_ribbon);
    }

    hero = hero
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(contact_action_tile(
                    if is_paused {
                        icons::play()
                    } else {
                        icons::pause()
                    },
                    if is_paused {
                        locale.tr("Resume", "恢复运行", "恢復執行")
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
                    locale.tr("New topic", "新话题", "新話題"),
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
                    locale.tr("Persona", "性格设定", "性格設定"),
                    theme.fg_secondary,
                    None,
                    has_soul_drift.then_some(theme.warning),
                    theme,
                    move || b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone())),
                )),
        )
        .child(segmented_tabs(
            &[
                (locale.tr("Details", "详情", "詳情"), 0),
                (locale.tr("Library", "知识库", "知識庫"), 1),
                (locale.tr("Computer", "电脑", "電腦"), 2),
            ],
            active_tab,
            theme,
            move |idx| sig.tab.set(idx),
        ));

    let body = match active_tab {
        0 => view().child(render_bot_details_tab(
            snap,
            status,
            theme,
            bridge.clone(),
            sig,
            avatar_clock,
        )),
        1 => view().child(render_bot_library_tab(
            snap,
            status,
            theme,
            bridge.clone(),
            sig,
        )),
        _ => view().child(render_bot_computer_tab(
            snap,
            status,
            theme,
            bridge.clone(),
            sig,
        )),
    };

    view()
        .w_full()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(hero)
        .child(scroll().flex_1().min_h(px(0.0)).child(body))
}

fn render_bot_details_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;

    // 0. Agent, Provider, Model & Runtime Options card
    let rt_edit_open = sig.runtime_edit_open.get();
    let effective_runtime = resolve_effective_selection(
        snap.runtime_catalog.as_ref(),
        snap.active_bot_runtime
            .as_ref()
            .or(bot.default_runtime.as_ref()),
    );
    let runtime_summary = summarize_runtime(
        snap.runtime_catalog.as_ref(),
        effective_runtime.as_ref(),
        locale,
    );
    let runtime_status = runtime_status_badge(
        snap.active_bot_runtime_state.as_ref(),
        locale,
        theme,
        theme.fg_secondary,
        theme.surface_subtle,
    );

    let mut rt_header_left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(section_header(
            locale.tr("Agent & Model", "Agent 与模型", "Agent 與模型"),
            theme,
        ));
    if let Some((status_txt, status_bg, status_fg)) = runtime_status {
        rt_header_left = rt_header_left.child(badge_pill(status_txt, status_bg, status_fg));
    }

    let mut runtime_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(rt_header_left)
            .child(pill_button(
                if rt_edit_open {
                    locale.tr("Done", "收起", "收合")
                } else {
                    locale.tr("Configure", "配置", "配置")
                },
                if rt_edit_open {
                    None
                } else {
                    Some(icons::cpu())
                },
                if rt_edit_open {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if rt_edit_open {
                    theme.fg
                } else {
                    theme.fg_secondary
                },
                None,
                move || sig.runtime_edit_open.set(!sig.runtime_edit_open.get()),
            )),
    );

    if let Some(err) = snap
        .active_bot_runtime_state
        .as_ref()
        .and_then(|st| st.actionable_error.as_ref())
    {
        let mut msg = err.message.clone();
        if let Some(detail) = err.detail.as_deref()
            && !detail.trim().is_empty()
        {
            msg = format!("{msg} ({detail})");
        }
        runtime_card = runtime_card.child(
            view()
                .w_full()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(with_alpha(theme.danger, 0.11))
                .child(text(msg).text_size(px(11.0)).text_color(theme.danger)),
        );
    }

    let runtime_icon = resolve_runtime_summary_icon(
        &runtime_summary,
        &snap.runtime_agent_icons,
        &snap.runtime_model_icons,
    );
    let mono_color = with_alpha(theme.fg, 0.88);
    let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);
    let rt_rest_bg = theme.surface_subtle;
    let rt_hover_bg = theme.surface_hover;
    let rt_active_bg = with_alpha(theme.fg, if theme.dark { 0.12 } else { 0.07 });

    let mut runtime_trigger = button()
        .on_press(move || sig.runtime_edit_open.set(!sig.runtime_edit_open.get()))
        .w_full()
        .h(px(32.0))
        .px(px(9.0))
        .rounded(px(8.0))
        .bg(if rt_edit_open {
            rt_active_bg
        } else {
            rt_rest_bg
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(if rt_edit_open {
                rt_active_bg
            } else {
                rt_hover_bg
            })
        })
        .child(render_brand_icon(
            runtime_icon,
            icons::sparkles(),
            15.5,
            semantic_blue,
            mono_color,
        ))
        .child(
            text(runtime_summary.provider_model_label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(effort) = runtime_summary.effort_label {
        runtime_trigger = runtime_trigger.child(
            text(effort)
                .flex_shrink_0()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        );
    }
    runtime_trigger = runtime_trigger.child(
        svg(icons::chevron_down())
            .flex_shrink_0()
            .size(px(12.0))
            .text_color(theme.fg_muted),
    );

    let runtime_meta_line = format!(
        "{} · {}",
        runtime_summary.agent_label, runtime_summary.options_summary
    );
    runtime_card = runtime_card.child(runtime_trigger).child(
        text(runtime_meta_line)
            .w_full()
            .text_size(px(11.0))
            .text_color(theme.fg_muted)
            .truncate(),
    );

    // 0.5. Sidebar Tag & Custom Group (collapsible so newcomers aren't greeted
    //      by an empty organization form every time they open Details).
    let current_tag = snap.bot_tags.get(&bot.id).map(String::as_str).unwrap_or("");
    let tag_draft_val = sig.tag_draft.get();
    let tag_dirty = tag_draft_val.trim() != current_tag.trim();
    let has_any_tag_text = !current_tag.trim().is_empty() || !tag_draft_val.trim().is_empty();
    let current_group_id = snap.bot_group_assignments.get(&bot.id).map(String::as_str);
    let current_group_name = current_group_id
        .and_then(|gid| snap.custom_groups.iter().find(|g| g.id == gid))
        .map(|g| g.name.as_str())
        .unwrap_or_else(|| locale.tr("Ungrouped", "未分组", "未分組"));
    let org_open = sig.org_edit_open.get();
    let org_summary = if current_tag.trim().is_empty() {
        current_group_name.to_string()
    } else {
        format!("{} · {current_group_name}", current_tag.trim())
    };

    let b_tag_submit = bridge.clone();
    let bid_tag_submit = bot.id.clone();
    let b_tag_save = bridge.clone();
    let bid_tag_save = bot.id.clone();
    let b_tag_clear = bridge.clone();
    let bid_tag_clear = bot.id.clone();

    let mut tag_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(9.0))
                .bg(theme.input_bg)
                .border_1()
                .border_color(if tag_dirty {
                    theme.border_strong
                } else {
                    theme.border
                })
                .transition_colors()
                .duration(130.0)
                .ease_out()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(svg(icons::tag()).size(px(12.0)).text_color(theme.fg_muted))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(tag_draft_val.clone())
                        .placeholder(locale.tr(
                            "Short tag (e.g. Research, Coding)",
                            "简短标签（如：调研、代码）",
                            "簡短標籤（如：調研、程式）",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .placeholder_color(theme.fg_muted)
                        .selection_color(with_alpha(theme.fg, 0.16))
                        .on_change(move |v: &str| sig.tag_draft.set(v.to_string()))
                        .on_submit(move |v: &str| {
                            let trimmed = v.trim().to_string();
                            sig.tag_synced_value.set(trimmed.clone());
                            sig.tag_draft.set(trimmed.clone());
                            b_tag_submit.send(BotSpaceCommand::SetBotTag {
                                bot_id: bid_tag_submit.clone(),
                                tag: (!trimmed.is_empty()).then_some(trimmed),
                            });
                        }),
                ),
        );

    if tag_dirty {
        let save_val = tag_draft_val.trim().to_string();
        tag_row = tag_row.child(icon_btn(
            icons::check(),
            28.0,
            13.0,
            theme.fg,
            theme.surface_hover,
            None,
            move || {
                sig.tag_synced_value.set(save_val.clone());
                sig.tag_draft.set(save_val.clone());
                b_tag_save.send(BotSpaceCommand::SetBotTag {
                    bot_id: bid_tag_save.clone(),
                    tag: (!save_val.is_empty()).then_some(save_val.clone()),
                });
            },
        ));
    }
    if has_any_tag_text {
        tag_row = tag_row.child(icon_btn(
            icons::x_mark(),
            28.0,
            12.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                sig.tag_synced_value.set(String::new());
                sig.tag_draft.set(String::new());
                b_tag_clear.send(BotSpaceCommand::SetBotTag {
                    bot_id: bid_tag_clear.clone(),
                    tag: None,
                });
            },
        ));
    }

    let mut group_pills = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    {
        let b_ungroup = bridge.clone();
        let bid_ungroup = bot.id.clone();
        group_pills = group_pills.child(choice_pill(
            locale.tr("Ungrouped", "未分组", "未分組"),
            current_group_id.is_none(),
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_ungroup.send(BotSpaceCommand::AssignBotGroup {
                    bot_id: bid_ungroup.clone(),
                    group_id: None,
                });
            },
        ));
    }
    for group in &snap.custom_groups {
        let selected = current_group_id == Some(group.id.as_str());
        let b_assign = bridge.clone();
        let bid_assign = bot.id.clone();
        let gid = group.id.clone();
        group_pills = group_pills.child(choice_pill(
            &group.name,
            selected,
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_assign.send(BotSpaceCommand::AssignBotGroup {
                    bot_id: bid_assign.clone(),
                    group_id: Some(gid.clone()),
                });
            },
        ));
    }

    let new_grp_open = sig.new_group_open.get();
    let mut organization_card = card_box(theme).child(
        button()
            .on_press(move || sig.org_edit_open.set(!sig.org_edit_open.get()))
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(svg(icons::tag()).size(px(13.0)).text_color(theme.fg_muted))
                    .child(section_header(
                        locale.tr("Tag & Group", "标签与分组", "標籤與分組"),
                        theme,
                    )),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        text(org_summary)
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    )
                    .child(
                        svg(if org_open {
                            icons::chevron_up()
                        } else {
                            icons::chevron_down()
                        })
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            ),
    );

    if org_open {
        organization_card = organization_card.child(tag_row).child(
            view()
                .w_full()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Sidebar group", "侧边栏分组", "側邊欄分組"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(pill_button(
                            if new_grp_open {
                                locale.tr("Cancel", "取消", "取消")
                            } else {
                                locale.tr("New group", "新建分组", "新建分組")
                            },
                            if new_grp_open {
                                None
                            } else {
                                Some(icons::folder_plus())
                            },
                            theme.surface_subtle,
                            theme.surface_hover,
                            if new_grp_open {
                                theme.fg_muted
                            } else {
                                theme.fg_secondary
                            },
                            None,
                            move || {
                                let next = !sig.new_group_open.get();
                                sig.new_group_open.set(next);
                                if !next {
                                    sig.new_group_draft.set(String::new());
                                }
                            },
                        )),
                )
                .child(group_pills),
        );
    }

    if org_open && new_grp_open {
        let draft_grp = sig.new_group_draft.get();
        let can_create_grp = !draft_grp.trim().is_empty();
        let b_create_sub = bridge.clone();
        let b_create_btn = bridge.clone();
        let draft_for_btn = draft_grp.clone();
        organization_card = organization_card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border_strong)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .flex_1()
                                .min_w(px(0.0))
                                .value(draft_grp)
                                .placeholder(locale.tr(
                                    "Group name (e.g. Productivity)",
                                    "分组名称（如：生产力）",
                                    "分組名稱（如：生產力）",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .placeholder_color(theme.fg_muted)
                                .on_change(move |v: &str| sig.new_group_draft.set(v.to_string()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_string();
                                    if !trimmed.is_empty() {
                                        b_create_sub.send(BotSpaceCommand::CreateBotGroup {
                                            name: trimmed,
                                        });
                                        sig.new_group_draft.set(String::new());
                                        sig.new_group_open.set(false);
                                    }
                                }),
                        ),
                )
                .child(icon_btn(
                    icons::check(),
                    26.0,
                    12.5,
                    if can_create_grp {
                        theme.fg
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    None,
                    move || {
                        let trimmed = draft_for_btn.trim().to_string();
                        if !trimmed.is_empty() {
                            b_create_btn.send(BotSpaceCommand::CreateBotGroup { name: trimmed });
                            sig.new_group_draft.set(String::new());
                            sig.new_group_open.set(false);
                        }
                    },
                )),
        );
    }

    // 1. Unified Automation card (Look Around + Scheduled Routines)
    let look_enabled = bot.look_around.enabled;
    let b_look = bridge.clone();
    let bid_look = bot.id.clone();
    let form_open = sig.routine_form_open.get();
    let active_routine_count = snap
        .direct_routines
        .iter()
        .filter(|r| r.status == ScheduledTaskStatus::Active)
        .count();

    let mut automation_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(icons::eye())
                                        .size(px(13.0))
                                        .text_color(theme.fg_secondary),
                                )
                                .child(
                                    text(locale.tr("Look Around", "主动巡检", "主動巡檢"))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(
                            text(locale.tr(
                                "Periodically checks workspace activity and highlights what matters.",
                                "定期巡视工作区动态并主动汇报重点。",
                                "定期巡視工作區動態並主動回報重點。",
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(toggle_switch(
                    look_enabled,
                    theme.primary,
                    theme,
                    move || {
                        b_look.send(BotSpaceCommand::SetLookAround {
                            bot_id: bid_look.clone(),
                            enabled: !look_enabled,
                        })
                    },
                )),
        )
        .child(view().w_full().h(px(1.0)).bg(theme.border_subtle))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::clock())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(section_header(
                            locale.tr("Routines", "例行任务", "例行任務"),
                            theme,
                        ))
                        .child(when(
                            move || active_routine_count > 0,
                            move || {
                                badge_pill(
                                    active_routine_count.to_string(),
                                    theme.surface_subtle,
                                    theme.fg_secondary,
                                )
                            },
                        )),
                )
                .child(pill_button(
                    if form_open {
                        locale.tr("Cancel", "取消", "取消")
                    } else {
                        locale.tr("Add", "添加", "新增")
                    },
                    if form_open { None } else { Some(icons::plus()) },
                    theme.surface_subtle,
                    theme.surface_hover,
                    if form_open {
                        theme.fg_muted
                    } else {
                        theme.fg_secondary
                    },
                    None,
                    move || sig.routine_form_open.set(!sig.routine_form_open.get()),
                )),
        );

    if form_open {
        let cur_title = sig.routine_title.get();
        let cur_prompt = sig.routine_prompt.get();
        let cur_preset = sig.routine_preset.get();
        let can_add = !cur_title.trim().is_empty() && !cur_prompt.trim().is_empty();

        let mut presets_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for p in BotRoutinePreset::ALL {
            presets_row = presets_row.child(choice_pill(
                p.label(locale),
                cur_preset == p,
                theme.fg,
                theme.surface_active,
                theme,
                move || sig.routine_preset.set(p),
            ));
        }

        let b_create = bridge.clone();
        let bid_create = bot.id.clone();
        let t_sub = cur_title.clone();
        let p_sub = cur_prompt.clone();

        automation_card = automation_card.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .gap(px(8.0))
                .child(styled_input(
                    cur_title,
                    locale.tr(
                        "Routine name (e.g. Morning briefing)",
                        "任务名称（如：每日早报）",
                        "任務名稱（如：每日早報）",
                    ),
                    theme.fg,
                    theme,
                    false,
                    move |v| sig.routine_title.set(v),
                ))
                .child(styled_input(
                    cur_prompt,
                    locale.tr(
                        "What should this Bot do on each run?",
                        "每次运行时让 Bot 做什么？",
                        "每次執行時讓 Bot 做什麼？",
                    ),
                    theme.fg,
                    theme,
                    true,
                    move |v| sig.routine_prompt.set(v),
                ))
                .child(presets_row)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_end()
                        .child(gradient_button(
                            locale.tr("Create routine", "创建例行任务", "建立例行任務"),
                            None,
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            !can_add,
                            move || {
                                b_create.send(BotSpaceCommand::CreateRoutine {
                                    bot_id: bid_create.clone(),
                                    title: t_sub.trim().to_string(),
                                    prompt: p_sub.trim().to_string(),
                                    preset: cur_preset,
                                });
                                sig.routine_title.set(String::new());
                                sig.routine_prompt.set(String::new());
                                sig.routine_form_open.set(false);
                            },
                        )),
                ),
        );
    }

    if snap.direct_routines.is_empty() && !form_open {
        automation_card = automation_card.child(
            text(locale.tr(
                "No scheduled routines yet — add one here or ask in chat.",
                "暂无定时任务，点右上角添加，或直接在对话里让 Bot 安排。",
                "尚無定時任務，點右上角新增，或直接在對話裡讓 Bot 安排。",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        );
    } else {
        for r in &snap.direct_routines {
            let is_active = r.status == ScheduledTaskStatus::Active;
            let b_tog = bridge.clone();
            let b_del = bridge.clone();
            let bid_t = bot.id.clone();
            let bid_d = bot.id.clone();
            let tid_t = r.id.clone();
            let tid_d = r.id.clone();

            automation_card = automation_card.child(
                view()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(11.0))
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(
                                text(r.title.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(format_schedule_label(&r.schedule, locale))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(toggle_switch(is_active, theme.primary, theme, move || {
                                b_tog.send(BotSpaceCommand::SetRoutinePaused {
                                    bot_id: bid_t.clone(),
                                    task_id: tid_t.clone(),
                                    paused: is_active,
                                })
                            }))
                            .child(icon_btn(
                                icons::trash(),
                                24.0,
                                13.0,
                                theme.fg_muted,
                                with_alpha(theme.danger, 0.14),
                                None,
                                move || {
                                    b_del.send(BotSpaceCommand::DeleteRoutine {
                                        bot_id: bid_d.clone(),
                                        task_id: tid_d.clone(),
                                    })
                                },
                            )),
                    ),
            );
        }
    }

    // 3. Identity & Behavior card with Grok Bot-style progressive disclosure
    let edit_open = sig.profile_edit_open.get();
    let mut profile_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_header(
                locale.tr("Identity & Behavior", "形象与行为", "形象與行為"),
                theme,
            ))
            .child(pill_button(
                if edit_open {
                    locale.tr("Done", "收起", "收合")
                } else {
                    locale.tr("Customize", "自定义", "自訂")
                },
                if edit_open {
                    None
                } else {
                    Some(icons::sliders())
                },
                if edit_open {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if edit_open {
                    theme.fg
                } else {
                    theme.fg_secondary
                },
                None,
                move || sig.profile_edit_open.set(!sig.profile_edit_open.get()),
            )),
    );

    if !edit_open {
        let mut pills = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0))
            .child(badge_pill(
                reply_style_label(bot.reply_style, locale),
                theme.surface_subtle,
                theme.fg_secondary,
            ))
            .child(badge_pill(
                autonomy_label(bot.autonomy_preset, locale),
                theme.surface_subtle,
                theme.fg_secondary,
            ));
        if matches!(bot.execution_policy, BotExecutionPolicy::DelegateCodeWork) {
            pills = pills.child(badge_pill(
                locale.tr("Can delegate code", "可委派代码任务", "可委派程式碼任務"),
                with_alpha(theme.success, 0.12),
                theme.success,
            ));
        }
        profile_card = profile_card.child(pills);
    } else {
        let cur_name = sig.profile_name.get();
        let cur_desc = sig.profile_desc.get();
        let cur_custom = sig.profile_custom_silhouette.get();
        let cur_json_open = sig.profile_json_open.get();
        let cur_json_text = sig.profile_json_text.get();
        let cur_json_err = sig.profile_json_error.get();
        let cur_color = sig.profile_color.get();
        let cur_color_picker_open = sig.profile_color_picker_open.get();
        let cur_reply = sig.profile_reply.get();
        let cur_autonomy = sig.profile_autonomy.get();
        let cur_delegate = sig.profile_delegate.get();

        let mut color_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(7.0));
        for c in ALL_AVATAR_COLORS {
            let p = bot_palette(c, theme.dark);
            let is_sel = cur_color == c;
            color_row = color_row.child(
                button()
                    .on_press(move || sig.profile_color.set(c))
                    .size(px(24.0))
                    .rounded_full()
                    .bg_linear_to_br()
                    .gradient_from(p.grad_from)
                    .gradient_to(p.grad_to)
                    .border_2()
                    .border_color(if is_sel {
                        theme.fg
                    } else if c == BotAvatarColor::Monochrome {
                        with_alpha(theme.fg, 0.22)
                    } else {
                        rgba(0x00000000).into()
                    })
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(|s| s.scale(1.12))
                    .active(|s| s.scale(0.92)),
            );
        }
        color_row = color_row.child(rainbow_color_trigger(
            cur_color,
            cur_color_picker_open,
            theme,
            24.0,
            18.0,
            move || {
                let next = !sig.profile_color_picker_open.with_untracked(|v| *v);
                sig.profile_color_picker_open.set(next);
            },
        ));

        let mut color_section = view().w_full().gap(px(8.0)).child(color_row);
        if cur_color_picker_open {
            color_section = color_section.child(render_color_picker_panel(
                cur_color,
                sig.color_picker,
                locale,
                theme,
                move |picked| sig.profile_color.set(picked),
                move || sig.profile_color_picker_open.set(false),
            ));
        }

        let selected_preset_id = cur_custom.as_ref().map(|c| c.id.clone());
        let preset_carousel = avatar_preset_carousel(
            selected_preset_id,
            cur_color,
            locale,
            theme,
            avatar_clock,
            sig.carousel,
            true,
            move |preset| {
                sig.profile_custom_silhouette.set(Some(preset.spec.clone()));
                sig.profile_color.set(preset.default_color);
                sig.profile_json_error.set(None);
                if sig.profile_json_open.with_untracked(|v| *v) {
                    sig.profile_json_text.set(to_silhouette_json(&preset.spec));
                }
            },
        );

        let template_source = cur_custom.clone().unwrap_or_else(default_bot_silhouette);
        let template_json = to_silhouette_json(&template_source);
        let custom_silhouette_section = {
            let mut wrap = view().w_full().gap(px(6.0));
            wrap = wrap.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr("Custom Silhouette", "自定义剪影", "自訂剪影"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(pill_button(
                        if cur_json_open {
                            locale.tr("Hide JSON", "收起", "收合")
                        } else {
                            locale.tr("JSON", "自定义 JSON", "自訂 JSON")
                        },
                        None,
                        theme.surface_subtle,
                        theme.surface_hover,
                        theme.fg_secondary,
                        None,
                        move || {
                            let next_open = !sig.profile_json_open.get();
                            if next_open && sig.profile_json_text.get().trim().is_empty() {
                                sig.profile_json_text.set(template_json.clone());
                            }
                            sig.profile_json_open.set(next_open);
                        },
                    )),
            );

            if cur_json_open {
                let mut panel = view()
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .gap(px(6.0))
                    .child(styled_input(
                        cur_json_text,
                        "{ \"version\": 1, \"id\": \"custom-bot\", ... }",
                        theme.fg,
                        theme,
                        true,
                        move |raw| {
                            sig.profile_json_text.set(raw.clone());
                            if raw.trim().is_empty() {
                                sig.profile_json_error.set(None);
                                sig.profile_custom_silhouette.set(None);
                            } else {
                                match parse_silhouette_json(&raw) {
                                    Ok(valid) => {
                                        sig.profile_custom_silhouette.set(Some(valid.spec));
                                        sig.profile_json_error.set(None);
                                    }
                                    Err(errs) => {
                                        sig.profile_json_error.set(errs.into_iter().next());
                                    }
                                }
                            }
                        },
                    ));
                if let Some(err) = cur_json_err {
                    panel = panel.child(text(err).text_size(px(10.5)).text_color(theme.danger));
                } else if let Some(spec) = &cur_custom {
                    panel = panel.child(
                        text(format!(
                            "{}: {}",
                            locale.tr("Active", "已生效", "已生效"),
                            spec.name
                        ))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                    );
                }
                wrap = wrap.child(panel);
            }

            wrap
        };

        let mut reply_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for rs in [
            BotReplyStyle::Concise,
            BotReplyStyle::WarmDetailed,
            BotReplyStyle::BulletPoints,
            BotReplyStyle::ChattyBurst,
        ] {
            reply_row = reply_row.child(choice_pill(
                reply_style_label(rs, locale),
                cur_reply == rs,
                theme.fg,
                theme.surface_active,
                theme,
                move || sig.profile_reply.set(rs),
            ));
        }

        let mut autonomy_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for au in [
            BotAutonomyPreset::Cautious,
            BotAutonomyPreset::StandardEngineering,
            BotAutonomyPreset::HighAutonomy,
        ] {
            autonomy_row = autonomy_row.child(choice_pill(
                autonomy_label(au, locale),
                cur_autonomy == au,
                theme.fg,
                theme.surface_active,
                theme,
                move || sig.profile_autonomy.set(au),
            ));
        }

        let b_save = bridge.clone();
        let bid_save = bot.id.clone();
        let save_name = cur_name.clone();
        let save_desc = cur_desc.clone();
        let save_custom = cur_custom.clone();

        profile_card =
            profile_card
                .child(styled_input(
                    cur_name,
                    locale.tr("Bot name", "Bot 名称", "Bot 名稱"),
                    theme.fg,
                    theme,
                    false,
                    move |v| sig.profile_name.set(v),
                ))
                .child(styled_input(
                    cur_desc,
                    locale.tr("Short role description", "简短职责描述", "簡短職責描述"),
                    theme.fg,
                    theme,
                    false,
                    move |v| sig.profile_desc.set(v),
                ))
                .child(preset_carousel)
                .child(color_section)
                .child(custom_silhouette_section)
                .child(
                    view()
                        .w_full()
                        .gap(px(5.0))
                        .child(
                            text(locale.tr("Reply style", "回复风格", "回覆風格"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(reply_row),
                )
                .child(
                    view()
                        .w_full()
                        .gap(px(5.0))
                        .child(
                            text(locale.tr("Autonomy", "自治级别", "自治級別"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(autonomy_row),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Delegate code work", "委派代码任务", "委派程式碼任務"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(toggle_switch(
                            cur_delegate,
                            theme.primary,
                            theme,
                            move || sig.profile_delegate.set(!cur_delegate),
                        )),
                )
                .child(view().w_full().flex_row().justify_end().pt(px(4.0)).child(
                    gradient_button(
                        locale.tr("Save", "保存修改", "儲存變更"),
                        Some(icons::check()),
                        theme.primary,
                        theme.primary_hover,
                        theme.primary_fg,
                        save_name.trim().is_empty(),
                        move || {
                            b_save.send(BotSpaceCommand::UpdateBotProfile {
                                bot_id: bid_save.clone(),
                                name: save_name.trim().to_string(),
                                description: save_desc.trim().to_string(),
                                custom_silhouette: save_custom.clone(),
                                tile_color: cur_color,
                                reply_style: cur_reply,
                                autonomy_preset: cur_autonomy,
                                delegate_code_work: cur_delegate,
                            });
                            sig.profile_color_picker_open.set(false);
                            sig.profile_edit_open.set(false);
                        },
                    ),
                ));
    }

    // 4. Quiet 2-step Delete action at the bottom
    let confirming_del = sig.confirm_delete_bot.get().as_ref() == Some(&bot.id);
    let b_del = bridge.clone();
    let bid_del = bot.id.clone();
    let bid_arm = bot.id.clone();

    let danger_footer = if confirming_del {
        view()
            .w_full()
            .p(px(11.0))
            .rounded(px(13.0))
            .bg(with_alpha(theme.danger, 0.10))
            .gap(px(8.0))
            .child(
                text(locale.tr(
                    "Permanently delete this Bot and its memory?",
                    "确认永久删除此 Bot 及其记忆？",
                    "確認永久刪除此 Bot 及其記憶？",
                ))
                .text_size(px(11.5))
                .text_color(theme.danger),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(pill_button(
                        locale.tr("Confirm delete", "确认删除", "確認刪除"),
                        Some(icons::trash()),
                        theme.danger,
                        theme.danger,
                        theme.danger_fg,
                        None,
                        move || {
                            sig.confirm_delete_bot.set(None);
                            b_del.send(BotSpaceCommand::DeleteBot(bid_del.clone()));
                        },
                    ))
                    .child(pill_button(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        Some(theme.border_subtle),
                        move || sig.confirm_delete_bot.set(None),
                    )),
            )
    } else {
        let b_exp_footer = bridge.clone();
        let bid_exp_footer = bot.id.clone();
        view()
            .w_full()
            .pt(px(4.0))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(pill_button(
                locale.tr("Export Bot", "导出备份", "匯出備份"),
                Some(icons::share_export()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                move || b_exp_footer.send(BotSpaceCommand::ExportBundle(bid_exp_footer.clone())),
            ))
            .child(pill_button(
                locale.tr("Delete Bot", "删除 Bot", "刪除 Bot"),
                Some(icons::trash()),
                with_alpha(theme.danger, 0.07),
                with_alpha(theme.danger, 0.14),
                theme.danger,
                None,
                move || sig.confirm_delete_bot.set(Some(bid_arm.clone())),
            ))
    };

    let now_ms = unix_timestamp_ms();
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let active_session_id = snap.active_session_id_for(&bot.id);
    let home_sessions = snap.topics_for_bot(&bot.id);
    let history_expanded = sig.history_expanded.get();
    let visible_history_limit = if history_expanded {
        home_sessions.len()
    } else {
        4
    };
    let mut history_card = card_box(theme).child({
        let b_new = bridge.clone();
        let bid_new = bot.id.clone();
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Topics", "话题列表", "話題列表"),
                        theme,
                    ))
                    .child(badge_pill(
                        home_sessions.len().to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            )
            .child(pill_button(
                locale.tr("New topic", "新建话题", "新建話題"),
                Some(icons::message_plus()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    b_new.send(BotSpaceCommand::CreateDirectTopic {
                        bot_id: bid_new.clone(),
                        title: None,
                    })
                },
            ))
    });

    if home_sessions.is_empty() {
        history_card = history_card.child(
            text(locale.tr("No topics yet.", "暂无话题。", "暫無話題。"))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    } else {
        let mut list = view().w_full().gap(px(4.0));
        for summary in home_sessions.iter().take(visible_history_limit) {
            let is_current = active_session_id
                .as_ref()
                .is_some_and(|active| active == &summary.session_id);
            let is_archived = summary.archived_at_ms.is_some();
            let primary_label = direct_topic_display_title(summary, &bot.name, locale);
            let (_, secondary_preview) = home_session_display_label(summary, &bot.name, locale);
            let ts_label = format_session_timestamp(summary.updated_at_ms, now_ms, locale);
            let msg_label = format_message_count(summary.message_count, locale);
            let meta_line = format!("{ts_label} · {msg_label}");

            let mut title_line = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(primary_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(if is_current {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_archived {
                            theme.fg_muted
                        } else {
                            theme.fg
                        })
                        .truncate(),
                );
            if summary.is_home {
                title_line = title_line.child(badge_pill(
                    locale.tr("Main", "主话题", "主話題"),
                    theme.surface_subtle,
                    theme.fg_muted,
                ));
            } else if is_archived {
                title_line = title_line.child(badge_pill(
                    locale.tr("Archived", "已归档", "已封存"),
                    theme.surface_subtle,
                    theme.fg_muted,
                ));
            }
            if is_current {
                title_line = title_line.child(badge_pill(
                    locale.tr("Current", "当前", "目前"),
                    with_alpha(pal.accent, 0.16),
                    pal.accent,
                ));
            }

            let mut content_col = view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(title_line);
            if let Some(preview) = secondary_preview {
                content_col = content_col.child(
                    text(preview)
                        .w_full()
                        .text_size(px(11.0))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                );
            }
            content_col = content_col.child(
                text(meta_line)
                    .w_full()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );

            let b_switch = bridge.clone();
            let bid_switch = bot.id.clone();
            let sid_switch = summary.session_id.clone();
            let row_bg = if is_current {
                pal.soft_tint
            } else {
                theme.surface_subtle
            };
            let row_hover = if is_current {
                pal.soft_tint
            } else {
                theme.surface_hover
            };
            let mut row_btn = button()
                .on_press(move || {
                    if !is_current {
                        b_switch.send(BotSpaceCommand::SelectBotTopic {
                            bot_id: bid_switch.clone(),
                            session_id: sid_switch.clone(),
                        });
                    }
                })
                .w_full()
                .min_w(px(0.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(10.0))
                .bg(row_bg)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .transition_all()
                .duration(130.0)
                .hover(move |s| s.bg(row_hover));
            if !is_current {
                row_btn = row_btn.cursor_pointer().active(|s| s.scale(0.985));
            }
            row_btn = row_btn
                .child(if is_current {
                    svg(icons::check())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(pal.accent)
                        .into_element()
                } else {
                    svg(icons::clock())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted)
                        .into_element()
                })
                .child(content_col);
            list = list.child(row_btn);
        }
        history_card = history_card.child(list);

        if home_sessions.len() > 4 {
            let toggle_label = if history_expanded {
                locale.tr("Show less", "收起", "收合").to_string()
            } else {
                locale.tr_fmt(
                    "Show all ({count})",
                    "展开全部（{count}）",
                    "展開全部（{count}）",
                    &[("count", home_sessions.len().to_string())],
                )
            };
            history_card = history_card.child(
                button()
                    .on_press(move || sig.history_expanded.set(!sig.history_expanded.get()))
                    .w_full()
                    .h(px(26.0))
                    .rounded(px(8.0))
                    .items_center()
                    .justify_center()
                    .bg(theme.surface_subtle)
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(toggle_label)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    ),
            );
        }
    }

    let code_family = SharedString::from(snap.appearance.code_font_family_or_default().to_string());
    let local_tz_offset_minutes = local_tz_offset_minutes_at(now_ms);
    let items_expanded = sig.items_expanded.get();
    let waits_expanded = sig.waits_expanded.get();

    let items_card_opt = render_bot_items_card_with_limit(
        status,
        &code_family,
        theme,
        &bridge,
        locale,
        now_ms,
        local_tz_offset_minutes,
        true,
        if items_expanded { None } else { Some(3) },
        Some(Rc::new(move || {
            sig.items_expanded.set(!sig.items_expanded.get())
        })),
    );
    let waits_card_opt = render_bot_waits_card_with_limit(
        status,
        active_session_id.as_ref(),
        home_sessions,
        snap.direct_today_digest.as_ref(),
        &code_family,
        pal,
        theme,
        &bridge,
        locale,
        now_ms,
        local_tz_offset_minutes,
        if waits_expanded { None } else { Some(3) },
        Some(Rc::new(move || {
            sig.waits_expanded.set(!sig.waits_expanded.get())
        })),
    );

    // Look Around `Up Next` proactive suggestions
    let listed_suggestions: Vec<_> = snap
        .direct_suggestions
        .iter()
        .filter(|s| s.status == BotSuggestionStatus::Listed)
        .take(4)
        .cloned()
        .collect();
    let has_activity_zone = items_card_opt.is_some()
        || waits_card_opt.is_some()
        || !listed_suggestions.is_empty()
        || snap.direct_today_digest.is_some();

    let mut details_col = view().w_full().p(px(14.0)).gap(px(10.0));

    // Zone 1: What needs attention / is happening right now
    if has_activity_zone {
        details_col = details_col.child(inspector_group_eyebrow(
            locale.tr("Now & Focus", "当前动态", "目前動態"),
            theme,
        ));
    }

    if let Some(items_card) = items_card_opt {
        details_col = details_col.child(items_card);
    }

    if let Some(waits_card) = waits_card_opt {
        details_col = details_col.child(waits_card);
    }

    if !listed_suggestions.is_empty() {
        let mut sugg_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Up Next", "下一步建议", "下一步建議"),
                    theme,
                ))
                .child(badge_pill(
                    &listed_suggestions.len().to_string(),
                    with_alpha(theme.primary, 0.13),
                    theme.primary,
                )),
        );
        for sugg in listed_suggestions {
            let b_start = bridge.clone();
            let b_dismiss = bridge.clone();
            let bid_start = bot.id.clone();
            let bid_dismiss = bot.id.clone();
            let sid_start = sugg.id.clone();
            let sid_dismiss = sugg.id.clone();
            sugg_card = sugg_card.child(
                view()
                    .w_full()
                    .px(px(9.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .gap(px(5.0))
                    .child(
                        text(sugg.title)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(sugg.detail)
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(5.0))
                            .child(pill_button(
                                locale.tr("Dismiss", "忽略", "忽略"),
                                None,
                                theme.surface_card,
                                theme.surface_hover,
                                theme.fg_muted,
                                Some(theme.border_subtle),
                                move || {
                                    b_dismiss.send(BotSpaceCommand::UpdateSuggestion {
                                        bot_id: bid_dismiss.clone(),
                                        suggestion_id: sid_dismiss.clone(),
                                        status: BotSuggestionStatus::Dismissed,
                                    })
                                },
                            ))
                            .child(pill_button(
                                locale.tr("Start", "开始", "開始"),
                                Some(icons::play()),
                                theme.primary,
                                theme.primary_hover,
                                theme.primary_fg,
                                None,
                                move || {
                                    b_start.send(BotSpaceCommand::UpdateSuggestion {
                                        bot_id: bid_start.clone(),
                                        suggestion_id: sid_start.clone(),
                                        status: BotSuggestionStatus::Started,
                                    })
                                },
                            )),
                    ),
            );
        }
        details_col = details_col.child(sugg_card);
    }

    // Collapsible 24-hour Today Digest (avoids duplicating Follow-ups inline!)
    if let Some(digest) = snap.direct_today_digest.as_ref() {
        let today_open = sig.today_expanded.get();
        let b_ref = bridge.clone();
        let bid_ref = bot.id.clone();
        let mut today_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    button()
                        .on_press(move || sig.today_expanded.set(!sig.today_expanded.get()))
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .child(section_header(
                            locale.tr("Today (24h)", "今日进展", "今日進展"),
                            theme,
                        ))
                        .child(badge_pill(
                            &format!(
                                "{} {}",
                                digest.delivered.len(),
                                locale.tr("done", "已交付", "已交付")
                            ),
                            with_alpha(theme.success, 0.13),
                            theme.success,
                        ))
                        .child(badge_pill(
                            &format!(
                                "{} {}",
                                digest.blockers.len(),
                                locale.tr("blocked", "待处理", "待處理")
                            ),
                            if digest.blockers.is_empty() {
                                theme.surface_subtle
                            } else {
                                with_alpha(theme.warning, 0.14)
                            },
                            if digest.blockers.is_empty() {
                                theme.fg_muted
                            } else {
                                theme.warning
                            },
                        )),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(icon_btn(
                            icons::refresh_cw(),
                            24.0,
                            12.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || {
                                b_ref.send(BotSpaceCommand::RefreshTodayDigest(bid_ref.clone()))
                            },
                        ))
                        .child(icon_btn(
                            if today_open {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            },
                            24.0,
                            12.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || sig.today_expanded.set(!sig.today_expanded.get()),
                        )),
                ),
        );

        if today_open {
            if digest.blockers.is_empty() && digest.delivered.is_empty() {
                today_card = today_card.child(
                    text(locale.tr(
                        "No deliveries or blockers recorded in the last 24 hours.",
                        "过去 24 小时暂无交付或阻塞记录。",
                        "過去 24 小時暫無交付或阻塞記錄。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                );
            } else {
                for entry in digest
                    .blockers
                    .iter()
                    .chain(digest.delivered.iter())
                    .take(6)
                {
                    let dot_color = if entry.is_blocker {
                        theme.warning
                    } else {
                        theme.success
                    };
                    today_card = today_card.child(
                        view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(9.0))
                            .bg(theme.surface_subtle)
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                view()
                                    .size(px(6.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(dot_color),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(1.5))
                                    .child(
                                        text(entry.title.clone())
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        text(entry.summary.clone())
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                    ),
                            ),
                    );
                }
            }
        }
        details_col = details_col.child(today_card);
    }

    // Zone 2: Conversation & Model
    details_col = details_col
        .child(inspector_group_eyebrow(
            locale.tr("Conversation & Model", "对话与模型", "對話與模型"),
            theme,
        ))
        .child(runtime_card)
        .child(history_card);

    // Zone 3: Automation, Preferences & Collaboration
    details_col = details_col
        .child(inspector_group_eyebrow(
            locale.tr("Automation & Preferences", "日常与偏好", "日常與偏好"),
            theme,
        ))
        .child(automation_card)
        .child(profile_card)
        .child(organization_card);

    // Collapsible Peer Bot Collaboration card when >= 2 active bots exist
    let peer_bots: Vec<_> = snap
        .statuses
        .iter()
        .filter(|s| s.bot.id != bot.id && s.bot.archived_at_ms.is_none())
        .map(|s| (s.bot.id.clone(), s.bot.name.clone()))
        .collect();
    if !peer_bots.is_empty() {
        let collab_open = sig.collab_open.get();
        let peer_names_preview = peer_bots
            .iter()
            .take(2)
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        let mut collab_card = card_box(theme).child(
            button()
                .on_press(move || sig.collab_open.set(!sig.collab_open.get()))
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::users())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(section_header(
                            locale.tr("Ask Peer Bot", "协同其他 Bot", "協同其他 Bot"),
                            theme,
                        )),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            text(peer_names_preview)
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        )
                        .child(
                            svg(if collab_open {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(12.0))
                            .text_color(theme.fg_muted),
                        ),
                ),
        );

        if collab_open {
            let selected_peer = sig
                .peer_target_bot
                .get()
                .filter(|id| peer_bots.iter().any(|(pid, _)| pid == id))
                .unwrap_or_else(|| peer_bots[0].0.clone());
            let current_kind = sig.peer_kind.get();
            let peer_msg_val = sig.peer_message.get();

            let mut peer_picker = view().w_full().flex_row().flex_wrap().gap(px(5.0));
            for (pid, pname) in &peer_bots {
                let active = *pid == selected_peer;
                let pid_click = pid.clone();
                peer_picker = peer_picker.child(pill_button(
                    pname.as_str(),
                    None,
                    if active {
                        with_alpha(theme.primary, 0.16)
                    } else {
                        theme.surface_subtle
                    },
                    theme.surface_hover,
                    if active {
                        theme.primary
                    } else {
                        theme.fg_secondary
                    },
                    Some(if active { theme.primary } else { theme.border }),
                    move || sig.peer_target_bot.set(Some(pid_click.clone())),
                ));
            }

            let b_collab = bridge.clone();
            let from_id = bot.id.clone();
            let to_id = selected_peer.clone();
            let msg_submit = peer_msg_val.clone();

            collab_card = collab_card
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(peer_picker)
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(pill_button(
                                    locale.tr("Consult", "咨询", "諮詢"),
                                    None,
                                    if current_kind == BotPeerMessageKind::Consult {
                                        with_alpha(theme.primary, 0.15)
                                    } else {
                                        theme.surface_subtle
                                    },
                                    theme.surface_hover,
                                    if current_kind == BotPeerMessageKind::Consult {
                                        theme.primary
                                    } else {
                                        theme.fg_muted
                                    },
                                    None,
                                    move || sig.peer_kind.set(BotPeerMessageKind::Consult),
                                ))
                                .child(pill_button(
                                    locale.tr("Handoff", "转交", "轉交"),
                                    None,
                                    if current_kind == BotPeerMessageKind::Handoff {
                                        with_alpha(theme.primary, 0.15)
                                    } else {
                                        theme.surface_subtle
                                    },
                                    theme.surface_hover,
                                    if current_kind == BotPeerMessageKind::Handoff {
                                        theme.primary
                                    } else {
                                        theme.fg_muted
                                    },
                                    None,
                                    move || sig.peer_kind.set(BotPeerMessageKind::Handoff),
                                )),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .h(px(30.0))
                                .px(px(8.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .justify_center()
                                .child(
                                    input()
                                        .w_full()
                                        .value(peer_msg_val.clone())
                                        .placeholder(locale.tr(
                                            "Ask or hand off a task…",
                                            "输入要请对方协助或转交的内容…",
                                            "輸入要請對方協助或轉交的內容…",
                                        ))
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.primary)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| {
                                            sig.peer_message.set(v.to_string())
                                        }),
                                ),
                        )
                        .child(pill_button(
                            locale.tr("Send", "发送", "發送"),
                            Some(icons::arrow_up()),
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                let body = msg_submit.trim().to_string();
                                if !body.is_empty() {
                                    b_collab.send(BotSpaceCommand::CollaborateWithBot {
                                        from_bot_id: from_id.clone(),
                                        to_bot_id: to_id.clone(),
                                        kind: current_kind,
                                        message: body,
                                    });
                                    sig.peer_message.set(String::new());
                                }
                            },
                        )),
                );
        }
        details_col = details_col.child(collab_card);
    }

    details_col.child(danger_footer)
}

fn render_bot_library_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);

    let mem = snap.direct_memory.as_ref();
    let lines = mem.map(|m| m.global_lines).unwrap_or(0);
    let max_lines = mem.map(|m| m.global_max_lines.max(1)).unwrap_or(200);
    let bytes = mem.map(|m| m.global_bytes).unwrap_or(0);
    let fill_ratio = (lines as f32 / max_lines as f32).clamp(0.0, 1.0);
    let forget_open = sig.forget_open.get();

    let b_mem = bridge.clone();
    let bid_mem = bot.id.clone();
    let b_tidy = bridge.clone();
    let bid_tidy = bot.id.clone();
    let b_soul = bridge.clone();
    let bid_soul = bot.id.clone();
    let b_new_topic = bridge.clone();
    let bid_new_topic = bot.id.clone();
    let forget_val = sig.forget_query.get();
    let b_forget = bridge.clone();
    let bid_forget = bot.id.clone();
    let forget_submit = forget_val.clone();

    let capacity_caption = locale.tr_fmt(
        "{lines} / {max} entries · {size}",
        "已记录 {lines} / {max} 条 · {size}",
        "已記錄 {lines} / {max} 條 · {size}",
        &[
            ("lines", lines.to_string()),
            ("max", max_lines.to_string()),
            ("size", format_bytes(bytes as u64)),
        ],
    );

    let mut memory_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::book_open())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        )
                        .child(
                            text(locale.tr("Long-term Memory", "长期记忆", "長期記憶"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill(
                            "MEMORY.md",
                            theme.surface_subtle,
                            theme.fg_muted,
                        )),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(pill_button(
                            locale.tr("Tidy", "整理", "整理"),
                            Some(icons::sparkles()),
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || b_tidy.send(BotSpaceCommand::RunTidyUp(bid_tidy.clone())),
                        ))
                        .child(pill_button(
                            locale.tr("Edit", "编辑", "編輯"),
                            Some(icons::edit_pencil()),
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg,
                            Some(theme.border),
                            move || b_mem.send(BotSpaceCommand::OpenGlobalMemory(bid_mem.clone())),
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(5.0))
                .rounded_full()
                .bg(theme.pill_track)
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .w(percentage(fill_ratio))
                        .rounded_full()
                        .bg(pal.accent),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(capacity_caption)
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    button()
                        .on_press(move || sig.forget_open.set(!sig.forget_open.get()))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(if forget_open {
                                locale.tr("Hide forget", "收起遗忘", "收合遺忘")
                            } else {
                                locale.tr("Forget keyword", "按关键词遗忘", "按關鍵詞遺忘")
                            })
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                        ),
                ),
        );

    if forget_open {
        memory_card = memory_card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(29.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .justify_center()
                        .child(
                            input()
                                .w_full()
                                .value(forget_val.clone())
                                .placeholder(locale.tr(
                                    "Enter keyword to forget…",
                                    "输入想让 Bot 忘掉的关键词…",
                                    "輸入想讓 Bot 忘掉的關鍵詞…",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| sig.forget_query.set(v.to_string())),
                        ),
                )
                .child(pill_button(
                    locale.tr("Forget", "遗忘", "遺忘"),
                    Some(icons::trash()),
                    with_alpha(theme.danger, 0.09),
                    with_alpha(theme.danger, 0.16),
                    theme.danger,
                    None,
                    move || {
                        let q = forget_submit.trim().to_string();
                        if !q.is_empty() {
                            b_forget.send(BotSpaceCommand::ForgetMemory {
                                bot_id: bid_forget.clone(),
                                scope: BotMemoryScope::Global,
                                topic: None,
                                query: q,
                            });
                            sig.forget_query.set(String::new());
                            sig.forget_open.set(false);
                        }
                    },
                )),
        );
    }

    let has_drift = mem.is_some_and(|m| m.soul_drift.is_some());
    let soul_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::sparkles())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        )
                        .child(
                            text(locale.tr("Personality & Principles", "性格与原则", "性格與原則"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill("SOUL.md", theme.surface_subtle, theme.fg_muted))
                        .child(when(
                            move || has_drift,
                            move || {
                                badge_pill(
                                    locale.tr("Drifted", "有差异", "有差異"),
                                    with_alpha(theme.warning, 0.14),
                                    theme.warning,
                                )
                            },
                        )),
                )
                .child(pill_button(
                    locale.tr("Edit", "编辑", "編輯"),
                    Some(icons::edit_pencil()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border),
                    move || b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone())),
                )),
        )
        .child(
            text(locale.tr(
                "Defines how this Bot speaks, collaborates, and makes decisions.",
                "定义这个 Bot 的说话风格、工作习惯与协作边界。",
                "定義這個 Bot 的說話風格、工作習慣與協作邊界。",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        );

    // Topic notes
    let topic_count = mem.map(|m| m.topic_files.len()).unwrap_or(0);
    let mut topics_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Topic Notes", "主题笔记", "主題筆記"),
                        theme,
                    ))
                    .child(when(
                        move || topic_count > 0,
                        move || {
                            badge_pill(
                                topic_count.to_string(),
                                theme.surface_subtle,
                                theme.fg_muted,
                            )
                        },
                    )),
            )
            .child(pill_button(
                locale.tr("New", "新建", "新建"),
                Some(icons::plus()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                move || b_new_topic.send(BotSpaceCommand::NewTopicNote(bid_new_topic.clone())),
            )),
    );

    if let Some(m) = mem {
        if m.topic_files.is_empty() {
            topics_card = topics_card.child(
                text(locale.tr(
                    "Save project notes or playbooks here — the Bot reads them automatically.",
                    "按项目或领域沉淀长期参考资料，对话时 Bot 会自动查阅。",
                    "按專案或領域沉澱長期參考資料，對話時 Bot 會自動查閱。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        } else {
            for topic in &m.topic_files {
                let b_t = bridge.clone();
                let bid = bot.id.clone();
                let slug = topic.slug.clone();
                let title = topic.title.clone();
                let lines_label = locale.tr_fmt(
                    "{n} lines",
                    "{n} 行",
                    "{n} 行",
                    &[("n", topic.lines.to_string())],
                );
                topics_card = topics_card.child(
                    button()
                        .on_press(move || {
                            b_t.send(BotSpaceCommand::OpenTopicMemory {
                                bot_id: bid.clone(),
                                slug: slug.clone(),
                                title: title.clone(),
                            })
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.985))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(icons::file_text())
                                        .size(px(13.0))
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(topic.title.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(lines_label)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            }
        }
    }

    // Memory consolidation (previously geeky "Cross-Session DREAM")
    let b_dry = bridge.clone();
    let bid_dry = bot.id.clone();
    let b_apply = bridge.clone();
    let bid_apply = bot.id.clone();

    let mut dream_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Memory Consolidation", "历史记忆整理", "歷史記憶整理"),
                    theme,
                )),
        )
        .child(
            text(locale.tr(
                "Review past conversations and extract reusable preferences into long-term memory.",
                "回顾过往人工对话，自动提炼值得长期记住的偏好与经验。",
                "回顧過往人工對話，自動提煉值得長期記住的偏好與經驗。",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(pill_button(
                    locale.tr("Preview", "预览候选", "預覽候選"),
                    Some(icons::sparkles()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border),
                    move || {
                        b_dry.send(BotSpaceCommand::RunDream {
                            bot_id: bid_dry.clone(),
                            dry_run: true,
                        })
                    },
                ))
                .child(pill_button(
                    locale.tr("Consolidate", "提炼并写入", "提煉並寫入"),
                    None,
                    pal.soft_tint,
                    with_alpha(pal.accent, 0.22),
                    pal.accent,
                    Some(with_alpha(pal.accent, 0.30)),
                    move || {
                        b_apply.send(BotSpaceCommand::RunDream {
                            bot_id: bid_apply.clone(),
                            dry_run: false,
                        })
                    },
                )),
        );

    if let Some(report) = &snap.direct_dream_report {
        let report_line = locale.tr_fmt(
            "Scanned {s} sessions · {c} candidates · {a} applied",
            "已扫描 {s} 个会话 · {c} 条候选 · 已写入 {a} 条",
            "已掃描 {s} 個會話 · {c} 條候選 · 已寫入 {a} 條",
            &[
                ("s", report.scanned_session_count.to_string()),
                ("c", report.candidates.len().to_string()),
                ("a", report.applied_count.to_string()),
            ],
        );
        dream_card = dream_card.child(
            view()
                .w_full()
                .p(px(9.0))
                .rounded(px(10.0))
                .bg(theme.surface_subtle)
                .child(
                    text(report_line)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    let mut library_col = view()
        .w_full()
        .p(px(14.0))
        .gap(px(10.0))
        .child(inspector_group_eyebrow(
            locale.tr("Core Memory", "核心记忆", "核心記憶"),
            theme,
        ))
        .child(memory_card)
        .child(soul_card)
        .child(topics_card)
        .child(inspector_group_eyebrow(
            locale.tr("Maintenance & History", "整理与记录", "整理與記錄"),
            theme,
        ))
        .child(dream_card);

    if let Some(mem) = &snap.direct_memory {
        let undoable: Vec<_> = mem
            .recent_journal
            .iter()
            .rev()
            .filter(|entry| !entry.undone)
            .take(8)
            .cloned()
            .collect();
        if !undoable.is_empty() {
            let journal_expanded = sig.journal_expanded.get();
            let visible_limit = if journal_expanded { undoable.len() } else { 3 };
            let total_count = undoable.len();
            let mut journal_card = card_box(theme).child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_header(
                        locale.tr("Recent Memory Changes", "最近记忆变更", "最近記憶變更"),
                        theme,
                    ))
                    .child(badge_pill(
                        &total_count.to_string(),
                        theme.surface_subtle,
                        theme.fg_secondary,
                    )),
            );
            for entry in undoable.into_iter().take(visible_limit) {
                let b_undo = bridge.clone();
                let bid_undo = bot.id.clone();
                let jid_undo = entry.id.clone();
                let raw_summary = if entry.summary.trim().is_empty() {
                    entry.target_file.clone()
                } else {
                    entry.summary.clone()
                };
                let title_text = clean_journal_summary(&raw_summary);
                let (action_label, action_bg, action_fg) =
                    humanize_memory_journal_action(&entry.action, locale, theme);
                journal_card = journal_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(4.0))
                                .child(view().flex_row().items_center().child(badge_pill(
                                    action_label,
                                    action_bg,
                                    action_fg,
                                )))
                                .child(
                                    text(title_text)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_secondary)
                                        .truncate(),
                                ),
                        )
                        .child(pill_button(
                            locale.tr("Undo", "撤销", "復原"),
                            Some(icons::undo_ccw()),
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || {
                                b_undo.send(BotSpaceCommand::UndoMemory {
                                    bot_id: bid_undo.clone(),
                                    journal_id: jid_undo.clone(),
                                })
                            },
                        )),
                );
            }
            if total_count > 3 {
                let toggle_label = if journal_expanded {
                    locale.tr("Show less", "收起", "收合").to_string()
                } else {
                    locale.tr_fmt(
                        "Show all ({count})",
                        "展开全部（{count}）",
                        "展開全部（{count}）",
                        &[("count", total_count.to_string())],
                    )
                };
                journal_card =
                    journal_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                        sig.journal_expanded.set(!sig.journal_expanded.get())
                    }));
            }
            library_col = library_col.child(journal_card);
        }
    }

    library_col
}

fn render_bot_computer_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;

    let home_dir = snap
        .direct_memory
        .as_ref()
        .map(|m| m.home_dir.clone())
        .unwrap_or_default();
    let host_env_card =
        render_bot_host_environment_card(snap, status, home_dir, theme, bridge.clone(), sig);

    // Authorized real user projects (authorized first, collapsible overflow)
    let authorized_count = snap
        .projects
        .iter()
        .filter(|p| bot.allowed_project_ids.contains(&p.id))
        .count();
    let total_projects = snap.projects.len();
    let projects_expanded = sig.projects_expanded.get();
    let mut sorted_projects: Vec<_> = snap.projects.iter().collect();
    sorted_projects.sort_by_key(|p| {
        (
            !bot.allowed_project_ids.contains(&p.id),
            p.name.to_lowercase(),
        )
    });
    let visible_projects_limit = if projects_expanded {
        sorted_projects.len()
    } else {
        (authorized_count + 2).max(3).min(sorted_projects.len())
    };
    let hidden_projects_count = sorted_projects.len().saturating_sub(visible_projects_limit);

    let proj_count_label = if total_projects == 0 {
        "0".to_string()
    } else {
        locale.tr_fmt(
            "{a}/{t} allowed",
            "已授权 {a}/{t}",
            "已授權 {a}/{t}",
            &[
                ("a", authorized_count.to_string()),
                ("t", total_projects.to_string()),
            ],
        )
    };
    let mut proj_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::folder())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Project Access", "可访问的项目", "可存取的專案"),
                        theme,
                    )),
            )
            .child(badge_pill(
                proj_count_label,
                if authorized_count > 0 {
                    with_alpha(theme.success, 0.13)
                } else {
                    theme.surface_subtle
                },
                if authorized_count > 0 {
                    theme.success
                } else {
                    theme.fg_muted
                },
            )),
    );

    if sorted_projects.is_empty() {
        proj_card = proj_card.child(
            text(locale.tr(
                "No repositories added yet.",
                "尚未添加任何代码仓库。",
                "尚未新增任何程式碼儲存庫。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    } else {
        for proj in sorted_projects.iter().take(visible_projects_limit) {
            let granted = bot.allowed_project_ids.contains(&proj.id);
            let b_p = bridge.clone();
            let bid = bot.id.clone();
            let pid = proj.id.clone();
            proj_card = proj_card.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(if granted {
                        theme.surface_subtle
                    } else {
                        rgba(0x00000000).into()
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(1.5))
                            .child(
                                text(proj.name.clone())
                                    .text_size(px(12.5))
                                    .font_weight(if granted {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(shorten_display_path(&proj.root_path))
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(toggle_switch(granted, theme.primary, theme, move || {
                        b_p.send(BotSpaceCommand::ToggleProjectAccess {
                            bot_id: bid.clone(),
                            project_id: pid.clone(),
                            grant: !granted,
                        })
                    })),
            );
        }
        if hidden_projects_count > 0
            || projects_expanded && total_projects > (authorized_count + 2).max(3)
        {
            let toggle_label = if projects_expanded {
                locale
                    .tr("Show fewer projects", "收起未授权项目", "收合未授權專案")
                    .to_string()
            } else {
                locale.tr_fmt(
                    "Manage {count} more projects",
                    "管理其余 {count} 个项目",
                    "管理其餘 {count} 個專案",
                    &[("count", hidden_projects_count.to_string())],
                )
            };
            proj_card = proj_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                sig.projects_expanded.set(!sig.projects_expanded.get())
            }));
        }
    }

    // Collapsible Home Workspace files browser
    let cur_dir = snap.workspace_dir.clone();
    let parent_dir = std::path::Path::new(&cur_dir)
        .parent()
        .map(|p| p.to_string_lossy().to_string());
    let home_root = snap
        .direct_memory
        .as_ref()
        .map(|m| m.home_dir.clone())
        .unwrap_or_default();
    let can_go_up = !cur_dir.is_empty()
        && cur_dir != home_root
        && parent_dir
            .as_deref()
            .is_some_and(|p| p.starts_with(&home_root));

    let b_up = bridge.clone();
    let bid_up = bot.id.clone();
    let files_expanded = sig.files_expanded.get();
    let file_count = snap.workspace_files.len();

    let mut files_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                button()
                    .on_press(move || sig.files_expanded.set(!sig.files_expanded.get()))
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .child(
                        svg(icons::file_text())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Home Workspace", "工作区文件", "工作區檔案"),
                        theme,
                    ))
                    .child(badge_pill(
                        file_count.to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(when(
                        move || files_expanded && can_go_up,
                        move || {
                            let b = b_up.clone();
                            let bid = bid_up.clone();
                            let up = parent_dir.clone().unwrap_or_default();
                            pill_button(
                                locale.tr("Up", "上级", "上層"),
                                Some(icons::chevron_left()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_secondary,
                                Some(theme.border_subtle),
                                move || {
                                    b.send(BotSpaceCommand::BrowseWorkspaceDir {
                                        bot_id: bid.clone(),
                                        path: up.clone(),
                                    })
                                },
                            )
                        },
                    ))
                    .child(icon_btn(
                        if files_expanded {
                            icons::chevron_up()
                        } else {
                            icons::chevron_down()
                        },
                        24.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || sig.files_expanded.set(!sig.files_expanded.get()),
                    )),
            ),
    );

    if files_expanded {
        if snap.workspace_files.is_empty() {
            files_card = files_card.child(
                text(locale.tr("Empty folder", "空目录", "空目錄"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        } else {
            for item in &snap.workspace_files {
                let b_f = bridge.clone();
                let bid = bot.id.clone();
                let path = item.path.clone();
                let is_dir = item.is_dir;

                files_card = files_card.child(
                    button()
                        .on_press(move || {
                            if is_dir {
                                b_f.send(BotSpaceCommand::BrowseWorkspaceDir {
                                    bot_id: bid.clone(),
                                    path: path.clone(),
                                });
                            } else {
                                b_f.send(BotSpaceCommand::PreviewWorkspaceFile {
                                    bot_id: bid.clone(),
                                    path: path.clone(),
                                });
                            }
                        })
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(9.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.985))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(if is_dir {
                                        icons::folder()
                                    } else {
                                        icons::file_text()
                                    })
                                    .size(px(13.5))
                                    .text_color(if is_dir {
                                        theme.fg_secondary
                                    } else {
                                        theme.fg_muted
                                    }),
                                )
                                .child(
                                    text(item.name.clone())
                                        .text_size(px(12.0))
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(if is_dir {
                                String::new()
                            } else {
                                format_bytes(item.size_bytes)
                            })
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                );
            }
        }
    }

    let mut container = view().w_full().p(px(14.0)).gap(px(10.0));

    let active_remote_workers: Vec<&vibex_core::BotRemoteDelegationRecord> = snap
        .remote_delegations
        .iter()
        .filter(|d| d.delegation_kind == BotRemoteDelegationKind::Worker && !d.status.is_terminal())
        .collect();
    let mut collab_traces: Vec<&vibex_core::BotRemoteDelegationRecord> = snap
        .remote_delegations
        .iter()
        .filter(|d| d.delegation_kind.is_peer_collaboration() || d.trace_id.is_some())
        .collect();
    collab_traces.sort_by_key(|d| std::cmp::Reverse(d.updated_at_ms));
    collab_traces.truncate(6);

    let has_active_work = !status.managed_sessions.is_empty()
        || !status.active_workers.is_empty()
        || !active_remote_workers.is_empty()
        || !collab_traces.is_empty();
    if has_active_work {
        container = container.child(inspector_group_eyebrow(
            locale.tr("Active Work", "协作任务", "協作任務"),
            theme,
        ));
    }

    if !status.managed_sessions.is_empty() {
        let pal = bot_palette(bot.avatar.tile_color, theme.dark);
        let managed_expanded = sig.managed_expanded.get();
        let mut sorted: Vec<_> = status.managed_sessions.iter().collect();
        sorted.sort_by_key(|m| {
            let rank = match m.custody_state {
                BotManagedSessionState::Controlled => 0_u8,
                BotManagedSessionState::PausedByHuman => 1_u8,
                BotManagedSessionState::Released => 2_u8,
            };
            (rank, std::cmp::Reverse(m.updated_at_ms))
        });
        let total_managed = sorted.len();
        let visible_managed = if managed_expanded { total_managed } else { 3 };

        let mut managed_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr(
                        "Managed Project Sessions",
                        "托管的项目会话",
                        "託管的專案會話",
                    ),
                    theme,
                ))
                .child(badge_pill(
                    &total_managed.to_string(),
                    pal.soft_tint,
                    pal.accent,
                )),
        );

        for managed in sorted.into_iter().take(visible_managed) {
            let sid_open = managed.session_id.clone();
            let b_open = bridge.clone();
            let is_running = managed.session_state == AgentSessionState::Running;
            let (state_label, state_bg, state_fg, dot_color) = match managed.custody_state {
                BotManagedSessionState::Controlled => (
                    locale.tr("Managed", "托管中", "託管中"),
                    pal.soft_tint,
                    pal.accent,
                    pal.accent,
                ),
                BotManagedSessionState::PausedByHuman => (
                    locale.tr("Paused by you", "已接管暂停", "已接管暫停"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                    theme.warning,
                ),
                BotManagedSessionState::Released => (
                    locale.tr("Released", "已释放", "已釋放"),
                    theme.surface_subtle,
                    theme.fg_muted,
                    theme.fg_muted,
                ),
            };
            let origin_label = match managed.origin {
                BotManagedSessionOrigin::Created => {
                    locale.tr("Created by Bot", "Bot 新建", "Bot 新建")
                }
                BotManagedSessionOrigin::HandedOver => locale.tr("Handed over", "已移交", "已移交"),
            };

            let mut dot = view().size(px(6.5)).rounded_full().bg(dot_color);
            if managed.custody_state == BotManagedSessionState::Controlled && is_running {
                dot = dot.animate_pulse();
            }

            let mut meta_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(managed.project_name.clone())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(badge_pill(
                    origin_label,
                    theme.surface_card,
                    theme.fg_secondary,
                ))
                .child(badge_pill(state_label, state_bg, state_fg));

            if managed.workspace_mode == WorkspaceMode::VibexWorktree {
                let branch_label = managed
                    .branch_name
                    .clone()
                    .unwrap_or_else(|| "worktree".to_string());
                meta_row = meta_row.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(6.0))
                        .bg(theme.surface_card)
                        .child(
                            svg(icons::git_branch())
                                .size(px(10.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(branch_label)
                                .text_size(px(10.5))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                );
            }

            let mut actions_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0));
            match managed.custody_state {
                BotManagedSessionState::Controlled => {
                    let b_rel = bridge.clone();
                    let bid_rel = bot.id.clone();
                    let sid_rel = managed.session_id.clone();
                    actions_row = actions_row.child(pill_button(
                        locale.tr("Release", "释放托管", "釋放託管"),
                        None,
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        Some(theme.border_subtle),
                        move || {
                            b_rel.send(BotSpaceCommand::ReleaseManagedSession {
                                bot_id: bid_rel.clone(),
                                session_id: sid_rel.clone(),
                            })
                        },
                    ));
                }
                BotManagedSessionState::PausedByHuman => {
                    let b_res = bridge.clone();
                    let bid_res = bot.id.clone();
                    let sid_res = managed.session_id.clone();
                    let b_rel = bridge.clone();
                    let bid_rel = bot.id.clone();
                    let sid_rel = managed.session_id.clone();
                    actions_row = actions_row
                        .child(pill_button(
                            locale.tr("Resume", "恢复托管", "恢復託管"),
                            Some(icons::play()),
                            pal.soft_tint,
                            theme.surface_hover,
                            pal.accent,
                            None,
                            move || {
                                b_res.send(BotSpaceCommand::ResumeManagedSession {
                                    bot_id: bid_res.clone(),
                                    session_id: sid_res.clone(),
                                })
                            },
                        ))
                        .child(pill_button(
                            locale.tr("End", "结束托管", "結束託管"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_muted,
                            Some(theme.border_subtle),
                            move || {
                                b_rel.send(BotSpaceCommand::ReleaseManagedSession {
                                    bot_id: bid_rel.clone(),
                                    session_id: sid_rel.clone(),
                                })
                            },
                        ));
                }
                BotManagedSessionState::Released => {}
            }

            managed_card = managed_card.child(
                view()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .gap(px(6.0))
                    .child(
                        button()
                            .on_press(move || {
                                b_open.send(BotSpaceCommand::OpenWorkerSession(sid_open.clone()))
                            })
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.84))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(dot)
                                    .child(
                                        text(managed.title.clone())
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(meta_row)
                    .child(actions_row),
            );
        }

        if total_managed > 3 {
            let toggle_label = if managed_expanded {
                locale.tr("Show less", "收起", "收合").to_string()
            } else {
                locale.tr_fmt(
                    "Show all ({count})",
                    "展开全部（{count}）",
                    "展開全部（{count}）",
                    &[("count", total_managed.to_string())],
                )
            };
            managed_card =
                managed_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                    sig.managed_expanded.set(!sig.managed_expanded.get())
                }));
        }

        container = container.child(managed_card);
    }

    if !status.active_workers.is_empty() {
        let mut workers_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Background Tasks", "进行中的后台任务", "進行中的後台任務"),
                    theme,
                ))
                .child(badge_pill(
                    &status.active_workers.len().to_string(),
                    with_alpha(theme.success, 0.13),
                    theme.success,
                )),
        );
        for worker in &status.active_workers {
            let child_sid = worker.child_session_id.clone();
            let b_w = bridge.clone();
            let row = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    view()
                        .size(px(6.5))
                        .rounded_full()
                        .bg(theme.success)
                        .animate_pulse(),
                )
                .child(
                    svg(icons::terminal())
                        .size(px(13.0))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(worker.title.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                );
            if let Some(sid) = child_sid {
                workers_card = workers_card.child(
                    button()
                        .on_press(move || b_w.send(BotSpaceCommand::OpenWorkerSession(sid.clone())))
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.985))
                        .child(row)
                        .child(
                            svg(icons::chevron_right())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            } else {
                workers_card = workers_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .child(row),
                );
            }
        }
        container = container.child(workers_card);
    }

    if !active_remote_workers.is_empty() {
        let mut remote_workers_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Remote Tasks", "远程后台任务", "遠端後台任務"),
                    theme,
                ))
                .child(badge_pill(
                    &active_remote_workers.len().to_string(),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )),
        );
        for deleg in active_remote_workers {
            let instance_label = deleg
                .instance_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&deleg.instance_id);
            let (status_label, status_bg, status_fg, dot_color, pulse) = match deleg.status {
                BotRemoteDelegationStatus::Dispatching => (
                    locale.tr("Dispatching", "派发中", "派發中"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                    theme.fg_muted,
                    true,
                ),
                BotRemoteDelegationStatus::Running => (
                    locale.tr("Running", "运行中", "執行中"),
                    with_alpha(theme.success, 0.14),
                    theme.success,
                    theme.success,
                    true,
                ),
                BotRemoteDelegationStatus::BlockedApproval => (
                    locale.tr("Needs approval", "待审批", "待審批"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                    theme.warning,
                    true,
                ),
                BotRemoteDelegationStatus::Disconnected => (
                    locale.tr("Disconnected", "已断连", "已斷線"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                    theme.warning,
                    false,
                ),
                BotRemoteDelegationStatus::Completed => (
                    locale.tr("Completed", "已完成", "已完成"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                    theme.success,
                    false,
                ),
                BotRemoteDelegationStatus::Failed => (
                    locale.tr("Failed", "失败", "失敗"),
                    with_alpha(theme.danger, 0.14),
                    theme.danger,
                    theme.danger,
                    false,
                ),
                BotRemoteDelegationStatus::Canceled => (
                    locale.tr("Canceled", "已取消", "已取消"),
                    theme.surface_subtle,
                    theme.fg_muted,
                    theme.fg_muted,
                    false,
                ),
            };
            let mut dot = view().size(px(6.5)).rounded_full().bg(dot_color);
            if pulse {
                dot = dot.animate_pulse();
            }
            let title_text = deleg
                .title
                .clone()
                .unwrap_or_else(|| locale.tr("Remote task", "远程任务", "遠端任務").to_string());
            let mut top_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(dot)
                .child(
                    text(title_text)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                );
            if deleg.remote_session_id.is_some() {
                top_row = top_row.child(
                    svg(icons::chevron_right())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                );
            }
            let badges_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(badge_pill(
                    &format!("@{instance_label}"),
                    theme.surface_card,
                    theme.fg_secondary,
                ))
                .child(badge_pill(status_label, status_bg, status_fg));
            if let Some(remote_sid) = deleg.remote_session_id.clone() {
                let b_open = bridge.clone();
                let iid_open = deleg.instance_id.clone();
                remote_workers_card = remote_workers_card.child(
                    button()
                        .on_press(move || {
                            b_open.send(BotSpaceCommand::OpenRemoteDelegation {
                                instance_id: iid_open.clone(),
                                remote_session_id: remote_sid.clone(),
                            })
                        })
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .gap(px(5.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(top_row)
                        .child(badges_row),
                );
            } else {
                remote_workers_card = remote_workers_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .gap(px(5.0))
                        .child(top_row)
                        .child(badges_row),
                );
            }
        }
        container = container.child(remote_workers_card);
    }

    if !collab_traces.is_empty() {
        let mut traces_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Collaboration Traces", "跨设备协作记录", "跨裝置協作記錄"),
                    theme,
                ))
                .child(badge_pill(
                    &collab_traces.len().to_string(),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )),
        );
        for trace in collab_traces {
            let instance_label = trace
                .instance_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&trace.instance_id);
            let target_label = trace
                .target_bot_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| trace.target_bot_id.as_ref().map(|id| id.as_str()))
                .unwrap_or("Bot");
            let kind_label = match trace.delegation_kind {
                BotRemoteDelegationKind::PeerHandoff => locale.tr("Handoff", "移交", "移交"),
                BotRemoteDelegationKind::PeerConsult => locale.tr("Consult", "咨询", "諮詢"),
                BotRemoteDelegationKind::PeerStatus => locale.tr("Status", "同步", "同步"),
                BotRemoteDelegationKind::Worker => locale.tr("Task", "任务", "任務"),
            };
            let (status_label, status_bg, status_fg) = match trace.status {
                BotRemoteDelegationStatus::Dispatching => (
                    locale.tr("Dispatching", "派发中", "派發中"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                ),
                BotRemoteDelegationStatus::Running => (
                    locale.tr("Running", "进行中", "進行中"),
                    with_alpha(theme.success, 0.14),
                    theme.success,
                ),
                BotRemoteDelegationStatus::BlockedApproval => (
                    locale.tr("Needs approval", "待审批", "待審批"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                ),
                BotRemoteDelegationStatus::Disconnected => (
                    locale.tr("Reconciling", "待恢复", "待恢復"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                ),
                BotRemoteDelegationStatus::Completed => (
                    locale.tr("Completed", "已完成", "已完成"),
                    with_alpha(theme.success, 0.12),
                    theme.success,
                ),
                BotRemoteDelegationStatus::Failed => (
                    locale.tr("Failed", "失败", "失敗"),
                    with_alpha(theme.danger, 0.14),
                    theme.danger,
                ),
                BotRemoteDelegationStatus::Canceled => (
                    locale.tr("Canceled", "已取消", "已取消"),
                    theme.surface_subtle,
                    theme.fg_muted,
                ),
            };
            let elapsed_ms = (trace.updated_at_ms - trace.created_at_ms).max(0);
            let duration_label = if elapsed_ms < 1_000 {
                format!("{elapsed_ms}ms")
            } else if elapsed_ms < 60_000 {
                format!("{:.1}s", elapsed_ms as f64 / 1_000.0)
            } else {
                let total_s = elapsed_ms / 1_000;
                format!("{}m {}s", total_s / 60, total_s % 60)
            };
            let detail_text = trace
                .summary
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| trace.title.as_deref().filter(|s| !s.trim().is_empty()));
            let meta_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(badge_pill(
                    kind_label,
                    theme.surface_card,
                    theme.fg_secondary,
                ))
                .child(badge_pill(status_label, status_bg, status_fg))
                .child(badge_pill(
                    &duration_label,
                    theme.surface_card,
                    theme.fg_muted,
                ));
            let mut row_box = view()
                .w_full()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(10.0))
                .bg(theme.surface_subtle)
                .gap(px(4.5))
                .child(
                    text(format!("{} → {} @{instance_label}", bot.name, target_label))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(meta_row);
            if let Some(summary) = detail_text {
                row_box = row_box.child(
                    text(summary.to_string())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            }
            traces_card = traces_card.child(row_box);
        }
        container = container.child(traces_card);
    }

    let live_copilot_card = render_bot_live_copilot_card(snap, status, theme, bridge.clone(), sig);

    let device_stage_card = render_bot_device_stage_card(snap, bot, theme, bridge.clone());

    container = container
        .child(inspector_group_eyebrow(
            locale.tr(
                "Bot SayGo & Device",
                "Bot SayGo 与本机环境",
                "Bot SayGo 與本機環境",
            ),
            theme,
        ))
        .child(live_copilot_card)
        .child(device_stage_card)
        .child(host_env_card)
        .child(inspector_group_eyebrow(
            locale.tr(
                "Projects & Remote Access",
                "项目与设备权限",
                "專案與裝置權限",
            ),
            theme,
        ))
        .child(proj_card);

    if !snap.peer_instances.is_empty() || !snap.remote_grants.is_empty() {
        let expanded_peers = sig.expanded_remote_peers.get();
        let mut remote_card = card_box(theme)
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                svg(icons::server())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(section_header(
                                locale.tr("Remote Devices", "远程设备权限", "遠端裝置權限"),
                                theme,
                            )),
                    )
                    .child(badge_pill(
                        snap.peer_instances.len().to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            )
            .child(
                text(locale.tr(
                    "Expand a connected device to grant project or Bot collaboration access.",
                    "点击下方远程设备展开配置，授权该 Bot 访问远程项目或跨设备协作。",
                    "點擊下方遠端裝置展開設定，授權該 Bot 存取遠端專案或跨裝置協作。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );

        for peer in &snap.peer_instances {
            let peer_expanded = expanded_peers.contains(&peer.instance_id);
            let peer_grant_count = snap
                .remote_grants
                .iter()
                .filter(|g| g.bot_id == bot.id && g.instance_id == peer.instance_id)
                .count();

            let worker_grant = snap.remote_grants.iter().find(|g| {
                g.bot_id == bot.id
                    && g.instance_id == peer.instance_id
                    && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                    && g.target_id.is_none()
            });
            let worker_granted = worker_grant.is_some();
            let worker_grant_id = worker_grant.map(|g| g.id.clone());
            let worker_allow_mutation = worker_grant.map(|g| g.allow_code_mutation).unwrap_or(true);

            let peer_bot_grant = snap.remote_grants.iter().find(|g| {
                g.bot_id == bot.id
                    && g.instance_id == peer.instance_id
                    && g.grant_kind == BotRemoteGrantKind::PeerBot
                    && g.target_id.is_none()
            });
            let peer_bot_granted = peer_bot_grant.is_some();
            let peer_bot_grant_id = peer_bot_grant.map(|g| g.id.clone());

            let caps_known = peer.online && !peer.capabilities.is_empty();
            let supports_federation = !caps_known
                || peer
                    .capabilities
                    .iter()
                    .any(|c| c == REMOTE_CAPABILITY_PEER_FEDERATION_V1);
            let supports_bot_events = !caps_known
                || peer
                    .capabilities
                    .iter()
                    .any(|c| c == REMOTE_CAPABILITY_BOT_EVENTS_V1);

            let status_dot = view().size(px(6.5)).rounded_full().bg(if peer.online {
                theme.success
            } else {
                theme.fg_muted
            });
            let status_label = if peer.online {
                locale.tr("Online", "在线", "在線")
            } else {
                locale.tr("Offline", "离线", "離線")
            };
            let peer_bot_count = snap
                .remote_peer_bots
                .get(&peer.instance_id)
                .map(|bots| bots.len())
                .unwrap_or(0);
            let meta_label = if peer_bot_count > 0 {
                format!(
                    "{} · {}",
                    status_label,
                    locale.tr_fmt(
                        "{count} bots",
                        "{count} 个 Bot",
                        "{count} 個 Bot",
                        &[("count", peer_bot_count.to_string())],
                    )
                )
            } else {
                status_label.to_string()
            };
            let grant_badge_label = if peer_grant_count > 0 {
                locale.tr_fmt(
                    "{count} allowed",
                    "已授权 {count}",
                    "已授權 {count}",
                    &[("count", peer_grant_count.to_string())],
                )
            } else {
                locale.tr("No access", "未授权", "未授權").to_string()
            };

            let toggle_peer_id = peer.instance_id.clone();
            let mut peer_box = view()
                .w_full()
                .p(px(9.0))
                .rounded(px(11.0))
                .bg(theme.surface_subtle)
                .gap(px(8.0))
                .child(
                    button()
                        .on_press(move || {
                            sig.expanded_remote_peers.update(|set| {
                                if !set.remove(&toggle_peer_id) {
                                    set.insert(toggle_peer_id.clone());
                                }
                            });
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(status_dot)
                                        .child(
                                            text(peer.display_name.clone())
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    text(meta_label)
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(badge_pill(
                                    grant_badge_label,
                                    if peer_grant_count > 0 {
                                        with_alpha(theme.success, 0.14)
                                    } else {
                                        theme.surface_card
                                    },
                                    if peer_grant_count > 0 {
                                        theme.success
                                    } else {
                                        theme.fg_muted
                                    },
                                ))
                                .child(
                                    svg(if peer_expanded {
                                        icons::chevron_up()
                                    } else {
                                        icons::chevron_down()
                                    })
                                    .size(px(12.0))
                                    .text_color(theme.fg_muted),
                                ),
                        ),
                );

            if peer_expanded {
                let b_worker = bridge.clone();
                let bid_worker = bot.id.clone();
                let iid_worker = peer.instance_id.clone();

                let b_worker_mut = bridge.clone();
                let bid_worker_mut = bot.id.clone();
                let iid_worker_mut = peer.instance_id.clone();
                let worker_grant_id_mut = worker_grant_id.clone();

                let b_peer_bot = bridge.clone();
                let bid_peer_bot = bot.id.clone();
                let iid_peer_bot = peer.instance_id.clone();

                let mut worker_controls = view().flex_row().items_center().gap(px(6.0));
                if worker_granted {
                    let mode_label = if worker_allow_mutation {
                        locale.tr("Code Write", "可写代码", "可寫程式碼")
                    } else {
                        locale.tr("Read-only", "仅只读", "僅唯讀")
                    };
                    worker_controls = worker_controls.child(
                        button()
                            .on_press(move || {
                                b_worker_mut.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                    bot_id: bid_worker_mut.clone(),
                                    instance_id: iid_worker_mut.clone(),
                                    grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                    target_id: None,
                                    grant_id: worker_grant_id_mut.clone(),
                                    allow_code_mutation: !worker_allow_mutation,
                                    grant: true,
                                })
                            })
                            .h(px(20.0))
                            .px(px(7.0))
                            .rounded_full()
                            .bg(if worker_allow_mutation {
                                with_alpha(theme.primary, 0.14)
                            } else {
                                theme.surface_card
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .items_center()
                            .justify_center()
                            .child(
                                text(mode_label)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if worker_allow_mutation {
                                        theme.primary
                                    } else {
                                        theme.fg_secondary
                                    }),
                            ),
                    );
                }
                worker_controls = worker_controls.child(toggle_switch(
                    worker_granted,
                    theme.primary,
                    theme,
                    move || {
                        b_worker.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                            bot_id: bid_worker.clone(),
                            instance_id: iid_worker.clone(),
                            grant_kind: BotRemoteGrantKind::WorkspaceProject,
                            target_id: None,
                            grant_id: worker_grant_id.clone(),
                            allow_code_mutation: worker_allow_mutation,
                            grant: !worker_granted,
                        })
                    },
                ));

                let mut controls_col = view()
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "All remote projects",
                                    "全部远程项目",
                                    "全部遠端專案",
                                ))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                            )
                            .child(worker_controls),
                    );

                if let Some(workspaces) = snap.remote_peer_workspaces.get(&peer.instance_id)
                    && !workspaces.is_empty()
                {
                    let mut seen_projects = std::collections::HashSet::new();
                    for ws in workspaces {
                        let proj_key = ws.project_id.as_str().to_string();
                        if !seen_projects.insert(proj_key.clone()) {
                            continue;
                        }
                        let proj_grant = snap.remote_grants.iter().find(|g| {
                            g.bot_id == bot.id
                                && g.instance_id == peer.instance_id
                                && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                                && g.target_id.as_deref() == Some(proj_key.as_str())
                        });
                        let proj_granted = proj_grant.is_some();
                        let proj_grant_id = proj_grant.map(|g| g.id.clone());
                        let proj_allow_mut =
                            proj_grant.map(|g| g.allow_code_mutation).unwrap_or(false);

                        let b_pg = bridge.clone();
                        let bid_pg = bot.id.clone();
                        let iid_pg = peer.instance_id.clone();
                        let tid_pg = proj_key.clone();

                        let b_pg_mut = bridge.clone();
                        let bid_pg_mut = bot.id.clone();
                        let iid_pg_mut = peer.instance_id.clone();
                        let tid_pg_mut = proj_key.clone();
                        let pg_id_mut = proj_grant_id.clone();

                        let mut proj_right = view().flex_row().items_center().gap(px(5.0));
                        if proj_granted {
                            let mode_label = if proj_allow_mut {
                                locale.tr("Write", "可写", "可寫")
                            } else {
                                locale.tr("Read-only", "只读", "唯讀")
                            };
                            proj_right = proj_right.child(
                                button()
                                    .on_press(move || {
                                        b_pg_mut.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                            bot_id: bid_pg_mut.clone(),
                                            instance_id: iid_pg_mut.clone(),
                                            grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                            target_id: Some(tid_pg_mut.clone()),
                                            grant_id: pg_id_mut.clone(),
                                            allow_code_mutation: !proj_allow_mut,
                                            grant: true,
                                        })
                                    })
                                    .h(px(19.0))
                                    .px(px(6.0))
                                    .rounded_full()
                                    .bg(if proj_allow_mut {
                                        with_alpha(theme.primary, 0.14)
                                    } else {
                                        theme.surface_card
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(mode_label)
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if proj_allow_mut {
                                                theme.primary
                                            } else {
                                                theme.fg_secondary
                                            }),
                                    ),
                            );
                        }
                        proj_right = proj_right.child(toggle_switch(
                            proj_granted,
                            theme.primary,
                            theme,
                            move || {
                                b_pg.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                    bot_id: bid_pg.clone(),
                                    instance_id: iid_pg.clone(),
                                    grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                    target_id: Some(tid_pg.clone()),
                                    grant_id: proj_grant_id.clone(),
                                    allow_code_mutation: proj_allow_mut,
                                    grant: !proj_granted,
                                })
                            },
                        ));

                        controls_col = controls_col.child(
                            view()
                                .w_full()
                                .pl(px(6.0))
                                .py(px(2.5))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(
                                            text(ws.project_name.clone())
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            text(shorten_display_path(&ws.root_path))
                                                .text_size(px(10.0))
                                                .text_color(theme.fg_muted)
                                                .truncate(),
                                        ),
                                )
                                .child(proj_right),
                        );
                    }
                }

                if supports_federation {
                    controls_col = controls_col.child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "Bot Collaboration",
                                    "跨设备 Bot 协作",
                                    "跨裝置 Bot 協作",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary),
                            )
                            .child(toggle_switch(
                                peer_bot_granted,
                                theme.primary,
                                theme,
                                move || {
                                    b_peer_bot.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                        bot_id: bid_peer_bot.clone(),
                                        instance_id: iid_peer_bot.clone(),
                                        grant_kind: BotRemoteGrantKind::PeerBot,
                                        target_id: None,
                                        grant_id: peer_bot_grant_id.clone(),
                                        allow_code_mutation: false,
                                        grant: !peer_bot_granted,
                                    })
                                },
                            )),
                    );
                } else {
                    controls_col = controls_col
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    text(locale.tr(
                                        "Bot Collaboration",
                                        "跨设备 Bot 协作",
                                        "跨裝置 Bot 協作",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(with_alpha(theme.fg_muted, 0.55)),
                                )
                                .child(badge_pill(
                                    locale.tr("Upgrade peer", "需升级远端", "需升級遠端"),
                                    theme.surface_card,
                                    theme.fg_muted,
                                )),
                        )
                        .child(
                            text(locale.tr(
                                "Upgrade remote instance to enable cross-device Bot collaboration.",
                                "升级远端实例后即可启用跨设备 Bot 协作。",
                                "升級遠端實例後即可啟用跨裝置 Bot 協作。",
                            ))
                            .text_size(px(10.0))
                            .text_color(theme.fg_muted),
                        );
                }

                if !supports_bot_events {
                    controls_col = controls_col.child(
                        text(locale.tr(
                            "Polling fallback active — upgrade peer for live event streaming.",
                            "当前处于轮询降级模式 — 升级远端以启用实时事件流。",
                            "目前處於輪詢降級模式 — 升級遠端以啟用即時事件流。",
                        ))
                        .text_size(px(10.0))
                        .text_color(theme.warning),
                    );
                }

                peer_box = peer_box.child(controls_col);
            }

            remote_card = remote_card.child(peer_box);
        }
        container = container.child(remote_card);
    }

    if !snap.workspaces.is_empty() {
        let handover_expanded = sig.handover_expanded.get();
        let mut handover_card = card_box(theme).child(
            button()
                .on_press(move || sig.handover_expanded.set(!sig.handover_expanded.get()))
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_pointer()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::git_branch())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(section_header(
                            locale.tr("Hand Over Workspace", "移交工作区", "移交工作區"),
                            theme,
                        ))
                        .child(badge_pill(
                            &snap.workspaces.len().to_string(),
                            theme.surface_subtle,
                            theme.fg_muted,
                        )),
                )
                .child(
                    svg(if handover_expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
        if handover_expanded {
            handover_card = handover_card.child(
                text(locale.tr(
                    "Hand an active project worktree to this Bot so it can pick up the task.",
                    "将一个项目工作区移交给该 Bot 继续推进任务。",
                    "將一個專案工作區移交給該 Bot 繼續推進任務。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
            for ws in snap.workspaces.iter().take(8) {
                let b_ho = bridge.clone();
                let bid_ho = bot.id.clone();
                let wid_ho = ws.workspace_id.clone();
                let label = if ws.label.trim().is_empty() {
                    ws.project_name.clone()
                } else {
                    format!("{} · {}", ws.project_name, ws.label)
                };
                handover_card = handover_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    text(label)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(shorten_display_path(&ws.root_path))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(pill_button(
                            locale.tr("Hand to bot", "交给 Bot", "交給 Bot"),
                            None,
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                b_ho.send(BotSpaceCommand::HandOverWorkspace {
                                    bot_id: bid_ho.clone(),
                                    workspace_id: wid_ho.clone(),
                                    goal: None,
                                })
                            },
                        )),
                );
            }
        }
        container = container.child(handover_card);
    }

    container.child(files_card)
}

/// Renders the right Inspector for a Multi-Bot Group Room.
pub fn render_room_inspector(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement + use<> {
    sig.sync_for_room(room);

    let locale = snap.locale;
    let active_tab = sig.tab.get().min(2);
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let hero_members: Vec<(BotAvatar, BotExpressionState)> = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let pin_key = format!("room:{}", room.id);
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let b_pin = bridge.clone();

    let hero = view()
        .w_full()
        .relative()
        .px(px(16.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .items_center()
        .gap(px(10.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .absolute()
                .top(px(10.0))
                .right(px(38.0))
                .z_index(10)
                .flex_row()
                .items_center()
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
                    move || b_pin.send(BotSpaceCommand::TogglePin(pin_key.clone())),
                )),
        )
        .child(bot_group_avatar(
            &hero_members,
            66.0,
            theme.inspector_bg,
            theme.dark,
        ))
        .child(
            text(room.title.clone())
                .text_size(px(16.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(segmented_tabs(
            &[
                (locale.tr("Details", "详情", "詳情"), 0),
                (locale.tr("Library", "知识库", "知識庫"), 1),
                (locale.tr("Members", "成员", "成員"), 2),
            ],
            active_tab,
            theme,
            move |idx| sig.tab.set(idx),
        ));

    let body = match active_tab {
        0 => {
            let cur_title = sig.room_title.get();
            let save_title = cur_title.clone();
            let b_save = bridge.clone();
            let rid_save = room.id.clone();

            let lead_name = status_by_id
                .get(&room.lead_bot_id)
                .map(|s| s.bot.name.clone())
                .unwrap_or_else(|| "Bot".to_string());
            let last_spoke_name = room
                .last_addressed_bot_id
                .as_ref()
                .and_then(|id| status_by_id.get(id))
                .map(|s| s.bot.name.clone())
                .unwrap_or_else(|| "—".to_string());

            let confirming = sig.confirm_delete_room.get().as_deref() == Some(room.id.as_str());
            let b_del = bridge.clone();
            let rid_del = room.id.clone();
            let rid_arm = room.id.clone();

            view()
                    .w_full()
                    .p(px(14.0))
                    .gap(px(12.0))
                    .child(
                        card_box(theme)
                            .child(section_header(
                                locale.tr("Group Settings", "群聊设置", "群聊設定"),
                                theme,
                            ))
                            .child(styled_input(
                                cur_title,
                                locale.tr("Group name", "群聊名称", "群聊名稱"),
                                theme.primary,
                                theme,
                                false,
                                move |v| sig.room_title.set(v),
                            ))
                            .child(view().w_full().flex_row().justify_end().child(
                                gradient_button(
                                    locale.tr("Save name", "保存名称", "儲存名稱"),
                                    Some(icons::check()),
                                    theme.primary,
                                    theme.primary_hover,
                                    theme.primary_fg,
                                    save_title.trim().is_empty(),
                                    move || {
                                        b_save.send(BotSpaceCommand::UpdateRoom {
                                            room_id: rid_save.clone(),
                                            title: Some(save_title.trim().to_string()),
                                            lead_bot_id: None,
                                            sticky_bot_id: None,
                                            member_bot_ids: None,
                                            member_refs: None,
                                            reply_mode: None,
                                        })
                                    },
                                ),
                            )),
                    )
                    .child({
                        let mut mode_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
                        for mode in [
                            BotRoomReplyMode::DefaultBot,
                            BotRoomReplyMode::All,
                            BotRoomReplyMode::MentionsOnly,
                        ] {
                            let b_mode = bridge.clone();
                            let rid_mode = room.id.clone();
                            let active = room.reply_mode == mode;
                            mode_row = mode_row.child(choice_pill(
                                room_reply_mode_label(mode, locale),
                                active,
                                theme.fg,
                                theme.surface_active,
                                theme,
                                move || {
                                    b_mode.send(BotSpaceCommand::UpdateRoom {
                                        room_id: rid_mode.clone(),
                                        title: None,
                                        lead_bot_id: None,
                                        sticky_bot_id: None,
                                        member_bot_ids: None,
                                        member_refs: None,
                                        reply_mode: Some(mode),
                                    })
                                },
                            ));
                        }
                        let mode_hint = match room.reply_mode {
                            BotRoomReplyMode::DefaultBot => locale.tr(
                                "Replies default to the Lead Bot unless @mentioned. Bots can @Name teammates to hand off.",
                                "未 @提及时固定由主责 Bot 回复；Bot 在回复中 @成员 会自动接力下一轮。",
                                "未 @提及時固定由主責 Bot 回覆；Bot 在回覆中 @成員 會自動接力下一輪。",
                            ),
                            BotRoomReplyMode::All => locale.tr(
                                "Unaddressed messages notify all members; Bots with nothing to add stay quiet automatically.",
                                "未 @提及时全员收到消息，无须发言的 Bot 会自动保持静默；支持 @成员 接力。",
                                "未 @提及時全員收到訊息，無須發言的 Bot 會自動保持靜默；支援 @成員 接力。",
                            ),
                            BotRoomReplyMode::MentionsOnly => locale.tr(
                                "Only explicit @Bot or @everyone mentions wake members; unaddressed messages stay quiet.",
                                "仅显式 @Bot 或 @所有人 时唤醒对应成员，未 @提及的消息保持静默。",
                                "僅顯式 @Bot 或 @所有人 時喚醒對應成員，未 @提及的訊息保持靜默。",
                            ),
                        };
                        card_box(theme)
                            .child(section_header(
                                locale.tr("Routing", "消息路由", "訊息路由"),
                                theme,
                            ))
                            .child(
                                view()
                                    .w_full()
                                    .gap(px(6.0))
                                    .child(
                                        text(locale.tr("Reply Mode", "回复策略", "回覆策略"))
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_muted),
                                    )
                                    .child(mode_row)
                                    .child(
                                        text(mode_hint)
                                            .text_size(px(11.0))
                                            .text_color(theme.fg_muted),
                                    ),
                            )
                            .child(info_row(
                                locale.tr("Lead Bot", "主责 Bot", "主責 Bot"),
                                lead_name,
                                theme,
                            ))
                            .child(info_row(
                                locale.tr("Last Spoke", "最近发言", "最近發言"),
                                last_spoke_name,
                                theme,
                            ))
                    })
                    .child(card_box(theme).child(if confirming {
                        view()
                            .w_full()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "Delete this group chat?",
                                    "确认删除此群聊？",
                                    "確認刪除此群聊？",
                                ))
                                .text_size(px(12.0))
                                .text_color(theme.danger),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(6.0))
                                    .child(pill_button(
                                        locale.tr("Confirm delete", "确认删除", "確認刪除"),
                                        Some(icons::trash()),
                                        theme.danger,
                                        theme.danger,
                                        theme.danger_fg,
                                        None,
                                        move || {
                                            sig.confirm_delete_room.set(None);
                                            b_del
                                                .send(BotSpaceCommand::DeleteRoom(rid_del.clone()));
                                        },
                                    ))
                                    .child(pill_button(
                                        locale.tr("Cancel", "取消", "取消"),
                                        None,
                                        theme.surface_subtle,
                                        theme.surface_hover,
                                        theme.fg_secondary,
                                        Some(theme.border),
                                        move || sig.confirm_delete_room.set(None),
                                    )),
                            )
                    } else {
                        view().child(pill_button(
                            locale.tr("Delete Group", "删除群聊", "刪除群聊"),
                            Some(icons::trash()),
                            with_alpha(theme.danger, 0.08),
                            with_alpha(theme.danger, 0.16),
                            theme.danger,
                            Some(with_alpha(theme.danger, 0.22)),
                            move || sig.confirm_delete_room.set(Some(rid_arm.clone())),
                        ))
                    }))
        }
        1 => {
            let mut lib = view().w_full().p(px(14.0)).gap(px(10.0));
            let mut card = card_box(theme).child(section_header(
                locale.tr("Member Libraries", "成员记忆库", "成員記憶庫"),
                theme,
            ));
            for bid in &room.member_bot_ids {
                if let Some(st) = status_by_id.get(bid) {
                    let b_open = bridge.clone();
                    let id = bid.clone();
                    card = card.child(
                        button()
                            .on_press(move || {
                                b_open.send(BotSpaceCommand::OpenGlobalMemory(id.clone()))
                            })
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(10.0))
                            .bg(theme.surface_subtle)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .transition_all()
                            .duration(130.0)
                            .ease_out()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .active(|s| s.scale(0.985))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(bot_avatar_circle(
                                        &st.bot.avatar,
                                        st.expression,
                                        24.0,
                                        theme.dark,
                                        false,
                                    ))
                                    .child(
                                        text(format!("{} · MEMORY.md", st.bot.name))
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg),
                                    ),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                }
            }
            lib = lib.child(card);
            lib
        }
        _ => {
            let mut members_card = card_box(theme).child(section_header(
                locale.tr("Group Members", "群聊成员", "群聊成員"),
                theme,
            ));

            let effective_refs = room.effective_member_refs();
            let total_members = effective_refs.len();
            let can_remove = total_members > 1;
            let peer_online_by_id: HashMap<&str, bool> = snap
                .peer_instances
                .iter()
                .map(|p| (p.instance_id.as_str(), p.online))
                .collect();

            for member_ref in &effective_refs {
                if member_ref.is_local() {
                    let bid = &member_ref.bot_id;
                    if let Some(st) = status_by_id.get(bid) {
                        let is_lead = &room.lead_bot_id == bid;
                        let b_dm = bridge.clone();
                        let bid_dm = bid.clone();
                        let b_lead = bridge.clone();
                        let rid_lead = room.id.clone();
                        let bid_lead = bid.clone();

                        let b_rm = bridge.clone();
                        let rid_rm = room.id.clone();
                        let mut next_refs = effective_refs.clone();
                        let remove_key = member_ref.key();
                        next_refs.retain(|r| r.key() != remove_key);

                        members_card = members_card.child(
                            view()
                                .w_full()
                                .py(px(3.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    button()
                                        .on_press(move || {
                                            b_dm.send(BotSpaceCommand::SelectBot(bid_dm.clone()))
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .px(px(5.0))
                                        .py(px(4.0))
                                        .rounded(px(9.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .cursor_pointer()
                                        .transition_all()
                                        .duration(130.0)
                                        .ease_out()
                                        .hover(move |s| s.bg(theme.surface_hover))
                                        .active(|s| s.scale(0.985))
                                        .child(bot_avatar_circle(
                                            &st.bot.avatar,
                                            st.expression,
                                            28.0,
                                            theme.dark,
                                            false,
                                        ))
                                        .child(
                                            text(st.bot.name.clone())
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(if is_lead {
                                            view().child(badge_pill(
                                                locale.tr("Lead", "主责", "主責"),
                                                with_alpha(theme.primary, 0.14),
                                                theme.primary,
                                            ))
                                        } else {
                                            view().child(pill_button(
                                                locale.tr("Make Lead", "设为主责", "設為主責"),
                                                None,
                                                theme.surface_subtle,
                                                theme.surface_hover,
                                                theme.fg_muted,
                                                None,
                                                move || {
                                                    b_lead.send(BotSpaceCommand::UpdateRoom {
                                                        room_id: rid_lead.clone(),
                                                        title: None,
                                                        lead_bot_id: Some(bid_lead.clone()),
                                                        sticky_bot_id: None,
                                                        member_bot_ids: None,
                                                        member_refs: None,
                                                        reply_mode: None,
                                                    })
                                                },
                                            ))
                                        })
                                        .child(when(
                                            move || can_remove,
                                            move || {
                                                let b = b_rm.clone();
                                                let rid = rid_rm.clone();
                                                let nr = next_refs.clone();
                                                icon_btn(
                                                    icons::x_mark(),
                                                    22.0,
                                                    12.0,
                                                    theme.fg_muted,
                                                    with_alpha(theme.danger, 0.14),
                                                    None,
                                                    move || {
                                                        b.send(BotSpaceCommand::UpdateRoom {
                                                            room_id: rid.clone(),
                                                            title: None,
                                                            lead_bot_id: None,
                                                            sticky_bot_id: None,
                                                            member_bot_ids: None,
                                                            member_refs: Some(nr.clone()),
                                                            reply_mode: None,
                                                        })
                                                    },
                                                )
                                            },
                                        )),
                                ),
                        );
                    }
                } else if let Some(inst) = member_ref.instance_id.as_deref() {
                    let display_name = member_ref
                        .cached_name
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| member_ref.bot_id.as_str())
                        .to_string();
                    let peer_online = peer_online_by_id.get(inst).copied().unwrap_or(false);
                    let b_rm = bridge.clone();
                    let rid_rm = room.id.clone();
                    let mut next_refs = effective_refs.clone();
                    let remove_key = member_ref.key();
                    next_refs.retain(|r| r.key() != remove_key);

                    members_card = members_card.child(
                        view()
                            .w_full()
                            .py(px(4.0))
                            .px(px(5.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(view().size(px(7.0)).rounded_full().bg(if peer_online {
                                        theme.success
                                    } else {
                                        theme.fg_muted
                                    }))
                                    .child(
                                        text(display_name)
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(badge_pill(
                                        &format!("@{inst}"),
                                        theme.surface_subtle,
                                        theme.fg_muted,
                                    )),
                            )
                            .child(when(
                                move || can_remove,
                                move || {
                                    let b = b_rm.clone();
                                    let rid = rid_rm.clone();
                                    let nr = next_refs.clone();
                                    icon_btn(
                                        icons::x_mark(),
                                        22.0,
                                        12.0,
                                        theme.fg_muted,
                                        with_alpha(theme.danger, 0.14),
                                        None,
                                        move || {
                                            b.send(BotSpaceCommand::UpdateRoom {
                                                room_id: rid.clone(),
                                                title: None,
                                                lead_bot_id: None,
                                                sticky_bot_id: None,
                                                member_bot_ids: None,
                                                member_refs: Some(nr.clone()),
                                                reply_mode: None,
                                            })
                                        },
                                    )
                                },
                            )),
                    );
                }
            }

            let mut add_card = card_box(theme).child(section_header(
                locale.tr("Add Bot", "添加成员", "新增成員"),
                theme,
            ));
            let non_members: Vec<&BotStatusSnapshot> = snap
                .statuses
                .iter()
                .filter(|s| {
                    !effective_refs
                        .iter()
                        .any(|r| r.is_local() && r.bot_id == s.bot.id)
                })
                .collect();
            let mut remote_candidates: Vec<(&str, &vibex_core::DiscoverablePeerBotSummary)> =
                Vec::new();
            for peer in &snap.peer_instances {
                if let Some(peer_bots) = snap.remote_peer_bots.get(&peer.instance_id) {
                    for pb in peer_bots {
                        let already_in = effective_refs.iter().any(|r| {
                            r.instance_id.as_deref() == Some(peer.instance_id.as_str())
                                && r.bot_id == pb.bot_id
                        });
                        if !already_in {
                            remote_candidates.push((peer.instance_id.as_str(), pb));
                        }
                    }
                }
            }
            if non_members.is_empty() && remote_candidates.is_empty() {
                add_card = add_card.child(
                    text(locale.tr(
                        "All Bots are already in this group.",
                        "所有 Bot 都已加入该群聊。",
                        "所有 Bot 都已加入該群聊。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
            } else {
                for st in non_members {
                    let b_add = bridge.clone();
                    let rid_add = room.id.clone();
                    let mut next_refs = effective_refs.clone();
                    next_refs.push(QualifiedBotRef {
                        instance_id: None,
                        bot_id: st.bot.id.clone(),
                        cached_name: Some(st.bot.name.clone()),
                    });
                    add_card = add_card.child(
                        view()
                            .w_full()
                            .py(px(4.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(bot_avatar_circle(
                                        &st.bot.avatar,
                                        st.expression,
                                        26.0,
                                        theme.dark,
                                        false,
                                    ))
                                    .child(
                                        text(st.bot.name.clone())
                                            .text_size(px(12.5))
                                            .text_color(theme.fg),
                                    ),
                            )
                            .child(pill_button(
                                locale.tr("Add", "添加", "新增"),
                                Some(icons::plus()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.primary,
                                Some(theme.border_subtle),
                                move || {
                                    b_add.send(BotSpaceCommand::UpdateRoom {
                                        room_id: rid_add.clone(),
                                        title: None,
                                        lead_bot_id: None,
                                        sticky_bot_id: None,
                                        member_bot_ids: None,
                                        member_refs: Some(next_refs.clone()),
                                        reply_mode: None,
                                    })
                                },
                            )),
                    );
                }
                for (inst_id, pb) in remote_candidates {
                    let b_add = bridge.clone();
                    let rid_add = room.id.clone();
                    let mut next_refs = effective_refs.clone();
                    next_refs.push(QualifiedBotRef::remote(
                        inst_id.to_string(),
                        pb.bot_id.clone(),
                        Some(pb.name.clone()),
                    ));
                    add_card = add_card.child(
                        view()
                            .w_full()
                            .py(px(4.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(pb.name.clone())
                                            .text_size(px(12.5))
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(badge_pill(
                                        &format!("@{inst_id}"),
                                        theme.surface_subtle,
                                        theme.fg_muted,
                                    )),
                            )
                            .child(pill_button(
                                locale.tr("Add", "添加", "新增"),
                                Some(icons::plus()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.primary,
                                Some(theme.border_subtle),
                                move || {
                                    b_add.send(BotSpaceCommand::UpdateRoom {
                                        room_id: rid_add.clone(),
                                        title: None,
                                        lead_bot_id: None,
                                        sticky_bot_id: None,
                                        member_bot_ids: None,
                                        member_refs: Some(next_refs.clone()),
                                        reply_mode: None,
                                    })
                                },
                            )),
                    );
                }
            }

            view()
                .w_full()
                .p(px(14.0))
                .gap(px(12.0))
                .child(members_card)
                .child(add_card)
        }
    };

    view()
        .w_full()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(hero)
        .child(scroll().flex_1().min_h(px(0.0)).child(body))
}

fn card_box(theme: SpaceTheme) -> View {
    view()
        .w_full()
        .p(px(13.0))
        .rounded(px(14.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .gap(px(9.0))
}

fn inspector_group_eyebrow(label: &str, theme: SpaceTheme) -> impl IntoElement {
    view().w_full().pt(px(4.0)).px(px(2.0)).child(
        text(label.to_string())
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
    )
}

fn expand_list_toggle_btn(
    label: String,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .h(px(28.0))
        .rounded(px(9.0))
        .items_center()
        .justify_center()
        .bg(theme.surface_subtle)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

fn humanize_memory_journal_action(
    action: &str,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
) -> (&'static str, Hsla, Hsla) {
    match action.trim().to_ascii_lowercase().as_str() {
        "save" | "append" | "write" | "add" => (
            locale.tr("Saved", "已记住", "已記住"),
            with_alpha(theme.success, 0.13),
            theme.success,
        ),
        "forget" | "delete" | "remove" => (
            locale.tr("Forgotten", "已遗忘", "已遺忘"),
            with_alpha(theme.danger, 0.12),
            theme.danger,
        ),
        "readd_guard_divert" | "archive" | "divert" => (
            locale.tr("Archived", "已归档跳过", "已封存略過"),
            theme.surface_card,
            theme.fg_muted,
        ),
        "tidy" | "compact" | "dream" | "consolidate" => (
            locale.tr("Consolidated", "已整理", "已整理"),
            with_alpha(theme.primary, 0.13),
            theme.primary,
        ),
        "undo" => (
            locale.tr("Undone", "已撤销", "已復原"),
            theme.surface_card,
            theme.fg_muted,
        ),
        _ => (
            locale.tr("Updated", "已更新", "已更新"),
            theme.surface_card,
            theme.fg_secondary,
        ),
    }
}

fn clean_journal_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .unwrap_or(trimmed);
    stripped.trim().to_string()
}

fn shorten_display_path(path: &str) -> String {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("/home/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return format!("~/{tail}");
    }
    if let Some(rest) = trimmed.strip_prefix("/Users/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return format!("~/{tail}");
    }
    trimmed.to_string()
}

fn info_row(label: &str, value: String, theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text(label.to_string())
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        )
        .child(
            text(value)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        )
}

pub fn styled_input(
    val: String,
    placeholder: &str,
    accent: Hsla,
    theme: SpaceTheme,
    multiline: bool,
    on_change: impl Fn(String) + 'static,
) -> impl IntoElement {
    let mut box_v = view()
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(10.0))
        .bg(theme.input_bg)
        .border_1()
        .border_color(theme.border);
    if multiline {
        box_v = box_v.min_h(px(68.0));
    }
    box_v.child(
        input()
            .w_full()
            .multiline(multiline)
            .value(val)
            .placeholder(placeholder)
            .placeholder_color(theme.fg_muted)
            .caret_color(accent)
            .text_size(px(12.5))
            .text_color(theme.fg)
            .on_change(move |s: &str| on_change(s.to_string())),
    )
}

const DEFAULT_NATIVE_REALTIME_MODEL: &str = "gpt-realtime";
const DEFAULT_COMPOSED_BRAIN_MODEL: &str = "default";

fn is_loopback_endpoint(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("ws://"))
        .or_else(|| trimmed.strip_prefix("wss://"))
        .unwrap_or(&trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if let Some(rest) = authority.strip_prefix('[') {
        let host = rest.split(']').next().unwrap_or_default();
        return host == "::1";
    }
    let host = authority.split(':').next().unwrap_or_default();
    matches!(host, "127.0.0.1" | "localhost")
}

fn live_backend_privacy_hint(
    backend: Option<&BotLiveBackendSelection>,
    locale: crate::bridge::BotSpaceLocale,
) -> &'static str {
    match backend {
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => locale.tr(
            "Reuses this Bot's default Agent and Provider · zero extra setup",
            "直接复用当前 Bot 默认 Agent 与供应商 · 无需额外配置模型",
            "直接複用目前 Bot 預設 Agent 與供應商 · 無需額外設定模型",
        ),
        Some(BotLiveBackendSelection::NativeRealtime {
            endpoint_url: Some(url),
            ..
        }) if is_loopback_endpoint(url) => locale.tr(
            "Loopback only · audio stays on this machine",
            "仅本机环回地址 · 音频不出本机",
            "僅本機環回位址 · 音訊不出本機",
        ),
        Some(BotLiveBackendSelection::NativeRealtime { .. }) => locale.tr(
            "Direct full-duplex WebSocket · lowest latency",
            "直连全双工 WebSocket · 最低端到端延迟",
            "直連全雙工 WebSocket · 最低端到端延遲",
        ),
        Some(BotLiveBackendSelection::Composed {
            stt: BotLiveSttConfig::LocalLoopback { base_url, .. },
            ..
        }) if is_loopback_endpoint(base_url) => locale.tr(
            "Local loopback STT · routes visual turns via Vibex",
            "本机环回语音识别 · 视觉推理复用 Vibex 模型路由",
            "本機環回語音辨識 · 視覺推理複用 Vibex 模型路由",
        ),
        Some(BotLiveBackendSelection::Composed { .. }) => locale.tr(
            "Composed pipeline · works with any vision model",
            "通用组合管线 · 兼容任意视觉模型",
            "通用組合管線 · 相容任意視覺模型",
        ),
    }
}

fn bot_default_engine_summary(
    bot: &vibex_core::BotRecord,
    locale: crate::bridge::BotSpaceLocale,
) -> String {
    match bot.default_runtime.as_ref() {
        Some(sel) => {
            let agent = sel.agent_id.as_str();
            match sel.model_id().map(str::trim).filter(|m| !m.is_empty()) {
                Some(model) => format!("{agent} · {model}"),
                None => agent.to_string(),
            }
        }
        None => locale
            .tr("Workspace default", "工作区默认 Agent", "工作區預設 Agent")
            .to_string(),
    }
}

fn global_speech_status_label(
    stt: &BotLiveSttConfig,
    locale: crate::bridge::BotSpaceLocale,
) -> String {
    match stt {
        BotLiveSttConfig::Off => locale
            .tr("Off (text only)", "已关闭（仅文字）", "已關閉（僅文字）")
            .to_string(),
        BotLiveSttConfig::Builtin { model_id, .. } => format!(
            "{} · {}",
            locale.tr("Built-in offline", "内置离线", "內建離線"),
            model_id
        ),
        BotLiveSttConfig::LocalLoopback { .. } => locale
            .tr("Local Whisper", "本机 Whisper", "本機 Whisper")
            .to_string(),
        BotLiveSttConfig::Provider { model, .. } => format!(
            "{} · {}",
            locale.tr("Provider STT", "服务商 STT", "服務商 STT"),
            model
        ),
    }
}

fn capability_status_label(
    support: BotLiveCapabilitySupport,
    locale: crate::bridge::BotSpaceLocale,
) -> &'static str {
    match support {
        BotLiveCapabilitySupport::Full => locale.tr("Ready", "就绪", "就緒"),
        BotLiveCapabilitySupport::Degraded => locale.tr("Degraded", "降级", "降級"),
        BotLiveCapabilitySupport::Unavailable => locale.tr("Unavailable", "不可用", "不可用"),
    }
}

fn capability_status_colors(
    support: BotLiveCapabilitySupport,
    theme: SpaceTheme,
) -> (Hsla, Hsla, Hsla) {
    match support {
        BotLiveCapabilitySupport::Full => (
            theme.success,
            with_alpha(theme.success, 0.13),
            theme.success,
        ),
        BotLiveCapabilitySupport::Degraded => (
            theme.warning,
            with_alpha(theme.warning, 0.14),
            theme.warning,
        ),
        BotLiveCapabilitySupport::Unavailable => {
            (theme.danger, with_alpha(theme.danger, 0.13), theme.danger)
        }
    }
}

fn display_server_label(
    platform: ComputerPlatform,
    locale: crate::bridge::BotSpaceLocale,
) -> &'static str {
    match platform {
        ComputerPlatform::Macos => "macOS",
        ComputerPlatform::Windows => "Windows",
        ComputerPlatform::LinuxX11 => "Linux X11",
        ComputerPlatform::LinuxWayland => "Linux Wayland",
        ComputerPlatform::Unknown => locale.tr("Unknown", "未知", "未知"),
    }
}

fn live_backend_fingerprint(backend: Option<&BotLiveBackendSelection>) -> String {
    serde_json::to_string(&backend).unwrap_or_default()
}

fn default_native_backend(protocol: &str) -> BotLiveBackendSelection {
    let model = match protocol {
        "gemini_live" => "gemini-2.5-flash-native-audio",
        "qwen_omni_dashscope" => "qwen-omni-turbo-realtime",
        _ => DEFAULT_NATIVE_REALTIME_MODEL,
    };
    BotLiveBackendSelection::NativeRealtime {
        protocol: protocol.to_string(),
        provider_profile_id: None,
        endpoint_url: None,
        model: model.to_string(),
    }
}

fn default_composed_backend(bot: &vibex_core::BotRecord) -> BotLiveBackendSelection {
    let model = bot
        .default_runtime
        .as_ref()
        .and_then(|sel| sel.model_id())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(DEFAULT_COMPOSED_BRAIN_MODEL)
        .to_string();
    BotLiveBackendSelection::Composed {
        brain_source: BotLiveBrainSource::Gateway { model },
        stt: BotLiveSttConfig::Off,
        tts: BotLiveTtsConfig::Off,
    }
}

fn sync_live_copilot_drafts(
    bot: &vibex_core::BotRecord,
    cfg: &BotLiveCoPilotConfig,
    sig: BotInspectorSignals,
) {
    let fp = live_backend_fingerprint(cfg.backend.as_ref());
    let bot_changed = sig.live_synced_bot.get().as_ref() != Some(&bot.id);
    let backend_changed = sig.live_synced_backend_key.get() != fp;
    if !bot_changed && !backend_changed {
        return;
    }
    sig.live_synced_bot.set(Some(bot.id.clone()));
    sig.live_synced_backend_key.set(fp);
    match cfg.backend.as_ref() {
        Some(BotLiveBackendSelection::NativeRealtime {
            endpoint_url,
            model,
            ..
        }) => {
            sig.live_endpoint_draft
                .set(endpoint_url.clone().unwrap_or_default());
            sig.live_model_draft.set(model.clone());
        }
        Some(BotLiveBackendSelection::Composed { brain_source, .. }) => {
            let model = match brain_source {
                BotLiveBrainSource::Gateway { model }
                | BotLiveBrainSource::Provider { model, .. } => model.clone(),
            };
            sig.live_model_draft.set(model);
        }
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => {
            let fallback_model = bot
                .default_runtime
                .as_ref()
                .and_then(|sel| sel.model_id())
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(DEFAULT_COMPOSED_BRAIN_MODEL);
            sig.live_endpoint_draft.set(String::new());
            sig.live_model_draft.set(fallback_model.to_string());
        }
    }
}

fn live_field_label(label: &str, theme: SpaceTheme) -> impl IntoElement {
    text(label.to_string())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_secondary)
}

fn live_key_chip(label: impl Into<String>, theme: SpaceTheme) -> impl IntoElement {
    view()
        .px(px(6.5))
        .py(px(2.5))
        .rounded(px(6.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

fn render_bot_live_copilot_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let cfg = snap
        .bot_live_configs
        .get(&bot.id)
        .cloned()
        .unwrap_or_else(|| BotLiveCoPilotConfig::default_for_autonomy(bot.autonomy_preset));

    sync_live_copilot_drafts(bot, &cfg, sig);

    let active_for_this_bot = snap
        .active_live_copilot
        .as_ref()
        .filter(|live| live.bot_id == bot.id && live.phase != BotLiveCoPilotPhase::Stopped);
    let is_live = active_for_this_bot.is_some();
    let is_custom_backend = matches!(
        cfg.backend,
        Some(
            BotLiveBackendSelection::NativeRealtime { .. }
                | BotLiveBackendSelection::Composed { .. }
        )
    );

    let b_launch = bridge.clone();
    let bid_launch = bot.id.clone();

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Bot SayGo", "Bot SayGo", "Bot SayGo"),
                        theme,
                    ))
                    .child(badge_pill(
                        if is_live {
                            locale.tr("Active", "运行中", "執行中")
                        } else if is_custom_backend {
                            locale.tr("Custom", "自定义", "自訂")
                        } else {
                            locale.tr("Bot default", "跟随默认", "跟隨預設")
                        },
                        if is_live {
                            with_alpha(theme.success, 0.14)
                        } else {
                            theme.surface_subtle
                        },
                        if is_live {
                            theme.success
                        } else {
                            theme.fg_secondary
                        },
                    )),
            )
            .child(pill_button(
                if is_live {
                    locale.tr("Focus pill", "聚焦浮条", "聚焦浮條")
                } else {
                    locale.tr("Start SayGo", "启动 SayGo", "啟動 SayGo")
                },
                Some(icons::mic()),
                pal.soft_tint,
                theme.surface_hover,
                pal.accent,
                None,
                move || {
                    b_launch.send(BotSpaceCommand::OpenLiveCoPilot {
                        bot_id: bid_launch.clone(),
                    });
                },
            )),
    );

    // Compact engine summary row
    let engine_summary = match cfg.backend.as_ref() {
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => format!(
            "{}: {}",
            locale.tr("Engine", "跟随 Bot 默认", "跟隨 Bot 預設"),
            bot_default_engine_summary(bot, locale),
        ),
        Some(BotLiveBackendSelection::NativeRealtime { model, .. }) => format!(
            "{}: {model}",
            locale.tr("Native realtime", "原生全双工", "原生全雙工"),
        ),
        Some(BotLiveBackendSelection::Composed { brain_source, .. }) => {
            let mdl = match brain_source {
                BotLiveBrainSource::Gateway { model }
                | BotLiveBrainSource::Provider { model, .. } => model.as_str(),
            };
            format!(
                "{}: {mdl}",
                locale.tr("Composed", "通用模型组合", "通用模型組合"),
            )
        }
    };

    let mut summary_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(engine_summary)
                .text_size(px(11.5))
                .text_color(theme.fg_secondary)
                .truncate(),
        );

    if is_custom_backend {
        let b_reset = bridge.clone();
        let bid_reset = bot.id.clone();
        let cfg_reset = cfg.clone();
        summary_row = summary_row.child(pill_button(
            locale.tr("Use Bot default", "恢复默认", "恢復預設"),
            None,
            theme.surface_subtle,
            theme.surface_hover,
            theme.fg_secondary,
            None,
            move || {
                let mut next = cfg_reset.clone();
                next.backend = None;
                next.speak_replies = false;
                b_reset.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_reset.clone(),
                    config: next,
                });
            },
        ));
    }
    card = card.child(summary_row);

    // Single primary mode row (Guide | Co-op | Demonstrate)
    let modes = [
        (
            BotLiveCoPilotMode::Guide,
            locale.tr("Guide", "只指不点", "只指不點"),
        ),
        (
            BotLiveCoPilotMode::CoOp,
            locale.tr("Co-op", "协同操作", "協同操作"),
        ),
        (
            BotLiveCoPilotMode::Demonstrate,
            locale.tr("Demonstrate", "看我示范", "看我示範"),
        ),
    ];
    let mut mode_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
    for (mode_val, mode_label) in modes {
        let b_m = bridge.clone();
        let bid_m = bot.id.clone();
        let cfg_m = cfg.clone();
        mode_row = mode_row.child(choice_pill(
            mode_label,
            cfg.default_mode == mode_val,
            pal.accent,
            pal.soft_tint,
            theme,
            move || {
                let mut next = cfg_m.clone();
                next.default_mode = mode_val;
                b_m.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_m.clone(),
                    config: next,
                });
            },
        ));
    }

    card = card
        .child(live_field_label(
            locale.tr("SayGo mode", "SayGo 模式", "SayGo 模式"),
            theme,
        ))
        .child(mode_row);

    // Collapsible Advanced settings disclosure (collapsed by default)
    let advanced_open = sig.live_advanced_open.get();
    let speech_label = global_speech_status_label(&snap.global_speech_stt, locale);

    let adv_toggle = button()
        .on_press(move || {
            sig.live_advanced_open.set(!sig.live_advanced_open.get());
        })
        .w_full()
        .py(px(4.0))
        .px(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_subtle)
        .hover(|s| s.bg(theme.surface_hover))
        .cursor_pointer()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            svg(if advanced_open {
                                icons::chevron_down()
                            } else {
                                icons::chevron_right()
                            })
                            .w(px(12.0))
                            .h(px(12.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("Advanced settings", "高级设置", "進階設定"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    text(speech_label.clone())
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    card = card.child(adv_toggle);

    if !advanced_open {
        return card;
    }

    // Expanded Advanced settings body
    let b_speech = bridge.clone();
    let speech_row = view()
        .w_full()
        .py(px(2.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(locale.tr("Speech input", "语音输入", "語音輸入"))
                        .text_size(px(12.0))
                        .text_color(theme.fg),
                )
                .child(
                    text(speech_label)
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .child(pill_button(
            locale.tr("Speech settings", "语音设置", "語音設定"),
            None,
            theme.surface_subtle,
            theme.surface_hover,
            theme.fg_secondary,
            None,
            move || {
                b_speech.send(BotSpaceCommand::OpenSpeechSettings);
            },
        ));

    // Default capture scope
    let scopes = [
        (
            BotLiveCaptureScope::ActiveWindow,
            locale.tr("Active window", "当前窗口", "目前視窗"),
        ),
        (
            BotLiveCaptureScope::Display,
            locale.tr("Full display", "整个屏幕", "整個螢幕"),
        ),
        (
            BotLiveCaptureScope::VirtualDesktop,
            locale.tr("Virtual desktop", "隔离虚拟桌面", "隔離虛擬桌面"),
        ),
    ];
    let mut scope_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
    for (scope_val, scope_label) in scopes {
        let b_s = bridge.clone();
        let bid_s = bot.id.clone();
        let cfg_s = cfg.clone();
        scope_row = scope_row.child(choice_pill(
            scope_label,
            cfg.default_capture_scope == scope_val,
            pal.accent,
            pal.soft_tint,
            theme,
            move || {
                let mut next = cfg_s.clone();
                next.default_capture_scope = scope_val;
                b_s.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_s.clone(),
                    config: next,
                });
            },
        ));
    }

    // Pointer co-pilot switch
    let b_ptr = bridge.clone();
    let bid_ptr = bot.id.clone();
    let cfg_ptr = cfg.clone();
    let pointer_row = view()
        .w_full()
        .py(px(2.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Pointer guidance (point & circle)",
                "鼠标指向与圈选",
                "滑鼠指向與圈選",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg),
        )
        .child(toggle_switch(
            cfg.pointer_copilot_enabled,
            pal.accent,
            theme,
            move || {
                let mut next = cfg_ptr.clone();
                next.pointer_copilot_enabled = !next.pointer_copilot_enabled;
                b_ptr.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_ptr.clone(),
                    config: next,
                });
            },
        ));

    // Idle auto-disconnect presets
    let timeouts: &[(u32, &str)] = &[
        (60, "1 min"),
        (180, "3 min"),
        (300, "5 min"),
        (900, "15 min"),
    ];
    let mut timeout_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
    for &(secs, label_en) in timeouts {
        let label = match secs {
            60 => locale.tr(label_en, "1 分钟", "1 分鐘"),
            180 => locale.tr(label_en, "3 分钟", "3 分鐘"),
            300 => locale.tr(label_en, "5 分钟", "5 分鐘"),
            _ => locale.tr(label_en, "15 分钟", "15 分鐘"),
        };
        let b_t = bridge.clone();
        let bid_t = bot.id.clone();
        let cfg_t = cfg.clone();
        timeout_row = timeout_row.child(choice_pill(
            label,
            cfg.clamped_idle_timeout_secs() == secs,
            pal.accent,
            pal.soft_tint,
            theme,
            move || {
                let mut next = cfg_t.clone();
                next.idle_timeout_secs = secs;
                b_t.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_t.clone(),
                    config: next,
                });
            },
        ));
    }

    // Read-only shortcut summary
    let shortcuts_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(live_key_chip(
            format!(
                "{} {}",
                locale.tr("Toggle", "启停", "啟停"),
                cfg.hotkey_toggle
            ),
            theme,
        ))
        .child(live_key_chip(
            format!("{} {}", locale.tr("Mute", "静音", "靜音"), cfg.hotkey_mute),
            theme,
        ))
        .child(live_key_chip(
            format!(
                "{} {}+Drag",
                locale.tr("Circle", "圈选", "圈選"),
                cfg.hotkey_circle_modifier
            ),
            theme,
        ))
        .child(live_key_chip(
            locale.tr("Hard stop Esc×2", "急停 Esc×2", "急停 Esc×2"),
            theme,
        ));

    card = card
        .child(speech_row)
        .child(live_field_label(
            locale.tr("Default screen scope", "默认画面范围", "預設畫面範圍"),
            theme,
        ))
        .child(scope_row)
        .child(pointer_row)
        .child(live_field_label(
            locale.tr("Idle auto-disconnect", "空闲自动断开", "閒置自動斷開"),
            theme,
        ))
        .child(timeout_row)
        .child(live_field_label(
            locale.tr("Shortcuts", "快捷键", "快速鍵"),
            theme,
        ))
        .child(shortcuts_row)
        .child(view().w_full().h(px(1.0)).bg(theme.border_subtle));

    // Optional advanced backend override (Bot default | Native full-duplex | Composed)
    let is_bot_default = !is_custom_backend;
    let is_native = matches!(
        cfg.backend,
        Some(BotLiveBackendSelection::NativeRealtime { .. })
    );
    let is_composed = matches!(cfg.backend, Some(BotLiveBackendSelection::Composed { .. }));

    let b_tier_default = bridge.clone();
    let bid_tier_default = bot.id.clone();
    let cfg_tier_default = cfg.clone();

    let b_tier_native = bridge.clone();
    let bid_tier_native = bot.id.clone();
    let cfg_tier_native = cfg.clone();

    let b_tier_composed = bridge.clone();
    let bid_tier_composed = bot.id.clone();
    let cfg_tier_composed = cfg.clone();
    let bot_for_composed = bot.clone();

    card = card
        .child(live_field_label(
            locale.tr("SayGo backend override", "SayGo 后端来源", "SayGo 後端來源"),
            theme,
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(choice_pill(
                    locale.tr("Bot default", "跟随 Bot 默认", "跟隨 Bot 預設"),
                    is_bot_default,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        if !is_bot_default {
                            let mut next = cfg_tier_default.clone();
                            next.backend = None;
                            next.speak_replies = false;
                            b_tier_default.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_tier_default.clone(),
                                config: next,
                            });
                        }
                    },
                ))
                .child(choice_pill(
                    locale.tr("Native full-duplex", "原生全双工", "原生全雙工"),
                    is_native,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_tier_native.clone();
                        if !matches!(
                            next.backend,
                            Some(BotLiveBackendSelection::NativeRealtime { .. })
                        ) {
                            next.backend = Some(default_native_backend("openai_realtime_compat"));
                            b_tier_native.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_tier_native.clone(),
                                config: next,
                            });
                        }
                    },
                ))
                .child(choice_pill(
                    locale.tr("Composed", "通用模型组合", "通用模型組合"),
                    is_composed,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_tier_composed.clone();
                        if !matches!(next.backend, Some(BotLiveBackendSelection::Composed { .. })) {
                            next.backend = Some(default_composed_backend(&bot_for_composed));
                            b_tier_composed.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_tier_composed.clone(),
                                config: next,
                            });
                        }
                    },
                )),
        );

    match cfg.backend.clone() {
        Some(BotLiveBackendSelection::NativeRealtime {
            protocol,
            provider_profile_id,
            endpoint_url,
            model,
        }) => {
            let protocols = [
                (
                    "openai_realtime_compat",
                    locale.tr("OpenAI compat", "OpenAI 兼容", "OpenAI 相容"),
                ),
                ("gemini_live", "Gemini Live"),
                ("qwen_omni_dashscope", "Qwen-Omni"),
            ];
            let mut proto_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));
            for (proto_id, proto_label) in protocols {
                let selected = protocol == proto_id;
                let b_proto = bridge.clone();
                let bid_proto = bot.id.clone();
                let cfg_proto = cfg.clone();
                let cur_profile = provider_profile_id.clone();
                let cur_url = endpoint_url.clone();
                proto_row = proto_row.child(choice_pill(
                    proto_label,
                    selected,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_proto.clone();
                        let default_model = match proto_id {
                            "gemini_live" => "gemini-2.5-flash-native-audio",
                            "qwen_omni_dashscope" => "qwen-omni-turbo-realtime",
                            _ => DEFAULT_NATIVE_REALTIME_MODEL,
                        };
                        next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                            protocol: proto_id.to_string(),
                            provider_profile_id: cur_profile.clone(),
                            endpoint_url: cur_url.clone(),
                            model: default_model.to_string(),
                        });
                        b_proto.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_proto.clone(),
                            config: next,
                        });
                    },
                ));
            }
            card = card.child(proto_row);

            if !snap.live_provider_profiles.is_empty() {
                let mut profile_row = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0));
                let b_custom = bridge.clone();
                let bid_custom = bot.id.clone();
                let cfg_custom = cfg.clone();
                let proto_custom = protocol.clone();
                let url_custom = endpoint_url.clone();
                let model_custom = model.clone();
                profile_row = profile_row.child(choice_pill(
                    locale.tr("Custom URL", "自定义端点", "自訂端點"),
                    provider_profile_id.is_none(),
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_custom.clone();
                        next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                            protocol: proto_custom.clone(),
                            provider_profile_id: None,
                            endpoint_url: url_custom.clone(),
                            model: model_custom.clone(),
                        });
                        b_custom.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_custom.clone(),
                            config: next,
                        });
                    },
                ));
                for (pid, pname) in &snap.live_provider_profiles {
                    let selected = provider_profile_id.as_deref() == Some(pid.as_str());
                    let b_prof = bridge.clone();
                    let bid_prof = bot.id.clone();
                    let cfg_prof = cfg.clone();
                    let proto_prof = protocol.clone();
                    let url_prof = endpoint_url.clone();
                    let model_prof = model.clone();
                    let pid_clone = pid.clone();
                    profile_row = profile_row.child(choice_pill(
                        pname.clone(),
                        selected,
                        pal.accent,
                        pal.soft_tint,
                        theme,
                        move || {
                            let mut next = cfg_prof.clone();
                            next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                                protocol: proto_prof.clone(),
                                provider_profile_id: Some(pid_clone.clone()),
                                endpoint_url: url_prof.clone(),
                                model: model_prof.clone(),
                            });
                            b_prof.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_prof.clone(),
                                config: next,
                            });
                        },
                    ));
                }
                card = card.child(profile_row);
            }

            let endpoint_draft = sig.live_endpoint_draft.get();
            let model_draft = sig.live_model_draft.get();
            let dirty = endpoint_draft.trim() != endpoint_url.as_deref().unwrap_or("").trim()
                || model_draft.trim() != model.trim();

            let b_save = bridge.clone();
            let bid_save = bot.id.clone();
            let cfg_save = cfg.clone();
            let proto_save = protocol.clone();
            let prof_save = provider_profile_id.clone();

            card = card
                .child(styled_input(
                    endpoint_draft.clone(),
                    locale.tr(
                        "WebSocket URL (e.g. ws://127.0.0.1:8099/v1/realtime)",
                        "WebSocket 地址（如 ws://127.0.0.1:8099/v1/realtime）",
                        "WebSocket 位址（如 ws://127.0.0.1:8099/v1/realtime）",
                    ),
                    pal.accent,
                    theme,
                    false,
                    move |v| sig.live_endpoint_draft.set(v),
                ))
                .child(styled_input(
                    model_draft.clone(),
                    locale.tr(
                        "Realtime model ID (e.g. gpt-realtime)",
                        "实时模型名（如 gpt-realtime）",
                        "即時模型名稱（如 gpt-realtime）",
                    ),
                    pal.accent,
                    theme,
                    false,
                    move |v| sig.live_model_draft.set(v),
                ));

            if dirty {
                card = card.child(view().w_full().flex_row().justify_end().child(pill_button(
                    locale.tr("Save backend", "保存后端", "儲存後端"),
                    Some(icons::check()),
                    pal.soft_tint,
                    theme.surface_hover,
                    pal.accent,
                    None,
                    move || {
                        let ep = sig.live_endpoint_draft.get().trim().to_string();
                        let mdl = sig.live_model_draft.get().trim().to_string();
                        let mut next = cfg_save.clone();
                        next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                            protocol: proto_save.clone(),
                            provider_profile_id: prof_save.clone(),
                            endpoint_url: (!ep.is_empty()).then_some(ep),
                            model: if mdl.is_empty() {
                                DEFAULT_NATIVE_REALTIME_MODEL.to_string()
                            } else {
                                mdl
                            },
                        });
                        b_save.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_save.clone(),
                            config: next,
                        });
                    },
                )));
            }
        }
        Some(BotLiveBackendSelection::Composed {
            brain_source, stt, ..
        }) => {
            let (brain_is_gateway, brain_profile_id, brain_model) = match &brain_source {
                BotLiveBrainSource::Gateway { model } => (true, None, model.clone()),
                BotLiveBrainSource::Provider {
                    provider_profile_id,
                    model,
                } => (false, Some(provider_profile_id.clone()), model.clone()),
            };

            let b_gw = bridge.clone();
            let bid_gw = bot.id.clone();
            let cfg_gw = cfg.clone();
            let stt_gw = stt.clone();
            let mdl_gw = brain_model.clone();

            let mut brain_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(choice_pill(
                    "Model Gateway",
                    brain_is_gateway,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_gw.clone();
                        next.backend = Some(BotLiveBackendSelection::Composed {
                            brain_source: BotLiveBrainSource::Gateway {
                                model: mdl_gw.clone(),
                            },
                            stt: stt_gw.clone(),
                            tts: BotLiveTtsConfig::Off,
                        });
                        b_gw.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_gw.clone(),
                            config: next,
                        });
                    },
                ));

            for (pid, pname) in &snap.live_provider_profiles {
                let selected =
                    !brain_is_gateway && brain_profile_id.as_deref() == Some(pid.as_str());
                let b_bp = bridge.clone();
                let bid_bp = bot.id.clone();
                let cfg_bp = cfg.clone();
                let stt_bp = stt.clone();
                let mdl_bp = brain_model.clone();
                let pid_bp = pid.clone();
                brain_row = brain_row.child(choice_pill(
                    pname.clone(),
                    selected,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_bp.clone();
                        next.backend = Some(BotLiveBackendSelection::Composed {
                            brain_source: BotLiveBrainSource::Provider {
                                provider_profile_id: pid_bp.clone(),
                                model: mdl_bp.clone(),
                            },
                            stt: stt_bp.clone(),
                            tts: BotLiveTtsConfig::Off,
                        });
                        b_bp.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_bp.clone(),
                            config: next,
                        });
                    },
                ));
            }

            let model_draft = sig.live_model_draft.get();
            let dirty = model_draft.trim() != brain_model.trim();

            card = card.child(brain_row).child(styled_input(
                model_draft.clone(),
                locale.tr(
                    "Vision model ID (e.g. claude-sonnet-4-5, gpt-5.4)",
                    "视觉模型名（如 claude-sonnet-4-5、gpt-5.4）",
                    "視覺模型名稱（如 claude-sonnet-4-5、gpt-5.4）",
                ),
                pal.accent,
                theme,
                false,
                move |v| sig.live_model_draft.set(v),
            ));

            if dirty {
                let b_save = bridge.clone();
                let bid_save = bot.id.clone();
                let cfg_save = cfg.clone();
                let brain_save = brain_source.clone();
                let stt_save = stt.clone();
                card = card.child(view().w_full().flex_row().justify_end().child(pill_button(
                    locale.tr("Save backend", "保存后端", "儲存後端"),
                    Some(icons::check()),
                    pal.soft_tint,
                    theme.surface_hover,
                    pal.accent,
                    None,
                    move || {
                        let mdl = sig.live_model_draft.get().trim().to_string();
                        let resolved_mdl = if mdl.is_empty() {
                            DEFAULT_COMPOSED_BRAIN_MODEL.to_string()
                        } else {
                            mdl
                        };
                        let next_brain = match &brain_save {
                            BotLiveBrainSource::Gateway { .. } => BotLiveBrainSource::Gateway {
                                model: resolved_mdl,
                            },
                            BotLiveBrainSource::Provider {
                                provider_profile_id,
                                ..
                            } => BotLiveBrainSource::Provider {
                                provider_profile_id: provider_profile_id.clone(),
                                model: resolved_mdl,
                            },
                        };
                        let mut next = cfg_save.clone();
                        next.backend = Some(BotLiveBackendSelection::Composed {
                            brain_source: next_brain,
                            stt: stt_save.clone(),
                            tts: BotLiveTtsConfig::Off,
                        });
                        b_save.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_save.clone(),
                            config: next,
                        });
                    },
                )));
            }
        }
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => {}
    }

    card.child(
        text(live_backend_privacy_hint(cfg.backend.as_ref(), locale))
            .text_size(px(10.5))
            .text_color(theme.fg_muted),
    )
}
fn readiness_row(
    label: &str,
    detail: Option<String>,
    support: BotLiveCapabilitySupport,
    locale: crate::bridge::BotSpaceLocale,
    theme: SpaceTheme,
) -> impl IntoElement {
    let (dot_color, badge_bg, badge_fg) = capability_status_colors(support, theme);
    let status_text = capability_status_label(support, locale);

    let mut left = view().flex_1().min_w(px(0.0)).gap(px(1.0)).child(
        text(label.to_string())
            .text_size(px(12.0))
            .text_color(theme.fg)
            .truncate(),
    );
    if let Some(sub) = detail.filter(|s| !s.trim().is_empty()) {
        left = left.child(
            text(sub)
                .text_size(px(10.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    view()
        .w_full()
        .py(px(3.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(left)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(7.0))
                .py(px(2.0))
                .rounded_full()
                .bg(badge_bg)
                .child(view().size(px(6.0)).rounded_full().bg(dot_color))
                .child(
                    text(status_text)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(badge_fg),
                ),
        )
}

fn render_bot_device_stage_card(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let caps = &snap.device_stage_capabilities;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);

    let active_browser = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == crate::bridge::BotStageModality::Browser);
    let active_computer = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == crate::bridge::BotStageModality::Computer);
    let active_phone = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == crate::bridge::BotStageModality::Phone);

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::layers())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Device Live Stage", "设备伴随舞台", "裝置伴隨舞台"),
                        theme,
                    )),
            )
            .child(badge_pill(
                if active_browser || active_computer || active_phone {
                    locale.tr("Active", "运行中", "執行中")
                } else {
                    locale.tr("On demand", "按需展开", "按需展開")
                },
                if active_browser || active_computer || active_phone {
                    with_alpha(theme.success, 0.14)
                } else {
                    theme.surface_subtle
                },
                if active_browser || active_computer || active_phone {
                    theme.success
                } else {
                    theme.fg_muted
                },
            )),
    );

    // Quick-launch row for Embedded Browser, Computer Use, and connected Phones.
    let mut launch_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));

    if caps.browser_available || active_browser {
        let b = bridge.clone();
        let bid = bot.id.clone();
        launch_row = launch_row.child(pill_button(
            locale.tr("Open browser", "打开浏览器", "開啟瀏覽器"),
            Some(icons::globe()),
            if active_browser {
                pal.soft_tint
            } else {
                theme.surface_subtle
            },
            theme.surface_hover,
            if active_browser {
                pal.accent
            } else {
                theme.fg_secondary
            },
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: crate::bridge::BotStageModality::Browser,
                    target_id: None,
                });
            },
        ));
    }

    if caps.computer_available || active_computer {
        let b = bridge.clone();
        let bid = bot.id.clone();
        launch_row = launch_row.child(pill_button(
            locale.tr("View desktop", "查看桌面", "查看桌面"),
            Some(icons::monitor()),
            if active_computer {
                pal.soft_tint
            } else {
                theme.surface_subtle
            },
            theme.surface_hover,
            if active_computer {
                pal.accent
            } else {
                theme.fg_secondary
            },
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: crate::bridge::BotStageModality::Computer,
                    target_id: None,
                });
            },
        ));
    }

    for (device_id, display_name) in &caps.connected_phones {
        let b = bridge.clone();
        let bid = bot.id.clone();
        let did = device_id.clone();
        let label = locale.tr_fmt(
            "Phone · {name}",
            "手机 · {name}",
            "手機 · {name}",
            &[("name", display_name.clone())],
        );
        launch_row = launch_row.child(pill_button(
            &label,
            Some(icons::smartphone()),
            if active_phone {
                pal.soft_tint
            } else {
                theme.surface_subtle
            },
            theme.surface_hover,
            if active_phone {
                pal.accent
            } else {
                theme.fg_secondary
            },
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: crate::bridge::BotStageModality::Phone,
                    target_id: Some(did.clone()),
                });
            },
        ));
    }

    if !caps.browser_available
        && !caps.computer_available
        && caps.connected_phones.is_empty()
        && !active_browser
        && !active_computer
        && !active_phone
    {
        card = card.child(
            text(locale.tr(
                "Connect a browser, desktop driver, or phone to preview and take over directly alongside chat.",
                "就绪浏览器、桌面驱动或配对手机后，可直接在对话旁按需展开实时画面并人工接管。",
                "就緒瀏覽器、桌面驅動或配對手機後，可直接在對話旁按需展開即時畫面並人工接管。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    } else {
        card = card.child(launch_row);
    }

    // Quiet auto-open toggle (defaults to off per spec §3.2.C).
    let auto_open = caps.auto_open_stage_on_control;
    let b_toggle = bridge.clone();
    card = card.child(
        view()
            .w_full()
            .pt(px(4.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(1.0))
                    .child(
                        text(locale.tr(
                            "Auto-open stage on device control",
                            "控制设备时自动展开舞台",
                            "控制裝置時自動展開舞台",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg),
                    )
                    .child(
                        text(locale.tr(
                            "Off keeps routine runs quiet in the bottom bar; handoffs always prompt",
                            "关闭时后台运行仅显示底部状态条，需人工接管时仍会提示",
                            "關閉時後台執行僅顯示底部狀態列，需人工接管時仍會提示",
                        ))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(toggle_switch(auto_open, pal.accent, theme, move || {
                b_toggle.send(BotSpaceCommand::SetBotAutoOpenLiveStage(!auto_open));
            })),
    );

    card
}

fn render_bot_host_environment_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    home_dir: String,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let expanded = sig.readiness_expanded.get();
    let b_refresh = bridge.clone();
    let b_copy_home = bridge.clone();
    let home_copy = home_dir.clone();
    let host_label = if status.authority_host_label.trim().is_empty() {
        locale.tr("This computer", "本机", "本機").to_string()
    } else {
        status.authority_host_label.clone()
    };

    let (ready_badge, ready_bg, ready_fg) =
        if let Some(caps) = snap.live_platform_capabilities.as_ref() {
            let cua_ok = caps.cua_driver_meets_floor;
            let audio_ok = caps.audio_capture == BotLiveCapabilitySupport::Full
                && caps.audio_playback == BotLiveCapabilitySupport::Full;
            let checks = [
                cua_ok,
                audio_ok,
                caps.physical_input_monitor == BotLiveCapabilitySupport::Full,
                caps.click_through_overlay == BotLiveCapabilitySupport::Full,
                caps.capture_hud_exclusion == BotLiveCapabilitySupport::Full,
                caps.virtual_desktop_fallback == BotLiveCapabilitySupport::Full,
            ];
            let ready_count = checks.iter().filter(|&&ok| ok).count();
            if ready_count == checks.len() {
                (
                    locale.tr("All ready", "全部就绪", "全部就緒").to_string(),
                    with_alpha(theme.success, 0.13),
                    theme.success,
                )
            } else {
                (
                    locale.tr_fmt(
                        "{ready}/{total} ready",
                        "{ready}/{total} 项就绪",
                        "{ready}/{total} 項就緒",
                        &[
                            ("ready", ready_count.to_string()),
                            ("total", checks.len().to_string()),
                        ],
                    ),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )
            }
        } else {
            (
                locale.tr("Not checked", "未检测", "未檢測").to_string(),
                theme.surface_subtle,
                theme.fg_muted,
            )
        };

    let mut card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::laptop())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(host_label)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill(
                            locale.tr("Local", "本机", "本機"),
                            with_alpha(theme.success, 0.13),
                            theme.success,
                        )),
                )
                .child(badge_pill(ready_badge, ready_bg, ready_fg)),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    button()
                        .on_press(move || sig.readiness_expanded.set(!sig.readiness_expanded.get()))
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(9.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(locale.tr(
                                "Diagnostics & workspace directory",
                                "环境诊断与工作目录",
                                "環境診斷與工作目錄",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary)
                            .truncate(),
                        )
                        .child(
                            svg(if expanded {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(icon_btn(
                    icons::refresh_cw(),
                    28.0,
                    12.5,
                    theme.fg_muted,
                    theme.surface_hover,
                    Some(theme.surface_subtle),
                    move || {
                        b_refresh.send(BotSpaceCommand::RefreshBotLiveCapabilities);
                    },
                )),
        );

    if expanded {
        if !home_dir.is_empty() {
            let b_c = b_copy_home;
            let hc = home_copy;
            let display_home = shorten_display_path(&home_dir);
            card = card.child(
                view()
                    .w_full()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(9.0))
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        text(display_home)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(icon_btn(
                        icons::copy(),
                        22.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || b_c.send(BotSpaceCommand::CopyText(hc.clone())),
                    )),
            );
        }

        if let Some(caps) = snap.live_platform_capabilities.as_ref() {
            let cua_support = if caps.cua_driver_meets_floor {
                BotLiveCapabilitySupport::Full
            } else if caps.cua_driver_version.is_some() {
                BotLiveCapabilitySupport::Degraded
            } else {
                BotLiveCapabilitySupport::Unavailable
            };
            let cua_detail = match caps.cua_driver_version.as_deref() {
                Some(ver) if caps.cua_persistent_transport => {
                    Some(format!("cua-driver {ver} · MCP"))
                }
                Some(ver) => Some(format!("cua-driver {ver}")),
                None => Some(
                    locale
                        .tr(
                            "cua-driver >= 0.79.3 required",
                            "需要 cua-driver >= 0.79.3",
                            "需要 cua-driver >= 0.79.3",
                        )
                        .to_string(),
                ),
            };
            let audio_support = match (caps.audio_capture, caps.audio_playback) {
                (BotLiveCapabilitySupport::Full, BotLiveCapabilitySupport::Full) => {
                    BotLiveCapabilitySupport::Full
                }
                (BotLiveCapabilitySupport::Unavailable, BotLiveCapabilitySupport::Unavailable) => {
                    BotLiveCapabilitySupport::Unavailable
                }
                _ => BotLiveCapabilitySupport::Degraded,
            };

            card = card
                .child(view().w_full().h(px(1.0)).bg(theme.border_subtle))
                .child(info_row(
                    locale.tr("Display server", "显示会话", "顯示工作階段"),
                    display_server_label(caps.display_server, locale).to_string(),
                    theme,
                ))
                .child(readiness_row(
                    locale.tr("Desktop driver", "桌面执行驱动", "桌面執行驅動"),
                    cua_detail,
                    cua_support,
                    locale,
                    theme,
                ))
                .child(readiness_row(
                    locale.tr(
                        "Audio capture & playback",
                        "音频采集与播放",
                        "音訊採集與播放",
                    ),
                    None,
                    audio_support,
                    locale,
                    theme,
                ))
                .child(readiness_row(
                    locale.tr(
                        "Global physical input monitor",
                        "全局物理输入监听",
                        "全域物理輸入監聽",
                    ),
                    None,
                    caps.physical_input_monitor,
                    locale,
                    theme,
                ))
                .child(readiness_row(
                    locale.tr("Click-through overlay", "点击穿透标注层", "點擊穿透標註層"),
                    None,
                    caps.click_through_overlay,
                    locale,
                    theme,
                ))
                .child(readiness_row(
                    locale.tr("HUD capture exclusion", "截屏隐藏浮条", "截圖隱藏浮條"),
                    None,
                    caps.capture_hud_exclusion,
                    locale,
                    theme,
                ))
                .child(readiness_row(
                    locale.tr(
                        "Virtual desktop fallback",
                        "隔离虚拟桌面回退",
                        "隔離虛擬桌面回退",
                    ),
                    None,
                    caps.virtual_desktop_fallback,
                    locale,
                    theme,
                ));

            if !caps.notes.is_empty() {
                card = card.child(view().w_full().h(px(1.0)).bg(theme.border_subtle));
                for note in caps.notes.iter().take(4) {
                    card = card.child(
                        text(note.clone())
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    );
                }
            }
        } else {
            card = card.child(
                text(locale.tr(
                    "Click refresh to inspect desktop driver, audio, and overlay support.",
                    "点击右侧刷新按钮检查桌面驱动、音频与浮层支持状态。",
                    "點擊右側重新整理按鈕檢查桌面驅動、音訊與浮層支援狀態。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        }
    }

    card
}

/// Returns the local timezone offset in minutes east of UTC at `now_ms`.
fn local_tz_offset_minutes_at(now_ms: i64) -> i32 {
    let local_dt = chrono::DateTime::from_timestamp_millis(now_ms)
        .map(|utc| utc.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now);
    local_dt.offset().local_minus_utc() / 60
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalizedSnoozePreset {
    key: String,
    label: String,
    until_ms: i64,
}

fn localize_snooze_preset_label(key: &str, fallback: &str, locale: BotSpaceLocale) -> String {
    vibex_ui::bot::bot_snooze_preset_label_for_locale(key, fallback, locale.shared())
}

/// Builds smart Snooze presets for an explicit timezone offset (minutes east of UTC)
/// with localized labels for deterministic rendering and unit testing.
fn build_localized_snooze_presets(
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> Vec<LocalizedSnoozePreset> {
    build_smart_snooze_presets(now_ms, tz_offset_minutes)
        .into_iter()
        .map(|preset| LocalizedSnoozePreset {
            label: localize_snooze_preset_label(&preset.key, &preset.label, locale),
            key: preset.key,
            until_ms: preset.until_ms,
        })
        .collect()
}

/// Snooze quick buttons are only meaningful on items currently waiting on user input.
fn should_show_item_snooze_actions(status: BotItemStatus) -> bool {
    matches!(status, BotItemStatus::NeedsYou)
}

fn format_item_number_badge(number: u64) -> Option<String> {
    (number > 0).then(|| format!("#{number}"))
}

fn format_pr_ref_badge(number: u64) -> String {
    format!("PR #{number}")
}

fn item_number_chip(
    label: String,
    code_family: SharedString,
    theme: SpaceTheme,
) -> impl IntoElement {
    view()
        .px(px(5.0))
        .py(px(1.5))
        .rounded(px(5.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            text(label)
                .font_family(code_family)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
}

fn build_item_number_index(
    status: &BotStatusSnapshot,
    digest: Option<&BotTodayDigest>,
) -> HashMap<BotItemId, u64> {
    let mut index = HashMap::new();
    for item in &status.open_items {
        if item.number > 0 {
            index.insert(item.id.clone(), item.number);
        }
    }
    for entry in &status.needs_you {
        if let (Some(id), Some(number)) = (&entry.item_id, entry.item_number)
            && number > 0
        {
            index.entry(id.clone()).or_insert(number);
        }
    }
    if let Some(digest) = digest {
        for entry in digest.blockers.iter().chain(digest.delivered.iter()) {
            if let (Some(id), Some(number)) = (&entry.item_id, entry.item_number)
                && number > 0
            {
                index.entry(id.clone()).or_insert(number);
            }
        }
    }
    index
}

fn resolve_wait_topic_label(
    session_id: &VibexSessionId,
    home_session_id: Option<&VibexSessionId>,
    topics: &[BotHomeSessionSummary],
    bot_name: &str,
    locale: BotSpaceLocale,
) -> String {
    if let Some(summary) = topics.iter().find(|topic| &topic.session_id == session_id) {
        return direct_topic_display_title(summary, bot_name, locale);
    }
    if home_session_id.is_some_and(|home| home == session_id) {
        return locale.tr("Main", "主话题", "主話題").to_string();
    }
    locale.tr("Topic", "话题", "話題").to_string()
}

fn format_wait_due_label_with_offset(
    due_at_ms: i64,
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> String {
    use chrono::{Datelike as _, Duration, FixedOffset, TimeZone as _, Utc};

    let delta_ms = due_at_ms.saturating_sub(now_ms);
    if delta_ms <= 0 {
        return locale.tr("Due now", "即将触发", "即將觸發").to_string();
    }
    if delta_ms < 60_000 {
        return locale.tr("In <1m", "1 分钟内", "1 分鐘內").to_string();
    }

    let clamped_offset_secs = tz_offset_minutes.clamp(-14 * 60, 14 * 60) * 60;
    let offset = FixedOffset::east_opt(clamped_offset_secs)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset valid"));
    let due_local = Utc
        .timestamp_millis_opt(due_at_ms)
        .single()
        .map(|dt| dt.with_timezone(&offset));
    let now_local = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .map(|dt| dt.with_timezone(&offset));
    let time_hm = due_local
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_else(|| "--:--".to_string());

    if delta_ms < 3_600_000 {
        let minutes = (delta_ms / 60_000).max(1);
        return locale.tr_fmt(
            "In {minutes}m · {time}",
            "{minutes} 分钟后 · {time}",
            "{minutes} 分鐘後 · {time}",
            &[("minutes", minutes.to_string()), ("time", time_hm)],
        );
    }

    if delta_ms < 86_400_000 {
        let hours = delta_ms / 3_600_000;
        let rem_minutes = (delta_ms % 3_600_000) / 60_000;
        if rem_minutes == 0 {
            return locale.tr_fmt(
                "In {hours}h · {time}",
                "{hours} 小时后 · {time}",
                "{hours} 小時後 · {time}",
                &[("hours", hours.to_string()), ("time", time_hm)],
            );
        }
        return locale.tr_fmt(
            "In {hours}h {minutes}m · {time}",
            "{hours} 小时 {minutes} 分后 · {time}",
            "{hours} 小時 {minutes} 分後 · {time}",
            &[
                ("hours", hours.to_string()),
                ("minutes", rem_minutes.to_string()),
                ("time", time_hm),
            ],
        );
    }

    if let (Some(due_dt), Some(now_dt)) = (due_local, now_local) {
        let due_date = due_dt.date_naive();
        let now_date = now_dt.date_naive();
        if due_date == now_date + Duration::days(1) {
            return locale.tr_fmt(
                "Tomorrow {time}",
                "明天 {time}",
                "明天 {time}",
                &[("time", time_hm)],
            );
        }
        if due_date.year() == now_date.year() {
            return due_dt.format("%m-%d %H:%M").to_string();
        }
        return due_dt.format("%Y-%m-%d %H:%M").to_string();
    }

    time_hm
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BotWaitDisplayRow {
    wait_id: BotWaitId,
    session_id: VibexSessionId,
    kind: BotWaitKind,
    prompt: String,
    due_label: String,
    is_due_now: bool,
    topic_label: String,
    is_current_topic: bool,
    can_jump_to_topic: bool,
    linked_item_number: Option<u64>,
}

#[allow(clippy::too_many_arguments)]
fn build_wait_display_rows(
    waits: &[BotWait],
    active_session_id: Option<&VibexSessionId>,
    home_session_id: Option<&VibexSessionId>,
    topics: &[BotHomeSessionSummary],
    bot_name: &str,
    item_numbers: &HashMap<BotItemId, u64>,
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> Vec<BotWaitDisplayRow> {
    let mut ordered: Vec<&BotWait> = waits.iter().collect();
    ordered.sort_by(|a, b| {
        let a_current = active_session_id.is_some_and(|sid| sid == &a.session_id);
        let b_current = active_session_id.is_some_and(|sid| sid == &b.session_id);
        b_current
            .cmp(&a_current)
            .then_with(|| a.due_at_ms.cmp(&b.due_at_ms))
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });

    ordered
        .into_iter()
        .map(|wait| {
            let is_current_topic = active_session_id.is_some_and(|sid| sid == &wait.session_id);
            let is_navigable_topic = home_session_id == Some(&wait.session_id)
                || topics
                    .iter()
                    .any(|topic| topic.session_id == wait.session_id);
            let can_jump_to_topic = !is_current_topic && is_navigable_topic;
            let topic_label = resolve_wait_topic_label(
                &wait.session_id,
                home_session_id,
                topics,
                bot_name,
                locale,
            );
            let linked_item_number = wait
                .item_id
                .as_ref()
                .and_then(|id| item_numbers.get(id).copied());
            let due_label = format_wait_due_label_with_offset(
                wait.due_at_ms,
                now_ms,
                tz_offset_minutes,
                locale,
            );
            BotWaitDisplayRow {
                wait_id: wait.id.clone(),
                session_id: wait.session_id.clone(),
                kind: wait.kind,
                prompt: wait.prompt.clone(),
                due_label,
                is_due_now: wait.due_at_ms <= now_ms,
                topic_label,
                is_current_topic,
                can_jump_to_topic,
                linked_item_number,
            }
        })
        .collect()
}

/// Renders the standalone Follow-ups (`bot_items`) card. Returns `None` when empty.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn render_bot_items_card(
    status: &BotStatusSnapshot,
    code_family: &SharedString,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    recompute_snooze_on_press: bool,
) -> Option<View> {
    render_bot_items_card_with_limit(
        status,
        code_family,
        theme,
        bridge,
        locale,
        now_ms,
        tz_offset_minutes,
        recompute_snooze_on_press,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_bot_items_card_with_limit(
    status: &BotStatusSnapshot,
    code_family: &SharedString,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    recompute_snooze_on_press: bool,
    display_limit: Option<usize>,
    on_toggle_expand: Option<Rc<dyn Fn()>>,
) -> Option<View> {
    if status.open_items.is_empty() {
        return None;
    }

    let bot_id = &status.bot.id;
    let partitioned = partition_bot_items(&status.open_items, BotItemFilter::All, now_ms);
    let snooze_presets = build_localized_snooze_presets(now_ms, tz_offset_minutes, locale);
    let total_count = status.open_items.len();
    let needs_you_count = status
        .open_items
        .iter()
        .filter(|item| item.status == BotItemStatus::NeedsYou)
        .count();

    let mut header_right = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0));
    if needs_you_count > 0 {
        header_right = header_right.child(badge_pill(
            locale.tr_fmt(
                "{count} need you",
                "{count} 待确认",
                "{count} 待確認",
                &[("count", needs_you_count.to_string())],
            ),
            with_alpha(theme.warning, 0.14),
            theme.warning,
        ));
    }
    header_right = header_right.child(badge_pill(
        total_count.to_string(),
        theme.surface_subtle,
        theme.fg_muted,
    ));

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(section_header(
                locale.tr("Follow-ups", "跟进事项", "跟進事項"),
                theme,
            ))
            .child(header_right),
    );

    let ordered_items: Vec<_> = partitioned
        .active
        .into_iter()
        .chain(partitioned.stale)
        .collect();
    let max_items = display_limit.unwrap_or(8).min(ordered_items.len());
    for item in ordered_items.iter().take(max_items) {
        let stale = is_item_stale(item, now_ms);
        let snoozed = item.snoozed_until_ms.is_some_and(|until| until > now_ms);
        let (status_label, status_bg, status_fg) = match item.status {
            BotItemStatus::NeedsYou => (
                locale.tr("Needs you", "待确认", "待確認"),
                with_alpha(theme.warning, 0.16),
                theme.warning,
            ),
            BotItemStatus::Working => (
                locale.tr("Working", "进行中", "進行中"),
                with_alpha(theme.primary, 0.13),
                theme.primary,
            ),
            BotItemStatus::Waiting => (
                locale.tr("Waiting", "等待中", "等待中"),
                theme.surface_card,
                theme.fg_secondary,
            ),
            BotItemStatus::Planned => (
                locale.tr("Planned", "已计划", "已規劃"),
                theme.surface_card,
                theme.fg_secondary,
            ),
            BotItemStatus::Done => (
                locale.tr("Done", "已完成", "已完成"),
                with_alpha(theme.success, 0.14),
                theme.success,
            ),
            BotItemStatus::Canceled => (
                locale.tr("Canceled", "已取消", "已取消"),
                theme.surface_card,
                theme.fg_muted,
            ),
        };

        let mut title_row = view().w_full().flex_row().items_center().gap(px(5.0));
        if let Some(num_label) = format_item_number_badge(item.number) {
            title_row = title_row.child(item_number_chip(num_label, code_family.clone(), theme));
        }
        title_row = title_row.child(
            text(item.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );

        let b_done = bridge.clone();
        let bid_done = bot_id.clone();
        let iid_done = item.id.clone();
        let b_cancel = bridge.clone();
        let bid_cancel = bot_id.clone();
        let iid_cancel = item.id.clone();

        let mut meta_badges = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(badge_pill(status_label, status_bg, status_fg));
        for pr in item
            .linked_pr_refs
            .iter()
            .filter(|pr| pr.number > 0)
            .take(3)
        {
            let pr_label = format_pr_ref_badge(pr.number);
            if let Some(url) = pr
                .url
                .as_deref()
                .map(str::trim)
                .filter(|u| {
                    !u.is_empty()
                        && matches!(
                            vibex_ui::markdown::markdown_link_kind(u),
                            vibex_ui::markdown::MarkdownLinkKind::Web
                        )
                })
                .map(ToOwned::to_owned)
            {
                let b_pr = bridge.clone();
                meta_badges = meta_badges.child(
                    button()
                        .on_press(move || {
                            b_pr.send(BotSpaceCommand::OpenExternalUrl(url.clone()));
                        })
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(with_alpha(theme.primary, 0.12))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .transition_colors()
                        .duration(120.0)
                        .ease_out()
                        .hover(move |s| s.bg(with_alpha(theme.primary, 0.22)))
                        .active(|s| s.scale(0.96))
                        .child(
                            text(pr_label)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.primary),
                        ),
                );
            } else {
                meta_badges = meta_badges.child(badge_pill(
                    pr_label,
                    with_alpha(theme.primary, 0.12),
                    theme.primary,
                ));
            }
        }
        if stale {
            meta_badges = meta_badges.child(badge_pill(
                locale.tr("Stale >5d", "已滞留 >5天", "已滯留 >5天"),
                with_alpha(theme.warning, 0.16),
                theme.warning,
            ));
        }
        if snoozed {
            meta_badges = meta_badges.child(badge_pill(
                locale.tr("Snoozed", "已延后", "已延後"),
                theme.surface_card,
                theme.fg_muted,
            ));
        }

        let compact_actions = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(pill_button(
                locale.tr("Done", "完成", "完成"),
                Some(icons::check()),
                with_alpha(theme.success, 0.13),
                with_alpha(theme.success, 0.22),
                theme.success,
                None,
                move || {
                    b_done.send(BotSpaceCommand::UpdateItemStatus {
                        bot_id: bid_done.clone(),
                        item_id: iid_done.clone(),
                        status: BotItemStatus::Done,
                    })
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                11.5,
                theme.fg_muted,
                with_alpha(theme.danger, 0.14),
                None,
                move || {
                    b_cancel.send(BotSpaceCommand::UpdateItemStatus {
                        bot_id: bid_cancel.clone(),
                        item_id: iid_cancel.clone(),
                        status: BotItemStatus::Canceled,
                    })
                },
            ));

        let meta_and_actions = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(meta_badges)
            .child(compact_actions);

        let mut row_box = view()
            .w_full()
            .px(px(9.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .bg(theme.surface_subtle)
            .gap(px(6.0))
            .child(title_row)
            .child(meta_and_actions);

        if should_show_item_snooze_actions(item.status) && !snooze_presets.is_empty() {
            let mut snooze_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .pr(px(2.0))
                        .child(
                            svg(icons::clock())
                                .size(px(10.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("Snooze", "稍后提醒", "稍後提醒"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        ),
                );
            for preset in snooze_presets.iter().take(2) {
                let b_snz = bridge.clone();
                let bid_snz = bot_id.clone();
                let iid_snz = item.id.clone();
                let preset_key = preset.key.clone();
                let until_ms = preset.until_ms;
                snooze_row = snooze_row.child(pill_button(
                    preset.label.clone(),
                    None,
                    theme.surface_card,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border_subtle),
                    move || {
                        let effective_until_ms = if recompute_snooze_on_press {
                            let press_now_ms = unix_timestamp_ms();
                            let press_tz = local_tz_offset_minutes_at(press_now_ms);
                            build_smart_snooze_presets(press_now_ms, press_tz)
                                .into_iter()
                                .find(|p| p.key == preset_key)
                                .map(|p| p.until_ms)
                                .unwrap_or_else(|| until_ms.max(press_now_ms + 3 * 3_600_000))
                        } else {
                            until_ms
                        };
                        b_snz.send(BotSpaceCommand::SnoozeItem {
                            bot_id: bid_snz.clone(),
                            item_id: iid_snz.clone(),
                            until_ms: effective_until_ms,
                        })
                    },
                ));
            }
            row_box = row_box.child(snooze_row);
        }

        card = card.child(row_box);
    }

    if let Some(on_toggle) = on_toggle_expand
        && ordered_items.len() > 3
    {
        let is_collapsed = display_limit.is_some_and(|limit| ordered_items.len() > limit);
        let toggle_label = if is_collapsed {
            locale.tr_fmt(
                "Show all ({count})",
                "展开全部（{count}）",
                "展開全部（{count}）",
                &[("count", ordered_items.len().to_string())],
            )
        } else {
            locale.tr("Show less", "收起", "收合").to_string()
        };
        card = card.child(expand_list_toggle_btn(toggle_label, theme, move || {
            on_toggle()
        }));
    }

    Some(card)
}

/// Renders the standalone Pending watches (`bot_waits`) card. Returns `None` when empty.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn render_bot_waits_card(
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    digest: Option<&BotTodayDigest>,
    code_family: &SharedString,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
) -> Option<View> {
    render_bot_waits_card_with_limit(
        status,
        active_session_id,
        home_sessions,
        digest,
        code_family,
        pal,
        theme,
        bridge,
        locale,
        now_ms,
        tz_offset_minutes,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_bot_waits_card_with_limit(
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    digest: Option<&BotTodayDigest>,
    code_family: &SharedString,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    display_limit: Option<usize>,
    on_toggle_expand: Option<Rc<dyn Fn()>>,
) -> Option<View> {
    if status.pending_waits.is_empty() {
        return None;
    }

    let bot_id = &status.bot.id;
    let item_numbers = build_item_number_index(status, digest);
    let rows = build_wait_display_rows(
        &status.pending_waits,
        active_session_id,
        status.bot.home_session_id.as_ref(),
        home_sessions,
        &status.bot.name,
        &item_numbers,
        now_ms,
        tz_offset_minutes,
        locale,
    );
    let total_waits = rows.len();
    let max_waits = display_limit.unwrap_or(6).min(total_waits);

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_header(
                locale.tr("Pending watches", "挂起监听", "掛起監聽"),
                theme,
            ))
            .child(badge_pill(
                status.pending_waits.len().to_string(),
                theme.surface_subtle,
                theme.fg_muted,
            )),
    );

    for row in rows.into_iter().take(max_waits) {
        let kind_label = match row.kind {
            BotWaitKind::CheckBack => locale.tr("Check back", "定时回查", "定時回查"),
            BotWaitKind::WatchPr => locale.tr("PR watch", "PR 监听", "PR 監聽"),
            BotWaitKind::QuotaResume => locale.tr("Quota resume", "配额恢复", "配額恢復"),
        };

        let mut meta_badges = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(badge_pill(
                kind_label,
                with_alpha(theme.primary, 0.13),
                theme.primary,
            ));

        if let Some(item_num) = row.linked_item_number.and_then(format_item_number_badge) {
            meta_badges = meta_badges.child(item_number_chip(item_num, code_family.clone(), theme));
        }

        if row.is_current_topic {
            meta_badges = meta_badges.child(
                view()
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .px(px(6.5))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        svg(icons::message_circle())
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(pal.accent),
                    )
                    .child(
                        text(row.topic_label)
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(pal.accent)
                            .truncate(),
                    ),
            );
        } else if row.can_jump_to_topic {
            let b_topic = bridge.clone();
            let bid_topic = bot_id.clone();
            let sid_topic = row.session_id.clone();
            meta_badges = meta_badges.child(
                button()
                    .on_press(move || {
                        b_topic.send(BotSpaceCommand::SelectBotTopic {
                            bot_id: bid_topic.clone(),
                            session_id: sid_topic.clone(),
                        });
                    })
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .px(px(6.5))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(theme.surface_card)
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .cursor_pointer()
                    .transition_colors()
                    .duration(120.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .active(|s| s.scale(0.96))
                    .child(
                        svg(icons::message_circle())
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(row.topic_label)
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    ),
            );
        } else {
            meta_badges = meta_badges.child(
                view()
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .px(px(6.5))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(theme.surface_card)
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        svg(icons::message_circle())
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(row.topic_label)
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }

        let due_color = if row.is_due_now {
            theme.warning
        } else {
            theme.fg_muted
        };
        let due_row = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                svg(icons::clock())
                    .size(px(10.5))
                    .flex_shrink_0()
                    .text_color(due_color),
            )
            .child(
                text(row.due_label)
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .text_size(px(10.5))
                    .text_color(due_color)
                    .truncate(),
            );

        let b_cw = bridge.clone();
        let bid_cw = bot_id.clone();
        let wid_cw = row.wait_id.clone();

        card = card.child(
            view()
                .w_full()
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(4.0))
                        .child(meta_badges)
                        .child(
                            text(row.prompt)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(due_row),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    theme.fg_muted,
                    with_alpha(theme.danger, 0.14),
                    None,
                    move || {
                        b_cw.send(BotSpaceCommand::CancelWait {
                            bot_id: bid_cw.clone(),
                            wait_id: wid_cw.clone(),
                        })
                    },
                )),
        );
    }

    if let Some(on_toggle) = on_toggle_expand
        && total_waits > 3
    {
        let is_collapsed = display_limit.is_some_and(|limit| total_waits > limit);
        let toggle_label = if is_collapsed {
            locale.tr_fmt(
                "Show all ({count})",
                "展开全部（{count}）",
                "展開全部（{count}）",
                &[("count", total_waits.to_string())],
            )
        } else {
            locale.tr("Show less", "收起", "收合").to_string()
        };
        card = card.child(expand_list_toggle_btn(toggle_label, theme, move || {
            on_toggle()
        }));
    }

    Some(card)
}

#[cfg(test)]
mod live_copilot_inspector_tests {
    use super::*;
    use crate::bridge::BotSpaceLocale;

    #[test]
    fn loopback_endpoint_detection_matches_local_hosts_only() {
        assert!(is_loopback_endpoint("http://127.0.0.1:8178"));
        assert!(is_loopback_endpoint("ws://127.0.0.1:8099/v1/realtime"));
        assert!(is_loopback_endpoint("http://[::1]:8880/v1/audio"));
        assert!(is_loopback_endpoint("ws://localhost:8000/v1/realtime"));
        assert!(!is_loopback_endpoint("wss://api.openai.com/v1/realtime"));
        assert!(!is_loopback_endpoint("https://127.0.0.1.evil.example/v1"));
    }

    #[test]
    fn readiness_and_privacy_copy_have_no_trailing_ellipses() {
        let locales = [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ];
        let backends: [Option<BotLiveBackendSelection>; 6] = [
            None,
            Some(BotLiveBackendSelection::BotDefault {
                stt: BotLiveSttConfig::Off,
            }),
            Some(BotLiveBackendSelection::NativeRealtime {
                protocol: "openai_realtime_compat".to_string(),
                provider_profile_id: None,
                endpoint_url: Some("ws://127.0.0.1:8099/v1/realtime".to_string()),
                model: "qwen2.5-omni".to_string(),
            }),
            Some(BotLiveBackendSelection::NativeRealtime {
                protocol: "gemini_live".to_string(),
                provider_profile_id: None,
                endpoint_url: None,
                model: "gemini-2.5-flash-native-audio".to_string(),
            }),
            Some(BotLiveBackendSelection::Composed {
                brain_source: BotLiveBrainSource::Gateway {
                    model: "claude-sonnet-4-5".to_string(),
                },
                stt: BotLiveSttConfig::LocalLoopback {
                    base_url: "http://127.0.0.1:8178".to_string(),
                    language: None,
                },
                tts: BotLiveTtsConfig::Off,
            }),
            Some(BotLiveBackendSelection::Composed {
                brain_source: BotLiveBrainSource::Provider {
                    provider_profile_id: "p1".to_string(),
                    model: "gpt-5.4".to_string(),
                },
                stt: BotLiveSttConfig::Provider {
                    provider_profile_id: "p1".to_string(),
                    model: "whisper-1".to_string(),
                    language: None,
                },
                tts: BotLiveTtsConfig::SystemNative { voice: None },
            }),
        ];

        for locale in locales {
            for support in [
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Degraded,
                BotLiveCapabilitySupport::Unavailable,
            ] {
                let lbl = capability_status_label(support, locale);
                assert!(!lbl.is_empty());
                assert!(!lbl.ends_with('…') && !lbl.ends_with("..."));
            }
            for platform in [
                ComputerPlatform::Macos,
                ComputerPlatform::Windows,
                ComputerPlatform::LinuxX11,
                ComputerPlatform::LinuxWayland,
                ComputerPlatform::Unknown,
            ] {
                let lbl = display_server_label(platform, locale);
                assert!(!lbl.is_empty());
                assert!(!lbl.ends_with('…') && !lbl.ends_with("..."));
            }
            for backend in &backends {
                let hint = live_backend_privacy_hint(backend.as_ref(), locale);
                assert!(!hint.is_empty());
                assert!(!hint.ends_with('…') && !hint.ends_with("..."));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use chrono::{TimeZone as _, Utc};
    use nsh_core::{
        AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size, TextEngine,
        TextLayout,
        element::{IntoElement, Root, component},
    };
    use vibex_core::{
        AgentSessionSafety, BotItem, BotLookAroundConfig, BotMemoryConfig, BotPrRef, BotRecord,
        BotTodayEntry, BotWaitStatus, SessionToolSettings, WorkspaceId,
    };

    use super::*;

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

    struct MountedSnapshot {
        core: Core<FixedTextEngine>,
        parents: HashMap<NodeId, NodeId>,
        pressable: std::collections::HashSet<NodeId>,
        ordered_texts: Vec<(NodeId, String)>,
    }

    impl MountedSnapshot {
        fn all_texts(&self) -> Vec<String> {
            self.ordered_texts.iter().map(|(_, t)| t.clone()).collect()
        }

        fn find_clickable_ancestor(&self, text_match: &str) -> Option<NodeId> {
            let &(mut cur, _) = self
                .ordered_texts
                .iter()
                .find(|(_, value)| value == text_match)?;
            loop {
                if self.pressable.contains(&cur) {
                    return Some(cur);
                }
                cur = *self.parents.get(&cur)?;
            }
        }

        fn press_text(&mut self, text_match: &str) {
            let target = self
                .find_clickable_ancestor(text_match)
                .unwrap_or_else(|| panic!("clickable node for text {text_match:?} not found"));
            self.core
                .component_event(target, EventKind::Press, &EventPayload::None);
            let _ = self.core.commit();
        }
    }

    type OptionalViewFactory = Box<dyn FnOnce() -> Option<View>>;

    thread_local! {
        static TEST_VIEW_FACTORY: RefCell<Option<OptionalViewFactory>> =
            const { RefCell::new(None) };
        static TEST_VIEW_PRESENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[component]
    fn InspectorCardHarness() -> impl IntoElement {
        let factory = TEST_VIEW_FACTORY
            .with(|slot| slot.borrow_mut().take())
            .expect("test view factory populated");
        match factory() {
            Some(view_node) => {
                TEST_VIEW_PRESENT.with(|flag| flag.set(true));
                view_node
            }
            None => {
                TEST_VIEW_PRESENT.with(|flag| flag.set(false));
                view()
            }
        }
    }

    fn mount_optional_card(
        factory: impl FnOnce() -> Option<View> + 'static,
    ) -> Option<MountedSnapshot> {
        TEST_VIEW_PRESENT.with(|flag| flag.set(false));
        TEST_VIEW_FACTORY.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(factory));
        });
        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(340.0),
                height: Points(800.0),
            },
        );
        let root = Root::new::<InspectorCardHarness>(|| ());
        core.mount_root(&root);

        let mut parents = HashMap::new();
        let mut pressable = std::collections::HashSet::new();
        let mut ordered_texts = Vec::new();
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
        if !TEST_VIEW_PRESENT.with(|flag| flag.get()) {
            return None;
        }
        Some(MountedSnapshot {
            core,
            parents,
            pressable,
            ordered_texts,
        })
    }

    fn mount_items_card(
        status: &BotStatusSnapshot,
        bridge: &Arc<BotSpaceBridge>,
        locale: BotSpaceLocale,
        now_ms: i64,
        tz_offset_minutes: i32,
    ) -> Option<MountedSnapshot> {
        let status = status.clone();
        let bridge = bridge.clone();
        mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let code_family = SharedString::from("monospace");
            render_bot_items_card(
                &status,
                &code_family,
                theme,
                &bridge,
                locale,
                now_ms,
                tz_offset_minutes,
                false,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mount_waits_card(
        status: &BotStatusSnapshot,
        active_session_id: Option<&VibexSessionId>,
        home_sessions: &[BotHomeSessionSummary],
        digest: Option<&BotTodayDigest>,
        bridge: &Arc<BotSpaceBridge>,
        locale: BotSpaceLocale,
        now_ms: i64,
        tz_offset_minutes: i32,
    ) -> Option<MountedSnapshot> {
        let status = status.clone();
        let active_session_id = active_session_id.cloned();
        let home_sessions = home_sessions.to_vec();
        let digest = digest.cloned();
        let bridge = bridge.clone();
        mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let pal = bot_palette(status.bot.avatar.tile_color, false);
            let code_family = SharedString::from("monospace");
            render_bot_waits_card(
                &status,
                active_session_id.as_ref(),
                &home_sessions,
                digest.as_ref(),
                &code_family,
                pal,
                theme,
                &bridge,
                locale,
                now_ms,
                tz_offset_minutes,
            )
        })
    }

    fn make_bot_status(home_sid: VibexSessionId) -> BotStatusSnapshot {
        let bot = BotRecord {
            id: BotId::parse("bot_inspector_test").unwrap(),
            slug: "nova".to_string(),
            name: "Nova".to_string(),
            description: String::new(),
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
            home_session_id: Some(home_sid),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        BotStatusSnapshot {
            bot,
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

    fn make_item(
        bot_id: &BotId,
        id: &str,
        number: u64,
        title: &str,
        status: BotItemStatus,
        updated_at_ms: i64,
    ) -> BotItem {
        BotItem {
            id: BotItemId::parse(id).unwrap(),
            bot_id: bot_id.clone(),
            number,
            title: title.to_string(),
            summary: None,
            status,
            origin_session_id: None,
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: updated_at_ms,
            updated_at_ms,
        }
    }

    fn make_wait(
        bot_id: &BotId,
        id: &str,
        session_id: &VibexSessionId,
        item_id: Option<BotItemId>,
        kind: BotWaitKind,
        prompt: &str,
        due_at_ms: i64,
    ) -> BotWait {
        BotWait {
            id: BotWaitId::parse(id).unwrap(),
            bot_id: bot_id.clone(),
            session_id: session_id.clone(),
            item_id,
            kind,
            trigger: serde_json::Value::Null,
            prompt: prompt.to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms,
            status: BotWaitStatus::Pending,
            created_at_ms: due_at_ms - 60_000,
            updated_at_ms: due_at_ms - 60_000,
        }
    }

    fn make_topic(
        bot_id: &BotId,
        session_id: &VibexSessionId,
        title: &str,
        is_home: bool,
    ) -> BotHomeSessionSummary {
        BotHomeSessionSummary {
            bot_id: bot_id.clone(),
            session_id: session_id.clone(),
            title: title.to_string(),
            created_at_ms: 100,
            updated_at_ms: 200,
            is_home,
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 3,
            preview: None,
            archived_at_ms: None,
            pending_context_reset_at_ms: None,
        }
    }

    #[test]
    fn items_and_waits_cards_split_and_hide_independently_when_empty() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid.clone());
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 30, 0)
            .unwrap()
            .timestamp_millis();

        // Both empty -> both cards hidden.
        assert!(mount_items_card(&status, &bridge, BotSpaceLocale::En, now_ms, 8 * 60).is_none());
        assert!(
            mount_waits_card(
                &status,
                Some(&home_sid),
                &[],
                None,
                &bridge,
                BotSpaceLocale::En,
                now_ms,
                8 * 60,
            )
            .is_none()
        );

        // Items only -> Follow-ups renders, Pending watches stays hidden.
        status.open_items.push(make_item(
            &status.bot.id,
            "bot_item_1",
            12,
            "Review rollout checklist",
            BotItemStatus::Working,
            now_ms,
        ));
        let items_only = mount_items_card(&status, &bridge, BotSpaceLocale::ZhCn, now_ms, 8 * 60)
            .expect("items card should render when open_items is non-empty");
        assert!(
            mount_waits_card(
                &status,
                Some(&home_sid),
                &[],
                None,
                &bridge,
                BotSpaceLocale::ZhCn,
                now_ms,
                8 * 60,
            )
            .is_none()
        );
        let items_texts = items_only.all_texts();
        assert!(items_texts.iter().any(|t| t == "跟进事项"));
        assert!(!items_texts.iter().any(|t| t == "挂起监听"));

        // Waits only -> Pending watches renders, Follow-ups stays hidden.
        status.open_items.clear();
        status.pending_waits.push(make_wait(
            &status.bot.id,
            "bot_wait_1",
            &home_sid,
            None,
            BotWaitKind::CheckBack,
            "Check CI status",
            now_ms + 15 * 60_000,
        ));
        assert!(mount_items_card(&status, &bridge, BotSpaceLocale::ZhCn, now_ms, 8 * 60).is_none());
        let waits_only = mount_waits_card(
            &status,
            Some(&home_sid),
            &[],
            None,
            &bridge,
            BotSpaceLocale::ZhCn,
            now_ms,
            8 * 60,
        )
        .expect("waits card should render when pending_waits is non-empty");
        let waits_texts = waits_only.all_texts();
        assert!(waits_texts.iter().any(|t| t == "挂起监听"));
        assert!(!waits_texts.iter().any(|t| t == "跟进事项"));

        // English headers use deduplicated Follow-ups / Pending watches naming.
        status.open_items.push(make_item(
            &status.bot.id,
            "bot_item_2",
            5,
            "Verify telemetry",
            BotItemStatus::Planned,
            now_ms,
        ));
        let items_en = mount_items_card(&status, &bridge, BotSpaceLocale::En, now_ms, 0)
            .unwrap()
            .all_texts();
        let waits_en = mount_waits_card(
            &status,
            Some(&home_sid),
            &[],
            None,
            &bridge,
            BotSpaceLocale::En,
            now_ms,
            0,
        )
        .unwrap()
        .all_texts();
        assert!(items_en.iter().any(|t| t == "FOLLOW-UPS"));
        assert!(waits_en.iter().any(|t| t == "PENDING WATCHES"));
    }

    #[test]
    fn item_card_displays_item_number_distinct_from_pr_badge_and_opens_pr_url() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid);
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 30, 0)
            .unwrap()
            .timestamp_millis();

        let mut item = make_item(
            &status.bot.id,
            "bot_item_42",
            7,
            "Ship Inspector card split",
            BotItemStatus::Working,
            now_ms,
        );
        item.linked_pr_refs.push(BotPrRef {
            repo: "vibex-ai/vibex".to_string(),
            number: 108,
            url: Some("https://github.com/vibex-ai/vibex/pull/108".to_string()),
            state: Some("open".to_string()),
        });
        status.open_items.push(item);

        assert_eq!(format_item_number_badge(7), Some("#7".to_string()));
        assert_eq!(format_item_number_badge(0), None);
        assert_eq!(format_pr_ref_badge(108), "PR #108");

        let (bridge, mut rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mut mounted =
            mount_items_card(&status, &bridge, BotSpaceLocale::En, now_ms, 8 * 60).unwrap();
        let texts = mounted.all_texts();
        let item_num_pos = texts
            .iter()
            .position(|t| t == "#7")
            .expect("item number #7 rendered");
        let title_pos = texts
            .iter()
            .position(|t| t == "Ship Inspector card split")
            .expect("item title rendered");
        let pr_pos = texts
            .iter()
            .position(|t| t == "PR #108")
            .expect("PR #108 badge rendered");
        assert!(
            item_num_pos < title_pos,
            "#7 item number should appear before item title"
        );
        assert!(
            title_pos < pr_pos,
            "PR #108 badge should appear in metadata badges row after title"
        );

        mounted.press_text("PR #108");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::OpenExternalUrl(url)) => {
                assert_eq!(url, "https://github.com/vibex-ai/vibex/pull/108");
            }
            other => panic!("expected OpenExternalUrl command, got {other:?}"),
        }
    }

    #[test]
    fn waits_pin_current_topic_and_surface_topic_jump_due_time_and_linked_item_number() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let active_sid = VibexSessionId::parse("session_topic_active").unwrap();
        let other_sid = VibexSessionId::parse("session_topic_other").unwrap();
        let mut status = make_bot_status(home_sid.clone());
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 0, 0)
            .unwrap()
            .timestamp_millis(); // 14:00 UTC+8

        let item_active = make_item(
            &status.bot.id,
            "bot_item_active",
            9,
            "Track PR #128 checks",
            BotItemStatus::Waiting,
            now_ms,
        );
        let item_digest_id = BotItemId::parse("bot_item_digest").unwrap();
        status.open_items.push(item_active.clone());

        let digest = BotTodayDigest {
            bot_id: Some(status.bot.id.clone()),
            window_hours: 24,
            generated_at_ms: now_ms,
            delivered: vec![BotTodayEntry {
                id: "delivered:1".to_string(),
                bot_id: status.bot.id.clone(),
                bot_name: "Nova".to_string(),
                item_id: Some(item_digest_id.clone()),
                item_number: Some(15),
                title: "Merged release fix".to_string(),
                summary: "Done".to_string(),
                pr_url: None,
                session_id: Some(other_sid.clone()),
                timestamp_ms: now_ms - 1000,
                is_blocker: false,
            }],
            blockers: Vec::new(),
            forge_highlights: Default::default(),
        };

        // Other topic wait is due sooner (5m), active topic wait is due later (20m),
        // home wait is overdue. Current active topic must still pin to index 0!
        let wait_other = make_wait(
            &status.bot.id,
            "bot_wait_other",
            &other_sid,
            Some(item_digest_id),
            BotWaitKind::CheckBack,
            "Recheck staging deploy",
            now_ms + 5 * 60_000,
        );
        let wait_active = make_wait(
            &status.bot.id,
            "bot_wait_active",
            &active_sid,
            Some(item_active.id.clone()),
            BotWaitKind::WatchPr,
            "Watch PR #128 CI",
            now_ms + 20 * 60_000,
        );
        let wait_home = make_wait(
            &status.bot.id,
            "bot_wait_home",
            &home_sid,
            None,
            BotWaitKind::QuotaResume,
            "Resume after quota reset",
            now_ms - 5_000,
        );
        status.pending_waits = vec![wait_other, wait_active, wait_home];

        let topics = vec![
            make_topic(&status.bot.id, &home_sid, "Nova Home", true),
            make_topic(&status.bot.id, &active_sid, "PR Review Thread", false),
            make_topic(&status.bot.id, &other_sid, "Staging Release", false),
        ];

        let item_numbers = build_item_number_index(&status, Some(&digest));
        let rows = build_wait_display_rows(
            &status.pending_waits,
            Some(&active_sid),
            status.bot.home_session_id.as_ref(),
            &topics,
            &status.bot.name,
            &item_numbers,
            now_ms,
            8 * 60,
            BotSpaceLocale::ZhCn,
        );

        assert_eq!(rows.len(), 3);
        // Active topic wait is pinned first despite later due_at_ms.
        assert_eq!(rows[0].wait_id.as_str(), "bot_wait_active");
        assert!(rows[0].is_current_topic);
        assert_eq!(rows[0].topic_label, "PR Review Thread");
        assert_eq!(rows[0].linked_item_number, Some(9));
        assert_eq!(rows[0].due_label, "20 分钟后 · 14:20");

        // Non-active waits are sorted by due_at_ms ascending (overdue home first, then 5m other).
        assert_eq!(rows[1].wait_id.as_str(), "bot_wait_home");
        assert!(!rows[1].is_current_topic);
        assert_eq!(rows[1].topic_label, "主话题");
        assert_eq!(rows[1].linked_item_number, None);
        assert_eq!(rows[1].due_label, "即将触发");
        assert!(rows[1].is_due_now);

        assert_eq!(rows[2].wait_id.as_str(), "bot_wait_other");
        assert!(!rows[2].is_current_topic);
        assert_eq!(rows[2].topic_label, "Staging Release");
        assert_eq!(rows[2].linked_item_number, Some(15));
        assert_eq!(rows[2].due_label, "5 分钟后 · 14:05");

        // Mount card and verify rendered metadata + clicking non-current topic badge jumps!
        let (bridge, mut rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mut mounted = mount_waits_card(
            &status,
            Some(&active_sid),
            &topics,
            Some(&digest),
            &bridge,
            BotSpaceLocale::ZhCn,
            now_ms,
            8 * 60,
        )
        .unwrap();
        let texts = mounted.all_texts();
        let active_prompt_pos = texts
            .iter()
            .position(|t| t == "Watch PR #128 CI")
            .expect("active wait rendered");
        let other_prompt_pos = texts
            .iter()
            .position(|t| t == "Recheck staging deploy")
            .expect("other wait rendered");
        assert!(
            active_prompt_pos < other_prompt_pos,
            "current-topic wait must render before other-topic waits"
        );
        assert!(texts.iter().any(|t| t == "#9"));
        assert!(texts.iter().any(|t| t == "#15"));
        assert!(texts.iter().any(|t| t == "20 分钟后 · 14:20"));
        assert!(texts.iter().any(|t| t == "即将触发"));

        assert!(
            mounted
                .find_clickable_ancestor("PR Review Thread")
                .is_none(),
            "current topic badge should not be clickable"
        );
        mounted.press_text("Staging Release");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::SelectBotTopic { bot_id, session_id }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(session_id, other_sid);
            }
            other => panic!("expected SelectBotTopic command, got {other:?}"),
        }
    }

    #[test]
    fn wait_due_label_formats_countdowns_and_dates_with_injected_timezone() {
        // 2026-12-07 06:00 UTC == 14:00 UTC+8 == 01:00 UTC-5
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 0, 0)
            .unwrap()
            .timestamp_millis();

        assert_eq!(
            format_wait_due_label_with_offset(now_ms, now_ms, 8 * 60, BotSpaceLocale::En),
            "Due now"
        );
        assert_eq!(
            format_wait_due_label_with_offset(now_ms + 30_000, now_ms, 8 * 60, BotSpaceLocale::En),
            "In <1m"
        );
        assert_eq!(
            format_wait_due_label_with_offset(
                now_ms + 30_000,
                now_ms,
                8 * 60,
                BotSpaceLocale::ZhCn
            ),
            "1 分钟内"
        );
        assert_eq!(
            format_wait_due_label_with_offset(
                now_ms + 2 * 3_600_000,
                now_ms,
                8 * 60,
                BotSpaceLocale::En
            ),
            "In 2h · 16:00"
        );
        assert_eq!(
            format_wait_due_label_with_offset(
                now_ms + 2 * 3_600_000 + 30 * 60_000,
                now_ms,
                -5 * 60,
                BotSpaceLocale::ZhCn
            ),
            "2 小时 30 分后 · 03:30"
        );
        // 30 hours later from 14:00 Dec 7 (UTC+8) -> 20:00 Dec 8 (Tomorrow)
        assert_eq!(
            format_wait_due_label_with_offset(
                now_ms + 30 * 3_600_000,
                now_ms,
                8 * 60,
                BotSpaceLocale::ZhCn
            ),
            "明天 20:00"
        );
        // 3 days later -> MM-DD HH:MM in local timezone
        assert_eq!(
            format_wait_due_label_with_offset(
                now_ms + 72 * 3_600_000,
                now_ms,
                8 * 60,
                BotSpaceLocale::En
            ),
            "12-10 14:00"
        );
    }

    #[test]
    fn snooze_presets_respect_local_timezone_offset_and_localize_labels() {
        // 2026-12-07 09:30 UTC:
        // - In UTC+8 (CST): 17:30 local (>= 17:00) -> "In 3 hours" / "3 小时后" + Tomorrow 09:00 CST (01:00 UTC)
        // - In UTC-5 (EST): 04:30 local (< 17:00)  -> "Today 18:00" / "今天 18:00" (23:00 UTC) + Tomorrow 09:00 EST (14:00 UTC)
        let now_utc = Utc.with_ymd_and_hms(2026, 12, 7, 9, 30, 0).unwrap();
        let now_ms = now_utc.timestamp_millis();

        let cst_zh = build_localized_snooze_presets(now_ms, 8 * 60, BotSpaceLocale::ZhCn);
        assert_eq!(cst_zh[0].key, "in_3h");
        assert_eq!(cst_zh[0].label, "3 小时后");
        assert_eq!(cst_zh[0].until_ms, now_ms + 3 * 3_600_000);
        assert_eq!(cst_zh[1].key, "tomorrow_9");
        assert_eq!(cst_zh[1].label, "明天 09:00");
        assert_eq!(
            cst_zh[1].until_ms,
            Utc.with_ymd_and_hms(2026, 12, 8, 1, 0, 0)
                .unwrap()
                .timestamp_millis()
        );

        let est_zh = build_localized_snooze_presets(now_ms, -5 * 60, BotSpaceLocale::ZhCn);
        assert_eq!(est_zh[0].key, "today_18");
        assert_eq!(est_zh[0].label, "今天 18:00");
        assert_eq!(
            est_zh[0].until_ms,
            Utc.with_ymd_and_hms(2026, 12, 7, 23, 0, 0)
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(est_zh[1].key, "tomorrow_9");
        assert_eq!(est_zh[1].label, "明天 09:00");
        assert_eq!(
            est_zh[1].until_ms,
            Utc.with_ymd_and_hms(2026, 12, 8, 14, 0, 0)
                .unwrap()
                .timestamp_millis()
        );

        let est_en = build_localized_snooze_presets(now_ms, -5 * 60, BotSpaceLocale::En);
        assert_eq!(est_en[0].label, "Today 18:00");
        assert_eq!(est_en[1].label, "Tomorrow 09:00");
        assert_eq!(est_en[2].label, "Next Monday 09:00");
    }

    #[test]
    fn snooze_quick_buttons_only_appear_for_needs_you_items_and_emit_local_until_ms() {
        assert!(should_show_item_snooze_actions(BotItemStatus::NeedsYou));
        assert!(!should_show_item_snooze_actions(BotItemStatus::Planned));
        assert!(!should_show_item_snooze_actions(BotItemStatus::Working));
        assert!(!should_show_item_snooze_actions(BotItemStatus::Waiting));
        assert!(!should_show_item_snooze_actions(BotItemStatus::Done));
        assert!(!should_show_item_snooze_actions(BotItemStatus::Canceled));

        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 30, 0)
            .unwrap()
            .timestamp_millis(); // 14:30 UTC+8 (< 17:00) -> "今天 18:00" (10:00 UTC)

        // Non-NeedsYou items (Planned, Working, Waiting) must NOT render Snooze controls.
        let mut status_no_snooze = make_bot_status(home_sid.clone());
        status_no_snooze.open_items = vec![
            make_item(
                &status_no_snooze.bot.id,
                "bot_item_p",
                1,
                "Planned task",
                BotItemStatus::Planned,
                now_ms,
            ),
            make_item(
                &status_no_snooze.bot.id,
                "bot_item_w",
                2,
                "Working task",
                BotItemStatus::Working,
                now_ms,
            ),
            make_item(
                &status_no_snooze.bot.id,
                "bot_item_wt",
                3,
                "Waiting task",
                BotItemStatus::Waiting,
                now_ms,
            ),
        ];
        let (bridge_no, _rx_no) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let no_snooze_texts = mount_items_card(
            &status_no_snooze,
            &bridge_no,
            BotSpaceLocale::ZhCn,
            now_ms,
            8 * 60,
        )
        .unwrap()
        .all_texts();
        assert!(!no_snooze_texts.iter().any(|t| t == "稍后提醒"));
        assert!(!no_snooze_texts.iter().any(|t| t == "今天 18:00"));
        assert!(!no_snooze_texts.iter().any(|t| t == "明天 09:00"));

        // NeedsYou item renders localized Snooze controls and emits local-timezone SnoozeItem.
        let mut status_needs_you = make_bot_status(home_sid);
        let needs_you_item = make_item(
            &status_needs_you.bot.id,
            "bot_item_ny",
            4,
            "Approve schema migration",
            BotItemStatus::NeedsYou,
            now_ms,
        );
        status_needs_you.open_items.push(needs_you_item.clone());
        let (bridge_yes, mut rx_yes) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mut mounted = mount_items_card(
            &status_needs_you,
            &bridge_yes,
            BotSpaceLocale::ZhCn,
            now_ms,
            8 * 60,
        )
        .unwrap();
        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "稍后提醒"));
        assert!(texts.iter().any(|t| t == "今天 18:00"));
        assert!(texts.iter().any(|t| t == "明天 09:00"));

        mounted.press_text("今天 18:00");
        match rx_yes.try_recv().ok() {
            Some(BotSpaceCommand::SnoozeItem {
                bot_id,
                item_id,
                until_ms,
            }) => {
                assert_eq!(bot_id, status_needs_you.bot.id);
                assert_eq!(item_id, needs_you_item.id);
                // 18:00 UTC+8 == 10:00 UTC (NOT 18:00 UTC!)
                let expected = Utc
                    .with_ymd_and_hms(2026, 12, 7, 10, 0, 0)
                    .unwrap()
                    .timestamp_millis();
                assert_eq!(until_ms, expected);
            }
            other => panic!("expected SnoozeItem command, got {other:?}"),
        }
    }

    #[test]
    fn inspector_rejects_non_web_pr_urls_and_unlisted_wait_topic_jumps() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let unlisted_sid = VibexSessionId::parse("session_routine_unlisted").unwrap();
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 10, 0, 0)
            .unwrap()
            .timestamp_millis();

        let mut status = make_bot_status(home_sid.clone());
        let mut item = make_item(
            &status.bot.id,
            "bot_item_url",
            9,
            "Check links",
            BotItemStatus::Working,
            now_ms,
        );
        item.linked_pr_refs = vec![
            BotPrRef {
                repo: "vibex-ai/vibex".to_string(),
                number: 0,
                url: Some("https://github.com/vibex-ai/vibex/pull/0".to_string()),
                state: Some("open".to_string()),
            },
            BotPrRef {
                repo: "vibex-ai/vibex".to_string(),
                number: 42,
                url: Some("file:///etc/passwd".to_string()),
                state: Some("open".to_string()),
            },
        ];
        status.open_items.push(item);

        let (bridge_items, mut rx_items) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mounted_items =
            mount_items_card(&status, &bridge_items, BotSpaceLocale::En, now_ms, 0).unwrap();
        let item_texts = mounted_items.all_texts();
        assert!(!item_texts.iter().any(|t| t == "PR #0"));
        assert!(item_texts.iter().any(|t| t == "PR #42"));
        assert!(mounted_items.find_clickable_ancestor("PR #42").is_none());
        assert!(rx_items.try_recv().is_err());

        status.pending_waits.push(make_wait(
            &status.bot.id,
            "bot_wait_unlisted",
            &unlisted_sid,
            None,
            BotWaitKind::CheckBack,
            "Follow up background check",
            now_ms + 300_000,
        ));
        let (bridge_waits, _rx_waits) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mounted_waits = mount_waits_card(
            &status,
            Some(&home_sid),
            &[],
            None,
            &bridge_waits,
            BotSpaceLocale::En,
            now_ms,
            0,
        )
        .unwrap();
        assert!(mounted_waits.all_texts().iter().any(|t| t == "Topic"));
        assert!(mounted_waits.find_clickable_ancestor("Topic").is_none());
    }

    #[test]
    fn memory_journal_humanizer_and_path_shortener_hide_internal_jargon() {
        let theme = SpaceTheme::for_mode(false);
        assert_eq!(
            humanize_memory_journal_action("save", BotSpaceLocale::ZhCn, theme).0,
            "已记住"
        );
        assert_eq!(
            humanize_memory_journal_action("forget", BotSpaceLocale::ZhCn, theme).0,
            "已遗忘"
        );
        assert_eq!(
            humanize_memory_journal_action("readd_guard_divert", BotSpaceLocale::ZhCn, theme).0,
            "已归档跳过"
        );
        assert_eq!(
            humanize_memory_journal_action("readd_guard_divert", BotSpaceLocale::En, theme).0,
            "Archived"
        );
        assert_eq!(
            clean_journal_summary("  - Owner prefers squash merges  "),
            "Owner prefers squash merges"
        );
        assert_eq!(
            shorten_display_path("/home/peatboy/code/vibex"),
            "~/code/vibex"
        );
        assert_eq!(
            shorten_display_path("/Users/alice/projects/app"),
            "~/projects/app"
        );
        assert_eq!(
            shorten_display_path("/tmp/vibex/sessions"),
            "/tmp/vibex/sessions"
        );
    }

    #[test]
    fn items_card_collapses_overflow_behind_expand_toggle_when_limited() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid);
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 30, 0)
            .unwrap()
            .timestamp_millis();

        for idx in 1..=5 {
            status.open_items.push(make_item(
                &status.bot.id,
                &format!("bot_item_{idx}"),
                idx,
                &format!("Follow-up item {idx}"),
                BotItemStatus::Working,
                now_ms + (idx as i64) * 1_000,
            ));
        }

        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let toggled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let toggled_cb = toggled.clone();
        let status_clone = status.clone();
        let bridge_clone = bridge.clone();
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let code_family = SharedString::from("monospace");
            render_bot_items_card_with_limit(
                &status_clone,
                &code_family,
                theme,
                &bridge_clone,
                BotSpaceLocale::ZhCn,
                now_ms,
                8 * 60,
                false,
                Some(3),
                Some(Rc::new(move || {
                    toggled_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                })),
            )
        })
        .unwrap();

        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "展开全部（5）"));
        mounted.press_text("展开全部（5）");
        assert!(toggled.load(std::sync::atomic::Ordering::SeqCst));
    }
}
