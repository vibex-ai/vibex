//! Right Inspector panel for Direct Bots (`Activity` | `Library` | `Access`
//! work tabs + drill-down `Settings` views) and Multi-Bot Group Rooms in NSH.

mod hero;
mod home;
mod item_detail;
mod items;
mod library;
pub(crate) mod primitives;
mod room;
mod settings;
mod workspace_tab;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use nsh_core::prelude::*;
use vibex_core::{
    BotAutonomyPreset, BotAvatar, BotAvatarColor, BotAvatarKind, BotExecutionPolicy, BotId,
    BotItemId, BotPeerMessageKind, BotReplyStyle, BotRoomRecord, BotSilhouetteSpec,
    BotStatusSnapshot, ScheduledTaskId, unix_timestamp_ms,
};
use vibex_ui::bot_avatar::to_silhouette_json;

use crate::{
    avatar::AvatarLiveClock,
    bridge::{BotRoutinePreset, BotSpaceBridge, BotSpaceSnapshot},
    carousel::AvatarCarouselSignals,
    color_picker::ColorPickerSignals,
    runtime_picker::BotRuntimePickerSignals,
    theme::SpaceTheme,
};

pub use primitives::styled_input;
pub use room::render_room_inspector;

/// Active screen inside the Direct Bot Right Inspector.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BotInspectorRoute {
    #[default]
    WorkTabs,
    SettingsRoot,
    SettingsSubpage(BotSettingsPage),
    ItemDetail(BotItemId),
}

/// Drill-down subpages reachable from the Bot Settings root view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotSettingsPage {
    AgentModel,
    IdentityBehavior,
    TagGroup,
    Automation,
    MemoryMaintenance,
    SayGoHost,
    RemoteAccess,
}

/// Local reactive state for the Bot & Room Right Inspector.
#[derive(Clone, Copy)]
pub struct BotInspectorSignals {
    pub route: Signal<BotInspectorRoute>,
    pub route_preserved_for_bot: Signal<Option<BotId>>,
    pub reveal_highlight_active: Signal<bool>,
    pub reveal_highlight_seq: Signal<u64>,
    pub tab: Signal<usize>,
    pub compact_header: Signal<bool>,
    pub work_scroll_y: Signal<f32>,
    pub settings_root_scroll_y: Signal<f32>,
    pub restore_settings_scroll: Signal<bool>,
    pub section_collapsed: Signal<HashSet<&'static str>>,
    pub history_expanded: Signal<bool>,
    pub runtime_edit_open: Signal<bool>,
    pub runtime_picker: BotRuntimePickerSignals,
    pub routine_form_open: Signal<bool>,
    pub routine_add_menu_open: Signal<bool>,
    pub routine_menu_open: Signal<Option<ScheduledTaskId>>,
    pub routine_delete_armed: Signal<Option<ScheduledTaskId>>,
    pub routine_title: Signal<String>,
    pub routine_prompt: Signal<String>,
    pub routine_preset: Signal<BotRoutinePreset>,
    pub hero_name_editing: Signal<bool>,
    pub hero_name_draft: Signal<String>,
    pub room_name_editing: Signal<bool>,
    pub panel_width: Signal<f32>,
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
    pub room_settings_open: Signal<bool>,
    pub room_member_dropdown_open: Signal<bool>,
    pub room_filter_member: Signal<Option<BotId>>,
    pub room_needs_you_only: Signal<bool>,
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
    pub items_search_open: Signal<bool>,
    pub items_search_query: Signal<String>,
    pub items_needs_you_only: Signal<bool>,
    pub items_groups_expanded: Signal<HashSet<&'static str>>,
    pub items_needs_you_expanded: Signal<bool>,
    pub items_snooze_picker: Signal<Option<BotItemId>>,
    pub items_cancel_stale_armed: Signal<bool>,
    pub items_hover_preview: Signal<Option<BotItemId>>,
    pub items_hover_seq: Signal<u64>,
    pub item_detail_reply_draft: Signal<String>,
    pub item_detail_status_menu_open: Signal<bool>,
    pub item_detail_snooze_menu_open: Signal<bool>,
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
    pub peer_reply_drafts: Signal<HashMap<String, String>>,
    pub peer_handoff_projects: Signal<HashMap<String, Option<vibex_core::ProjectId>>>,
    pub peer_consensus_feedback: Signal<HashMap<String, String>>,
    pub peer_consensus_edit_open: Signal<HashSet<String>>,
    pub expanded_visit_ids: Signal<HashSet<String>>,
    pub room_checklist_title: Signal<String>,
}

impl BotInspectorSignals {
    pub fn new() -> Self {
        let mut initial_collapsed = HashSet::new();
        // Topics list in the right inspector starts collapsed when the left
        // sidebar already lists topics, keeping Activity focused on live work.
        initial_collapsed.insert("activity_topics");
        let mut initial_item_groups = HashSet::new();
        initial_item_groups.insert("needs_you");
        initial_item_groups.insert("working");
        Self {
            route: signal(BotInspectorRoute::WorkTabs),
            route_preserved_for_bot: signal(None),
            reveal_highlight_active: signal(false),
            reveal_highlight_seq: signal(0u64),
            tab: signal(0usize),
            compact_header: signal(false),
            work_scroll_y: signal(0.0f32),
            settings_root_scroll_y: signal(0.0f32),
            restore_settings_scroll: signal(false),
            section_collapsed: signal(initial_collapsed),
            history_expanded: signal(false),
            runtime_edit_open: signal(false),
            runtime_picker: BotRuntimePickerSignals::new(),
            routine_form_open: signal(false),
            routine_add_menu_open: signal(false),
            routine_menu_open: signal(None),
            routine_delete_armed: signal(None),
            routine_title: signal(String::new()),
            routine_prompt: signal(String::new()),
            routine_preset: signal(BotRoutinePreset::DailyMorning),
            hero_name_editing: signal(false),
            hero_name_draft: signal(String::new()),
            room_name_editing: signal(false),
            panel_width: signal(340.0f32),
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
            room_settings_open: signal(false),
            room_member_dropdown_open: signal(false),
            room_filter_member: signal(None),
            room_needs_you_only: signal(false),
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
            items_search_open: signal(false),
            items_search_query: signal(String::new()),
            items_needs_you_only: signal(false),
            items_groups_expanded: signal(initial_item_groups),
            items_needs_you_expanded: signal(false),
            items_snooze_picker: signal(None),
            items_cancel_stale_armed: signal(false),
            items_hover_preview: signal(None),
            items_hover_seq: signal(0u64),
            item_detail_reply_draft: signal(String::new()),
            item_detail_status_menu_open: signal(false),
            item_detail_snooze_menu_open: signal(false),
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
            peer_reply_drafts: signal(HashMap::new()),
            peer_handoff_projects: signal(HashMap::new()),
            peer_consensus_feedback: signal(HashMap::new()),
            peer_consensus_edit_open: signal(HashSet::new()),
            expanded_visit_ids: signal(HashSet::new()),
            room_checklist_title: signal(String::new()),
        }
    }

    pub(crate) fn toggle_section_collapsed(&self, key: &'static str) {
        self.section_collapsed.update(|set| {
            if !set.remove(key) {
                set.insert(key);
            }
        });
    }

    pub(crate) fn set_section_expanded(&self, key: &'static str) {
        self.section_collapsed.update(|set| {
            set.remove(key);
        });
    }

    pub(crate) fn toggle_items_group(&self, key: &'static str) {
        self.items_groups_expanded.update(|set| {
            if !set.remove(key) {
                set.insert(key);
            }
        });
    }

    /// Briefly highlights the revealed target in the Right Inspector (~1.2s)
    /// after a cross-panel deep-link jump from the sidebar Hover Card, Room
    /// Activity Board, or Chat NeedsYou tray.
    pub fn trigger_reveal_highlight(&self) {
        let next_seq = self.reveal_highlight_seq.get_untracked().wrapping_add(1);
        self.reveal_highlight_seq.set(next_seq);
        self.reveal_highlight_active.set(true);
        let active = self.reveal_highlight_active;
        let seq = self.reveal_highlight_seq;
        set_timeout(Duration::from_millis(1200), move || {
            if seq.get_untracked() == next_seq {
                active.set(false);
            }
        });
    }

    /// Returns true when the Right Inspector is currently resized below the
    /// narrow-width breakpoint (`300px`), instructing dense rows to hide
    /// secondary timestamps/values so primary titles never clip.
    pub fn is_narrow(&self) -> bool {
        self.panel_width.get() < 300.0
    }

    /// Resets transient inspector chrome when switching stages or closing.
    pub fn reset_transient_overlays(&self) {
        self.runtime_edit_open.set(false);
        self.compact_header.set(false);
        self.work_scroll_y.set(0.0);
        self.items_snooze_picker.set(None);
        self.items_hover_preview.set(None);
        self.items_cancel_stale_armed.set(false);
        self.item_detail_status_menu_open.set(false);
        self.item_detail_snooze_menu_open.set(false);
        self.routine_add_menu_open.set(false);
        self.routine_menu_open.set(None);
        self.routine_delete_armed.set(None);
        self.hero_name_editing.set(false);
        self.room_name_editing.set(false);
        self.room_settings_open.set(false);
        self.room_member_dropdown_open.set(false);
        self.reveal_highlight_active.set(false);
    }

    /// Navigates back to the Work-mode tab view (e.g. when a chat shortcut
    /// deep-links to a specific Work tab while Settings was open).
    pub fn open_work_tab(&self, tab: usize) {
        self.runtime_edit_open.set(false);
        self.items_snooze_picker.set(None);
        self.items_hover_preview.set(None);
        self.items_cancel_stale_armed.set(false);
        self.item_detail_status_menu_open.set(false);
        self.item_detail_snooze_menu_open.set(false);
        self.route.set(BotInspectorRoute::WorkTabs);
        self.tab.set(tab.min(2));
        self.compact_header.set(false);
        self.work_scroll_y.set(0.0);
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
            let preserve_route =
                self.route_preserved_for_bot.get_untracked().as_ref() == Some(&status.bot.id);
            self.route_preserved_for_bot.set(None);
            if !preserve_route {
                self.route.set(BotInspectorRoute::WorkTabs);
            }
            self.compact_header.set(false);
            self.work_scroll_y.set(0.0);
            self.settings_root_scroll_y.set(0.0);
            self.restore_settings_scroll.set(false);
            self.history_expanded.set(false);
            self.runtime_edit_open.set(false);
            self.runtime_picker.reset();
            self.profile_edit_open.set(false);
            self.profile_name.set(status.bot.name.clone());
            let initial_desc =
                if vibex_ui::bot_avatar::is_generic_bot_description(&status.bot.description) {
                    String::new()
                } else {
                    status.bot.description.clone()
                };
            self.profile_desc.set(initial_desc);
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
            self.routine_add_menu_open.set(false);
            self.routine_menu_open.set(None);
            self.routine_delete_armed.set(None);
            self.hero_name_editing.set(false);
            self.hero_name_draft.set(status.bot.name.clone());
            self.tag_draft.set(current_tag.to_string());
            self.tag_synced_value.set(current_tag.to_string());
            self.new_group_open.set(false);
            self.new_group_draft.set(String::new());
            self.live_advanced_open.set(false);
            self.items_expanded.set(false);
            self.items_search_open.set(false);
            self.items_search_query.set(String::new());
            self.items_needs_you_only.set(false);
            let mut default_groups = HashSet::new();
            default_groups.insert("needs_you");
            default_groups.insert("working");
            self.items_groups_expanded.set(default_groups);
            self.items_needs_you_expanded.set(false);
            self.items_snooze_picker.set(None);
            self.items_cancel_stale_armed.set(false);
            self.items_hover_preview.set(None);
            self.item_detail_reply_draft.set(String::new());
            self.item_detail_status_menu_open.set(false);
            self.item_detail_snooze_menu_open.set(false);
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
            self.room_name_editing.set(false);
            self.room_settings_open.set(false);
            self.room_member_dropdown_open.set(false);
            self.room_filter_member.set(None);
            self.room_needs_you_only.set(false);
        }
    }
}

impl Default for BotInspectorSignals {
    fn default() -> Self {
        Self::new()
    }
}

/// Renders the Direct Bot Right Inspector:
/// - In `WorkTabs`: preserves Vibex's draggable 74px 3D Bot avatar at the top
///   of the scroll viewport, smoothly switching to a pinned 46px compact header
///   on scroll, above 3 flat work tabs (`Activity` | `Library` | `Access`).
/// - In `SettingsRoot` / `SettingsSubpage`: renders native single-layer inset
///   grouped settings with sticky breadcrumb navigation.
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

    let is_cloud = status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;

    match sig.route.get() {
        BotInspectorRoute::SettingsRoot => {
            settings::render_bot_settings_view(snap, status, None, theme, bridge, sig, avatar_clock)
                .into_element()
        }
        BotInspectorRoute::SettingsSubpage(page) => {
            let effective_subpage = if is_cloud
                && !matches!(
                    page,
                    BotSettingsPage::IdentityBehavior | BotSettingsPage::TagGroup
                ) {
                None
            } else {
                Some(page)
            };
            settings::render_bot_settings_view(
                snap,
                status,
                effective_subpage,
                theme,
                bridge,
                sig,
                avatar_clock,
            )
            .into_element()
        }
        BotInspectorRoute::ItemDetail(item_id) => {
            let now_ms = unix_timestamp_ms();
            let tz_offset = home::local_tz_offset_minutes_at(now_ms);
            item_detail::render_bot_item_detail_view(
                snap, status, &item_id, theme, bridge, sig, now_ms, tz_offset, true,
            )
            .into_element()
        }
        BotInspectorRoute::WorkTabs => {
            let max_tab = if is_cloud { 1 } else { 2 };
            let active_tab = sig.tab.get().min(max_tab);
            let hero_avatar = hero::resolve_hero_avatar(status, sig);
            let status_badge = hero::build_hero_status_badge(snap, status, theme);
            let work_scroll_ref = element_ref();

            let body = if is_cloud {
                match active_tab {
                    0 => crate::cloud_assistant::render_cloud_bot_activity_tab(
                        snap,
                        status,
                        theme,
                        bridge.clone(),
                    )
                    .into_element(),
                    _ => crate::cloud_assistant::render_cloud_bot_delegation_tab(
                        snap,
                        status,
                        theme,
                        bridge.clone(),
                    )
                    .into_element(),
                }
            } else {
                match active_tab {
                    0 => home::render_bot_activity_tab(snap, status, theme, bridge.clone(), sig)
                        .into_element(),
                    1 => library::render_bot_library_tab(snap, status, theme, bridge.clone(), sig)
                        .into_element(),
                    _ => workspace_tab::render_bot_access_tab(
                        snap,
                        status,
                        theme,
                        bridge.clone(),
                        sig,
                    )
                    .into_element(),
                }
            };

            let scroll_content = view()
                .w_full()
                .min_w(px(0.0))
                .child(hero::render_scrollable_bot_hero(
                    snap,
                    status,
                    &hero_avatar,
                    &status_badge,
                    active_tab,
                    theme,
                    bridge.clone(),
                    sig,
                    avatar_clock,
                    work_scroll_ref,
                ))
                .child(body);

            view()
                .relative()
                .w_full()
                .min_w(px(0.0))
                .h_full()
                .bg(theme.inspector_bg)
                .border_l_1()
                .border_color(theme.border_subtle)
                .child(
                    scroll()
                        .element_ref(&work_scroll_ref)
                        .on_scroll(move |ev: &ScrollEvent| {
                            let next_y = ev.offset.y.0;
                            sig.work_scroll_y.set(next_y);
                            let cur = sig.compact_header.get_untracked();
                            let next_compact = hero::resolve_compact_header_state(cur, next_y);
                            if next_compact != cur {
                                sig.compact_header.set(next_compact);
                            }
                        })
                        .flex_1()
                        .min_h(px(0.0))
                        .child(scroll_content),
                )
                .child(hero::render_sticky_compact_header(
                    snap,
                    status,
                    &hero_avatar,
                    &status_badge,
                    active_tab,
                    theme,
                    sig,
                    work_scroll_ref,
                ))
                .child(hero::render_work_top_actions(
                    snap, status, theme, bridge, sig,
                ))
                .into_element()
        }
    }
}

#[cfg(test)]
mod live_copilot_inspector_tests {
    use vibex_core::{
        BotLiveBackendSelection, BotLiveBrainSource, BotLiveCapabilitySupport, BotLiveSttConfig,
        BotLiveTtsConfig, ComputerPlatform,
    };

    use crate::bridge::BotSpaceLocale;

    use super::settings::{
        capability_status_label, display_server_label, is_loopback_endpoint,
        live_backend_privacy_hint,
    };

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
                model: vibex_core::DEFAULT_GEMINI_LIVE_MODEL.to_string(),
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
    use std::{cell::RefCell, collections::HashMap};

    use chrono::{TimeZone as _, Utc};
    use nsh_core::{
        AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size, TextEngine,
        TextLayout,
        element::{IntoElement, Root, component},
    };
    use vibex_core::{
        AgentDelegationId, AgentSessionSafety, AgentSessionState, BotExpressionState,
        BotHomeSessionSummary, BotItem, BotItemId, BotItemStatus, BotLookAroundConfig,
        BotManagedSessionOrigin, BotManagedSessionState, BotManagedSessionSummary, BotMemoryConfig,
        BotPrRef, BotRecord, BotTodayDigest, BotTodayEntry, BotWait, BotWaitId, BotWaitKind,
        BotWaitStatus, BotWorkerSummary, ProjectId, SessionToolSettings, VibexSessionId,
        WorkspaceId, WorkspaceMode,
    };

    use crate::{
        bridge::{BotProjectChoice, BotSpaceCommand, BotSpaceLocale, BotWorkspaceFileItem},
        theme::bot_palette,
    };

    use super::{
        hero::{COMPACT_HEADER_ENTER_Y, COMPACT_HEADER_EXIT_Y, resolve_compact_header_state},
        home::{
            build_item_number_index, build_localized_snooze_presets, build_wait_display_rows,
            format_item_number_badge, format_pr_ref_badge, format_wait_due_label_with_offset,
            render_bot_waits_card,
        },
        item_detail::render_bot_item_detail_view,
        items::{group_bot_items_for_display, render_bot_items_section},
        primitives::{clean_journal_summary, humanize_memory_journal_action, shorten_display_path},
        settings::settings_page_title,
        *,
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
        let mut snap = BotSpaceSnapshot {
            locale,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let status = status.clone();
        let bridge = bridge.clone();
        mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let pal = bot_palette(status.bot.avatar.tile_color, false);
            let code_family = SharedString::from("monospace");
            let sig = BotInspectorSignals::new();
            render_bot_items_section(
                &snap,
                &status,
                &code_family,
                pal,
                theme,
                &bridge,
                sig,
                now_ms,
                tz_offset_minutes,
                false,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mount_item_detail(
        snap: &BotSpaceSnapshot,
        status: &BotStatusSnapshot,
        item_id: &BotItemId,
        bridge: &Arc<BotSpaceBridge>,
        now_ms: i64,
        tz_offset_minutes: i32,
        configure_sig: impl FnOnce(BotInspectorSignals) + 'static,
    ) -> MountedSnapshot {
        let snap = snap.clone();
        let status = status.clone();
        let item_id = item_id.clone();
        let bridge = bridge.clone();
        mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            configure_sig(sig);
            Some(view().child(render_bot_item_detail_view(
                &snap,
                &status,
                &item_id,
                theme,
                bridge,
                sig,
                now_ms,
                tz_offset_minutes,
                false,
            )))
        })
        .expect("item detail should mount")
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
            home_session_id: Some(home_sid),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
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
    fn sticky_compact_header_applies_scroll_hysteresis() {
        assert!(!resolve_compact_header_state(false, 0.0));
        assert!(!resolve_compact_header_state(false, COMPACT_HEADER_ENTER_Y));
        assert!(resolve_compact_header_state(
            false,
            COMPACT_HEADER_ENTER_Y + 1.0
        ));

        // Inside the hysteresis band [EXIT, ENTER], state stays latched.
        let mid = (COMPACT_HEADER_EXIT_Y + COMPACT_HEADER_ENTER_Y) * 0.5;
        assert!(resolve_compact_header_state(true, mid));
        assert!(!resolve_compact_header_state(false, mid));

        assert!(resolve_compact_header_state(true, COMPACT_HEADER_EXIT_Y));
        assert!(!resolve_compact_header_state(
            true,
            COMPACT_HEADER_EXIT_Y - 1.0
        ));
    }

    #[test]
    fn settings_page_titles_have_no_trailing_ellipses() {
        let pages = [
            BotSettingsPage::AgentModel,
            BotSettingsPage::IdentityBehavior,
            BotSettingsPage::TagGroup,
            BotSettingsPage::Automation,
            BotSettingsPage::MemoryMaintenance,
            BotSettingsPage::SayGoHost,
            BotSettingsPage::RemoteAccess,
        ];
        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for page in pages {
                for is_cloud in [false, true] {
                    let title = settings_page_title(page, is_cloud, locale);
                    assert!(!title.is_empty());
                    assert!(!title.ends_with('…') && !title.ends_with("..."));
                }
            }
        }
    }

    #[test]
    fn work_tabs_route_active_work_to_activity_files_to_library_and_projects_to_access() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let worker_sid = VibexSessionId::parse("session_worker_1").unwrap();
        let managed_sid = VibexSessionId::parse("session_managed_1").unwrap();
        let mut status = make_bot_status(home_sid);
        status.active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: status.bot.id.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: Some(worker_sid),
            project_id: None,
            workspace_id: None,
            title: "Fix Safari tap bug".to_string(),
            status: "running".to_string(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 2_000,
        });
        status.managed_sessions.push(BotManagedSessionSummary {
            bot_id: status.bot.id.clone(),
            bot_name: status.bot.name.clone(),
            bot_avatar: status.bot.avatar.clone(),
            session_id: managed_sid,
            project_id: ProjectId::new(),
            project_name: "vibex".to_string(),
            workspace_id: WorkspaceId::new(),
            workspace_mode: WorkspaceMode::VibexWorktree,
            branch_name: Some("feat/inspector".to_string()),
            title: "Refactor right inspector".to_string(),
            origin: BotManagedSessionOrigin::Created,
            custody_state: BotManagedSessionState::Controlled,
            session_state: AgentSessionState::Running,
            keep_open: false,
            needs_attention: false,
            item_id: None,
            item_number: None,
            created_at_ms: 2_000,
            updated_at_ms: 2_500,
        });

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            workspace_files: vec![BotWorkspaceFileItem {
                name: "playbook.md".to_string(),
                path: "/home/dev/bot/playbook.md".to_string(),
                is_dir: false,
                size_bytes: 512,
            }],
            projects: vec![BotProjectChoice {
                id: ProjectId::new(),
                name: "vibex-core".to_string(),
                root_path: "/home/dev/code/vibex".to_string(),
            }]
            .into(),
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());

        // Tab 0 (Activity): displays Active Work (worker + managed session) directly.
        let snap_t0 = snap.clone();
        let status_t0 = status.clone();
        let bridge_t0 = bridge.clone();
        let act_mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            Some(view().child(home::render_bot_activity_tab(
                &snap_t0, &status_t0, theme, bridge_t0, sig,
            )))
        })
        .unwrap();
        let act_texts = act_mounted.all_texts();
        assert!(act_texts.iter().any(|t| t == "进行中的工作"));
        assert!(act_texts.iter().any(|t| t == "Fix Safari tap bug"));
        assert!(act_texts.iter().any(|t| t == "Refactor right inspector"));

        // Tab 1 (Library): displays Home Workspace files when expanded.
        let snap_t1 = snap.clone();
        let status_t1 = status.clone();
        let bridge_t1 = bridge.clone();
        let lib_mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.files_expanded.set(true);
            Some(view().child(library::render_bot_library_tab(
                &snap_t1, &status_t1, theme, bridge_t1, sig,
            )))
        })
        .unwrap();
        let lib_texts = lib_mounted.all_texts();
        assert!(lib_texts.iter().any(|t| t == "工作区文件"));
        assert!(lib_texts.iter().any(|t| t == "playbook.md"));

        // Tab 2 (Access): displays SayGo quick launch & Project Access without giant forms.
        let snap_t2 = snap.clone();
        let status_t2 = status.clone();
        let bridge_t2 = bridge.clone();
        let acc_mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            Some(view().child(workspace_tab::render_bot_access_tab(
                &snap, &status, theme, bridge, sig,
            )))
        })
        .unwrap();
        let acc_texts = acc_mounted.all_texts();
        assert!(acc_texts.iter().any(|t| t == "启动 SayGo"));
        assert!(acc_texts.iter().any(|t| t == "可访问的项目"));
        assert!(acc_texts.iter().any(|t| t == "vibex-core"));

        // Full Contact-Sheet Inspector preserves classic 4 Hero tiles alongside the 3 work tabs.
        let full_mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            let clock = crate::avatar::use_avatar_clock();
            Some(view().w(px(340.0)).h(px(720.0)).child(render_bot_inspector(
                &snap_t2, &status_t2, theme, bridge_t2, sig, clock,
            )))
        })
        .unwrap();
        let full_texts = full_mounted.all_texts();
        for expected in [
            "暂停",
            "新对话",
            "SOUL",
            "导出",
            "动态",
            "知识库",
            "设备与权限",
        ] {
            assert!(
                full_texts.iter().any(|t| t == expected),
                "expected Contact-Sheet Hero text `{expected}`, got: {full_texts:?}"
            );
        }
    }

    #[test]
    fn settings_root_drills_into_subpage_and_returns_via_breadcrumb() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let status = make_bot_status(home_sid);
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());

        let route_mirror = Arc::new(std::sync::Mutex::new(BotInspectorRoute::SettingsRoot));
        let route_mirror_w = route_mirror.clone();
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.route.set(BotInspectorRoute::SettingsRoot);
            effect(move || {
                *route_mirror_w.lock().unwrap() = sig.route.get();
            });
            let clock = crate::avatar::use_avatar_clock();
            Some(view().child(settings::render_bot_settings_view(
                &snap, &status, None, theme, bridge, sig, clock,
            )))
        })
        .unwrap();

        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "Nova"));
        assert!(texts.iter().any(|t| t == "设置"));
        assert!(texts.iter().any(|t| t == "形象与行为"));
        assert!(texts.iter().any(|t| t == "SayGo 与互联"));
        assert!(!texts.iter().any(|t| t == "SayGo 与运行环境"));
        assert!(texts.iter().any(|t| t == "SayGo 与本机环境"));

        // Clicking an Inset row drills into its SettingsSubpage.
        mounted.press_text("SayGo 与本机环境");
        assert_eq!(
            *route_mirror.lock().unwrap(),
            BotInspectorRoute::SettingsSubpage(BotSettingsPage::SayGoHost)
        );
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
        status.open_items.push(item.clone());

        assert_eq!(format_item_number_badge(7), Some("#7".to_string()));
        assert_eq!(format_item_number_badge(0), None);
        assert_eq!(format_pr_ref_badge(108), "PR #108");

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::En,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        // Dense list shows #7 cleanly aligned before title.
        let mounted_list =
            mount_items_card(&status, &bridge, BotSpaceLocale::En, now_ms, 8 * 60).unwrap();
        let list_texts = mounted_list.all_texts();
        let item_num_pos = list_texts
            .iter()
            .position(|t| t == "#7")
            .expect("item number #7 rendered");
        let title_pos = list_texts
            .iter()
            .position(|t| t == "Ship Inspector card split")
            .expect("item title rendered");
        assert!(item_num_pos < title_pos);

        // Item detail renders PR #108 distinct from #7 and opens external web URL.
        let mut mounted_detail =
            mount_item_detail(&snap, &status, &item.id, &bridge, now_ms, 8 * 60, |_| {});
        let detail_texts = mounted_detail.all_texts();
        assert!(detail_texts.iter().any(|t| t == "#7"));
        assert!(detail_texts.iter().any(|t| t == "PR #108"));

        mounted_detail.press_text("PR #108");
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
            .timestamp_millis();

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
        assert_eq!(rows[0].wait_id.as_str(), "bot_wait_active");
        assert!(rows[0].is_current_topic);
        assert_eq!(rows[0].topic_label, "PR Review Thread");
        assert_eq!(rows[0].linked_item_number, Some(9));
        assert_eq!(rows[0].due_label, "20 分钟后 · 14:20");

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
        assert!(active_prompt_pos < other_prompt_pos);
        assert!(texts.iter().any(|t| t == "#9"));
        assert!(texts.iter().any(|t| t == "#15"));
        assert!(texts.iter().any(|t| t == "20 分钟后 · 14:20"));
        assert!(texts.iter().any(|t| t == "即将触发"));

        assert!(
            mounted
                .find_clickable_ancestor("PR Review Thread")
                .is_none()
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
        assert_eq!(
            format_wait_due_label_with_offset(
                now_ms + 30 * 3_600_000,
                now_ms,
                8 * 60,
                BotSpaceLocale::ZhCn
            ),
            "明天 20:00"
        );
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
    fn snooze_picker_emits_local_until_ms_from_item_detail() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 30, 0)
            .unwrap()
            .timestamp_millis();

        let mut status = make_bot_status(home_sid);
        let needs_you_item = make_item(
            &status.bot.id,
            "bot_item_ny",
            4,
            "Approve schema migration",
            BotItemStatus::NeedsYou,
            now_ms,
        );
        status.open_items.push(needs_you_item.clone());
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        let mut mounted = mount_item_detail(
            &snap,
            &status,
            &needs_you_item.id,
            &bridge,
            now_ms,
            8 * 60,
            |sig| sig.item_detail_snooze_menu_open.set(true),
        );
        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "今天 18:00"));
        assert!(texts.iter().any(|t| t == "明天 09:00"));

        mounted.press_text("今天 18:00");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::SnoozeItem {
                bot_id,
                item_id,
                until_ms,
            }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(item_id, needs_you_item.id);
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
        status.open_items.push(item.clone());

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::En,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge_items, mut rx_items) = BotSpaceBridge::new(snap.clone());
        let mounted_detail =
            mount_item_detail(&snap, &status, &item.id, &bridge_items, now_ms, 0, |_| {});
        let item_texts = mounted_detail.all_texts();
        assert!(!item_texts.iter().any(|t| t == "PR #0"));
        assert!(item_texts.iter().any(|t| t == "PR #42"));
        assert!(mounted_detail.find_clickable_ancestor("PR #42").is_none());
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
    fn needs_you_group_caps_overflow_at_five_and_toggles_expansion() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid);
        let now_ms = Utc
            .with_ymd_and_hms(2026, 12, 7, 6, 30, 0)
            .unwrap()
            .timestamp_millis();

        for idx in 1..=7 {
            status.open_items.push(make_item(
                &status.bot.id,
                &format!("bot_item_{idx}"),
                idx,
                &format!("Decision item {idx}"),
                BotItemStatus::NeedsYou,
                now_ms + (idx as i64) * 1_000,
            ));
        }

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
        let expanded_mirror = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let expanded_w = expanded_mirror.clone();
        let status_clone = status.clone();
        let snap_clone = snap.clone();
        let bridge_clone = bridge.clone();
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let pal = bot_palette(status_clone.bot.avatar.tile_color, false);
            let code_family = SharedString::from("monospace");
            let sig = BotInspectorSignals::new();
            effect(move || {
                expanded_w.store(
                    sig.items_needs_you_expanded.get(),
                    std::sync::atomic::Ordering::SeqCst,
                );
            });
            render_bot_items_section(
                &snap_clone,
                &status_clone,
                &code_family,
                pal,
                theme,
                &bridge_clone,
                sig,
                now_ms,
                8 * 60,
                false,
            )
        })
        .unwrap();

        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "展开全部（7）"));
        assert!(!texts.iter().any(|t| t == "Decision item 1"));
        mounted.press_text("展开全部（7）");
        assert!(expanded_mirror.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn grouped_items_partitions_semantic_buckets_and_applies_search_and_needs_you_filter() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid.clone());
        let now_ms = 20 * 86_400 * 1000_i64;
        let stale_ts = now_ms - 6 * 86_400 * 1000;

        let ny_item = make_item(
            &status.bot.id,
            "bot_item_ny",
            1,
            "Confirm API schema",
            BotItemStatus::NeedsYou,
            now_ms - 1_000,
        );
        let work_item = make_item(
            &status.bot.id,
            "bot_item_work",
            2,
            "Refactor sidebar",
            BotItemStatus::Working,
            now_ms - 2_000,
        );
        let wait_item = make_item(
            &status.bot.id,
            "bot_item_wait",
            3,
            "Await CI pipeline",
            BotItemStatus::Waiting,
            now_ms - 3_000,
        );
        let plan_item = make_item(
            &status.bot.id,
            "bot_item_plan",
            4,
            "Draft changelog",
            BotItemStatus::Planned,
            now_ms - 4_000,
        );
        let mut snoozed_item = make_item(
            &status.bot.id,
            "bot_item_snz",
            5,
            "Revisit cache",
            BotItemStatus::NeedsYou,
            now_ms - 5_000,
        );
        snoozed_item.snoozed_until_ms = Some(now_ms + 3_600_000);
        let stale_item = make_item(
            &status.bot.id,
            "bot_item_stale",
            6,
            "Old migration",
            BotItemStatus::Waiting,
            stale_ts,
        );
        let closed_item = make_item(
            &status.bot.id,
            "bot_item_done",
            7,
            "Shipped telemetry",
            BotItemStatus::Done,
            now_ms - 10_000,
        );

        status.open_items = vec![
            ny_item,
            work_item,
            wait_item,
            plan_item,
            snoozed_item,
            stale_item,
        ];

        let all = group_bot_items_for_display(
            &status,
            std::slice::from_ref(&closed_item),
            "",
            false,
            now_ms,
        );
        assert_eq!(all.needs_you_items.len(), 1);
        assert_eq!(all.working_items.len(), 1);
        assert_eq!(all.waiting_items.len(), 1);
        assert_eq!(all.planned_items.len(), 1);
        assert_eq!(all.snoozed_items.len(), 1);
        assert_eq!(all.stale_items.len(), 1);
        assert_eq!(all.closed_items.len(), 1);
        assert_eq!(all.ordered_item_ids.len(), 7);

        let ny_only = group_bot_items_for_display(
            &status,
            std::slice::from_ref(&closed_item),
            "",
            true,
            now_ms,
        );
        assert_eq!(ny_only.needs_you_items.len(), 1);
        assert!(ny_only.working_items.is_empty());
        assert!(ny_only.snoozed_items.is_empty());
        assert!(ny_only.closed_items.is_empty());

        let search_hit = group_bot_items_for_display(&status, &[closed_item], "#2", false, now_ms);
        assert_eq!(search_hit.working_items.len(), 1);
        assert_eq!(search_hit.working_items[0].number, 2);
        assert!(search_hit.needs_you_items.is_empty());
    }

    #[test]
    fn items_section_default_collapses_secondary_groups_and_loads_closed_on_demand() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid);
        let now_ms = 20 * 86_400 * 1000_i64;
        status.open_items.push(make_item(
            &status.bot.id,
            "bot_item_work",
            10,
            "Active build",
            BotItemStatus::Working,
            now_ms,
        ));
        status.open_items.push(make_item(
            &status.bot.id,
            "bot_item_plan",
            11,
            "Future cleanup",
            BotItemStatus::Planned,
            now_ms,
        ));

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            direct_closed_items_loaded: false,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        let mut mounted =
            mount_items_card(&status, &bridge, BotSpaceLocale::ZhCn, now_ms, 8 * 60).unwrap();
        let texts = mounted.all_texts();
        // Working is expanded by default; Planned is collapsed by default
        assert!(texts.iter().any(|t| t == "Active build"));
        assert!(texts.iter().any(|t| t == "已计划"));
        assert!(!texts.iter().any(|t| t == "Future cleanup"));
        assert!(texts.iter().any(|t| t == "已关闭"));

        // Expanding "已关闭" emits on-demand LoadClosedItems(bot_id)
        mounted.press_text("已关闭");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::LoadClosedItems(bot_id)) => {
                assert_eq!(bot_id, status.bot.id);
            }
            other => panic!("expected LoadClosedItems command, got {other:?}"),
        }
    }

    #[test]
    fn items_section_stale_cancel_all_confirms_and_cancels_all_stale_items() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let mut status = make_bot_status(home_sid);
        let now_ms = 20 * 86_400 * 1000_i64;
        let stale_ts = now_ms - 7 * 86_400 * 1000;
        let s1 = make_item(
            &status.bot.id,
            "bot_item_s1",
            21,
            "Stale task one",
            BotItemStatus::Waiting,
            stale_ts,
        );
        let s2 = make_item(
            &status.bot.id,
            "bot_item_s2",
            22,
            "Stale task two",
            BotItemStatus::Planned,
            stale_ts,
        );
        status.open_items = vec![s1.clone(), s2.clone()];

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        let status_c = status.clone();
        let snap_c = snap.clone();
        let bridge_c = bridge.clone();
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let pal = bot_palette(status_c.bot.avatar.tile_color, false);
            let code_family = SharedString::from("monospace");
            let sig = BotInspectorSignals::new();
            sig.items_cancel_stale_armed.set(true);
            render_bot_items_section(
                &snap_c,
                &status_c,
                &code_family,
                pal,
                theme,
                &bridge_c,
                sig,
                now_ms,
                8 * 60,
                false,
            )
        })
        .unwrap();

        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "取消全部 2 条滞留事项？"));
        mounted.press_text("确认取消");

        let mut canceled_ids = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::UpdateItemStatus {
                item_id, status, ..
            } = cmd
            {
                assert_eq!(status, BotItemStatus::Canceled);
                canceled_ids.push(item_id);
            }
        }
        assert_eq!(canceled_ids.len(), 2);
        assert!(canceled_ids.contains(&s1.id));
        assert!(canceled_ids.contains(&s2.id));
    }

    #[test]
    fn item_detail_quick_option_and_reply_emit_reply_needs_you_item() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let topic_sid = VibexSessionId::parse("session_topic_41").unwrap();
        let mut status = make_bot_status(home_sid.clone());
        let now_ms = 20 * 86_400 * 1000_i64;

        let mut item = make_item(
            &status.bot.id,
            "bot_item_41",
            41,
            "Choose release target",
            BotItemStatus::NeedsYou,
            now_ms,
        );
        item.origin_session_id = Some(topic_sid.clone());
        item.summary = Some("Ready to tag v0.1.18 once confirmed.".to_string());
        item.question = Some(vibex_core::BotItemQuestion {
            prompt: "Should we include the mobile patch?".to_string(),
            detail: Some("All CI checks are green.".to_string()),
            session_id: None,
            worker_session_id: None,
            approval_request_id: None,
            options: vec!["Include mobile".to_string(), "Desktop only".to_string()],
        });
        status.open_items.push(item.clone());

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        snap.bot_topics.insert(
            status.bot.id.clone(),
            vec![make_topic(
                &status.bot.id,
                &topic_sid,
                "Release 0.1.18",
                false,
            )],
        );
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        let mut mounted =
            mount_item_detail(&snap, &status, &item.id, &bridge, now_ms, 8 * 60, |_| {});
        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "#41"));
        assert!(
            texts
                .iter()
                .any(|t| t == "Should we include the mobile patch?")
        );
        assert!(
            texts
                .iter()
                .any(|t| t == "Ready to tag v0.1.18 once confirmed.")
        );
        assert!(texts.iter().any(|t| t == "来源话题 · Release 0.1.18"));

        // Clicking a recommended quick option dispatches ReplyNeedsYouItem directly
        mounted.press_text("Include mobile");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::ReplyNeedsYouItem {
                bot_id,
                item_id,
                session_id,
                item_title,
                reply_text,
            }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(item_id, item.id);
                assert_eq!(session_id, topic_sid);
                assert_eq!(item_title, "Choose release target");
                assert_eq!(reply_text, "Include mobile");
            }
            other => panic!("expected ReplyNeedsYouItem command, got {other:?}"),
        }

        // Clicking source topic chip jumps directly to origin topic
        mounted.press_text("来源话题 · Release 0.1.18");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::SelectBotTopic { bot_id, session_id }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(session_id, topic_sid);
            }
            other => panic!("expected SelectBotTopic command, got {other:?}"),
        }
    }

    #[test]
    fn room_activity_board_aggregates_and_filters_across_members() {
        let now_ms = 20 * 86_400 * 1000_i64;
        let home_a = VibexSessionId::parse("session_a").unwrap();
        let home_b = VibexSessionId::parse("session_b").unwrap();

        let mut bot_a = make_bot_status(home_a.clone());
        bot_a.bot.id = BotId::parse("bot_alpha").unwrap();
        bot_a.bot.name = "Alpha".to_string();
        bot_a.active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: bot_a.bot.id.clone(),
            parent_session_id: Some(home_a.clone()),
            item_id: None,
            item_number: None,
            child_session_id: Some(VibexSessionId::parse("session_worker_a").unwrap()),
            project_id: None,
            workspace_id: None,
            title: "Build release binaries".to_string(),
            status: "running".to_string(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: now_ms - 5_000,
        });
        bot_a.open_items.push(make_item(
            &bot_a.bot.id,
            "bot_item_a1",
            11,
            "Audit CI flakes",
            BotItemStatus::Working,
            now_ms - 10_000,
        ));

        let mut bot_b = make_bot_status(home_b.clone());
        bot_b.bot.id = BotId::parse("bot_beta").unwrap();
        bot_b.bot.name = "Beta".to_string();
        let item_b = make_item(
            &bot_b.bot.id,
            "bot_item_b1",
            22,
            "Approve schema migration",
            BotItemStatus::NeedsYou,
            now_ms - 2_000,
        );
        bot_b.open_items.push(item_b.clone());

        let room = BotRoomRecord {
            id: "room_eng".to_string(),
            group_id: None,
            title: "Core Team".to_string(),
            member_bot_ids: vec![bot_a.bot.id.clone(), bot_b.bot.id.clone()],
            member_refs: Vec::new(),
            lead_bot_id: bot_a.bot.id.clone(),
            reply_mode: vibex_core::BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: Some(bot_b.bot.id.clone()),
            created_at_ms: now_ms - 100_000,
            updated_at_ms: now_ms - 1_000,
        };

        let mut by_id = HashMap::new();
        by_id.insert(&bot_a.bot.id, &bot_a);
        by_id.insert(&bot_b.bot.id, &bot_b);

        // Full board aggregates both members
        let full = super::room::collect_room_activity(&room, &by_id, None, false);
        assert_eq!(full.total_needs_you, 1);
        assert_eq!(full.total_running, 1);
        assert_eq!(full.needs_you.len(), 1);
        assert_eq!(full.active_workers.len(), 1);
        assert_eq!(full.open_followups.len(), 1);

        // Filtering by Alpha shows Alpha's worker & follow-up only (while hero totals stay intact)
        let alpha_only =
            super::room::collect_room_activity(&room, &by_id, Some(&bot_a.bot.id), false);
        assert_eq!(alpha_only.total_needs_you, 1);
        assert_eq!(alpha_only.needs_you.len(), 0);
        assert_eq!(alpha_only.active_workers.len(), 1);
        assert_eq!(alpha_only.open_followups.len(), 1);

        // Needs-you-only hides workers & regular follow-ups
        let ny_only = super::room::collect_room_activity(&room, &by_id, None, true);
        assert_eq!(ny_only.needs_you.len(), 1);
        assert!(ny_only.active_workers.is_empty());
        assert!(ny_only.open_followups.is_empty());

        // Clicking a NeedsYou row in the mounted room inspector emits SelectBot + RevealInspectorRequest
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(bot_a);
        snap.statuses.push(bot_b.clone());
        snap.rooms.push(room.clone());
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());
        let mut reveal_rx = bridge.subscribe_reveal_inspector();
        let snap_c = snap.clone();
        let room_c = room.clone();
        let bridge_c = bridge.clone();
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            let clock = crate::avatar::use_avatar_clock();
            Some(
                view()
                    .w(px(340.0))
                    .h(px(720.0))
                    .child(render_room_inspector(
                        &snap_c, &room_c, theme, bridge_c, sig, clock,
                    )),
            )
        })
        .unwrap();

        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "协作动态"));
        assert!(texts.iter().any(|t| t == "成员知识库"));
        assert!(texts.iter().any(|t| t == "Approve schema migration"));
        assert!(texts.iter().any(|t| t == "Build release binaries"));

        mounted.press_text("Approve schema migration");
        match cmd_rx.try_recv().ok() {
            Some(BotSpaceCommand::SelectBot(id)) => assert_eq!(id, bot_b.bot.id),
            other => panic!("expected SelectBot, got {other:?}"),
        }
        match reveal_rx.try_recv().ok() {
            Some(req) => {
                assert_eq!(req.bot_id, bot_b.bot.id);
                assert_eq!(
                    req.target,
                    crate::bridge::RevealInspectorTarget::Item(item_b.id)
                );
            }
            None => panic!("expected RevealInspectorRequest for clicked room NeedsYou item"),
        }
    }

    #[test]
    fn room_inspector_settings_drilldown_and_member_dropdown_preserve_federated_controls() {
        let now_ms = 20 * 86_400 * 1000_i64;
        let home_a = VibexSessionId::parse("session_ra").unwrap();
        let mut bot_a = make_bot_status(home_a);
        bot_a.bot.id = BotId::parse("bot_lead").unwrap();
        bot_a.bot.name = "LeadBot".to_string();

        let room = BotRoomRecord {
            id: "room_fed".to_string(),
            group_id: None,
            title: "Ops Room".to_string(),
            member_bot_ids: vec![bot_a.bot.id.clone()],
            member_refs: vec![
                vibex_core::QualifiedBotRef {
                    instance_id: None,
                    bot_id: bot_a.bot.id.clone(),
                    cached_name: Some("LeadBot".to_string()),
                },
                vibex_core::QualifiedBotRef::remote(
                    "prod-box".to_string(),
                    BotId::parse("bot_remote").unwrap(),
                    Some("Sentinel".to_string()),
                ),
            ],
            lead_bot_id: bot_a.bot.id.clone(),
            reply_mode: vibex_core::BotRoomReplyMode::MentionsOnly,
            last_addressed_bot_id: None,
            created_at_ms: now_ms - 5_000,
            updated_at_ms: now_ms,
        };

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(bot_a);
        snap.rooms.push(room.clone());
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());

        // 1. Member live status dropdown shows local + remote @instance members
        let snap_dd = snap.clone();
        let room_dd = room.clone();
        let bridge_dd = bridge.clone();
        let mounted_dd = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            let clock = crate::avatar::use_avatar_clock();
            sig.room_synced_id.set(Some(room_dd.id.clone()));
            sig.room_member_dropdown_open.set(true);
            Some(
                view()
                    .w(px(340.0))
                    .h(px(720.0))
                    .child(render_room_inspector(
                        &snap_dd, &room_dd, theme, bridge_dd, sig, clock,
                    )),
            )
        })
        .unwrap();
        let dd_texts = mounted_dd.all_texts();
        assert!(dd_texts.iter().any(|t| t == "LeadBot"));
        assert!(dd_texts.iter().any(|t| t == "Sentinel"));
        assert!(dd_texts.iter().any(|t| t == "@prod-box"));
        assert!(dd_texts.iter().any(|t| t == "管理成员与路由"));

        // 2. Room Settings drill-down preserves routing, lead Bot, remote members & delete
        let snap_cfg = snap;
        let room_cfg = room;
        let bridge_cfg = bridge;
        let mounted_cfg = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            let clock = crate::avatar::use_avatar_clock();
            sig.room_synced_id.set(Some(room_cfg.id.clone()));
            sig.room_title.set(room_cfg.title.clone());
            sig.room_settings_open.set(true);
            Some(
                view()
                    .w(px(340.0))
                    .h(px(720.0))
                    .child(render_room_inspector(
                        &snap_cfg, &room_cfg, theme, bridge_cfg, sig, clock,
                    )),
            )
        })
        .unwrap();
        let cfg_texts = mounted_cfg.all_texts();
        assert!(cfg_texts.iter().any(|t| t == "Ops Room"));
        assert!(cfg_texts.iter().any(|t| t == "设置"));
        assert!(cfg_texts.iter().any(|t| t == "消息路由"));
        assert!(cfg_texts.iter().any(|t| t == "群聊成员"));
        assert!(cfg_texts.iter().any(|t| t == "@prod-box"));
        assert!(cfg_texts.iter().any(|t| t == "删除群聊"));
    }

    #[test]
    fn reveal_inspector_channel_supports_activity_item_and_settings() {
        let snap = BotSpaceSnapshot::default();
        let (bridge, _rx) = BotSpaceBridge::new(snap);
        let mut reveal_rx = bridge.subscribe_reveal_inspector();
        let bid = BotId::parse("bot_rev").unwrap();
        let iid = BotItemId::parse("bot_item_99").unwrap();

        bridge.reveal_inspector(crate::bridge::RevealInspectorRequest {
            bot_id: bid.clone(),
            target: crate::bridge::RevealInspectorTarget::Activity,
        });
        bridge.reveal_inspector(crate::bridge::RevealInspectorRequest {
            bot_id: bid.clone(),
            target: crate::bridge::RevealInspectorTarget::Item(iid.clone()),
        });
        bridge.reveal_inspector(crate::bridge::RevealInspectorRequest {
            bot_id: bid.clone(),
            target: crate::bridge::RevealInspectorTarget::SettingsRoot,
        });
        bridge.reveal_inspector(crate::bridge::RevealInspectorRequest {
            bot_id: bid.clone(),
            target: crate::bridge::RevealInspectorTarget::Settings(BotSettingsPage::Automation),
        });

        assert_eq!(
            reveal_rx.try_recv().unwrap().target,
            crate::bridge::RevealInspectorTarget::Activity
        );
        assert_eq!(
            reveal_rx.try_recv().unwrap().target,
            crate::bridge::RevealInspectorTarget::Item(iid)
        );
        assert_eq!(
            reveal_rx.try_recv().unwrap().target,
            crate::bridge::RevealInspectorTarget::SettingsRoot
        );
        assert_eq!(
            reveal_rx.try_recv().unwrap().target,
            crate::bridge::RevealInspectorTarget::Settings(BotSettingsPage::Automation)
        );
    }

    #[test]
    fn automation_and_watches_prioritizes_failed_keeps_visible_when_collapsed_and_supports_run_now_and_two_step_delete()
     {
        use vibex_core::{
            ProviderKind, ScheduledTask, ScheduledTaskBotRoutineMode,
            ScheduledTaskIntervalSchedule, ScheduledTaskPrecheckKind, ScheduledTaskRun,
            ScheduledTaskRunId, ScheduledTaskRunStatus, ScheduledTaskRunTrigger,
            ScheduledTaskSchedule, ScheduledTaskStatus, ScheduledTaskTarget,
        };

        let home_sid = VibexSessionId::parse("session_auto").unwrap();
        let status = make_bot_status(home_sid);
        let now_ms = 20 * 86_400 * 1000_i64;

        let make_routine =
            |id: &str, title: &str, st: ScheduledTaskStatus, next_ms: Option<i64>| ScheduledTask {
                id: ScheduledTaskId::parse(id).unwrap(),
                title: title.to_string(),
                prompt: "Check repo".to_string(),
                project_id: None,
                workspace_id: None,
                workspace_root: "/tmp".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                provider_kind: ProviderKind::Claude,
                provider_profile_id: None,
                schedule: ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                    every_seconds: 3600,
                    start_at_ms: now_ms,
                    end_at_ms: None,
                }),
                status: st,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                target: ScheduledTaskTarget::BotRoutine {
                    bot_id: status.bot.id.clone(),
                    mode: ScheduledTaskBotRoutineMode::HomeSession,
                    precheck: ScheduledTaskPrecheckKind::None,
                    target_session_id: None,
                    delivery_session_id: None,
                },
                next_run_at_ms: next_ms,
                created_at_ms: now_ms - 10_000,
                updated_at_ms: now_ms - 1_000,
                deleted_at_ms: None,
            };

        let paused_task = make_routine(
            "scheduled_task_paused",
            "Paused digest",
            ScheduledTaskStatus::Paused,
            Some(now_ms + 1_000),
        );
        let active_task = make_routine(
            "scheduled_task_active",
            "Hourly scan",
            ScheduledTaskStatus::Active,
            Some(now_ms + 600_000),
        );
        let failed_task = make_routine(
            "scheduled_task_failed",
            "Broken nightly",
            ScheduledTaskStatus::Active,
            Some(now_ms + 3_600_000),
        );

        let mut runs = HashMap::new();
        runs.insert(
            failed_task.id.clone(),
            ScheduledTaskRun {
                id: ScheduledTaskRunId::new(),
                task_id: failed_task.id.clone(),
                status: ScheduledTaskRunStatus::Failed,
                trigger: ScheduledTaskRunTrigger::Scheduler,
                session_id: None,
                due_at_ms: now_ms - 5_000,
                started_at_ms: Some(now_ms - 4_000),
                ended_at_ms: Some(now_ms - 3_000),
                attempt: 1,
                error_code: Some("provider/timeout".to_string()),
                error_message: Some("Provider request timed out".to_string()),
                redacted_diagnostics: Vec::new(),
                created_at_ms: now_ms - 5_000,
                updated_at_ms: now_ms - 3_000,
            },
        );

        let all = vec![
            paused_task.clone(),
            active_task.clone(),
            failed_task.clone(),
        ];
        let ordered = super::home::sort_routines_for_display(&all, &runs);
        let titles: Vec<&str> = ordered.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Broken nightly", "Hourly scan", "Paused digest"]
        );

        // Collapsed section MUST still surface the failing routine so errors never hide
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            direct_routines: all,
            direct_routine_runs: runs,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());

        let snap_collapsed = snap.clone();
        let status_collapsed = status.clone();
        let bridge_collapsed = bridge.clone();
        let mounted_collapsed = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.section_collapsed.update(|s| {
                s.insert("activity_routines");
            });
            Some(
                view()
                    .w(px(340.0))
                    .h(px(720.0))
                    .child(super::home::render_bot_activity_tab(
                        &snap_collapsed,
                        &status_collapsed,
                        theme,
                        bridge_collapsed,
                        sig,
                    )),
            )
        })
        .unwrap();
        let collapsed_texts = mounted_collapsed.all_texts();
        assert!(collapsed_texts.iter().any(|t| t == "自动化与监听"));
        assert!(collapsed_texts.iter().any(|t| t == "Broken nightly"));
        assert!(
            collapsed_texts
                .iter()
                .any(|t| t == "Provider request timed out")
        );
        assert!(!collapsed_texts.iter().any(|t| t == "Hourly scan"));

        // Opening routine `⋯` menu exposes Run now + 2-step Delete routine confirmation
        let snap_menu = snap;
        let status_menu = status.clone();
        let bridge_menu = bridge.clone();
        let target_tid = failed_task.id.clone();
        let mut mounted_menu = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.routine_menu_open.set(Some(target_tid.clone()));
            sig.routine_delete_armed.set(Some(target_tid));
            Some(
                view()
                    .w(px(340.0))
                    .h(px(720.0))
                    .child(super::home::render_bot_activity_tab(
                        &snap_menu,
                        &status_menu,
                        theme,
                        bridge_menu,
                        sig,
                    )),
            )
        })
        .unwrap();

        let menu_texts = mounted_menu.all_texts();
        assert!(menu_texts.iter().any(|t| t == "立即运行"));
        assert!(menu_texts.iter().any(|t| t == "确认删除例行任务"));

        mounted_menu.press_text("立即运行");
        match cmd_rx.try_recv().ok() {
            Some(BotSpaceCommand::RunRoutineNow { bot_id, task_id }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(task_id, failed_task.id);
            }
            other => panic!("expected RunRoutineNow, got {other:?}"),
        }
    }

    #[test]
    fn identity_behavior_preferences_apply_immediately_on_click() {
        let home_sid = VibexSessionId::parse("session_idpref").unwrap();
        let status = make_bot_status(home_sid);
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());

        let snap_c = snap;
        let status_c = status.clone();
        let bridge_c = bridge;
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.sync_for_bot(&status_c, "");
            sig.route.set(BotInspectorRoute::SettingsSubpage(
                BotSettingsPage::IdentityBehavior,
            ));
            let clock = crate::avatar::use_avatar_clock();
            Some(view().w(px(340.0)).h(px(720.0)).child(render_bot_inspector(
                &snap_c, &status_c, theme, bridge_c, sig, clock,
            )))
        })
        .unwrap();

        // Clicking a reply style pill dispatches UpdateBotProfile immediately
        let concise_label =
            crate::theme::reply_style_label(BotReplyStyle::Concise, BotSpaceLocale::ZhCn);
        mounted.press_text(concise_label);
        match cmd_rx.try_recv().ok() {
            Some(BotSpaceCommand::UpdateBotProfile {
                bot_id,
                reply_style,
                ..
            }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(reply_style, BotReplyStyle::Concise);
            }
            other => panic!("expected instant UpdateBotProfile, got {other:?}"),
        }
    }

    #[test]
    fn hero_resolves_tailored_bio_for_legacy_default_description_and_preserves_custom() {
        let home_sid = VibexSessionId::parse("session_hero_bio").unwrap();
        let mut status = make_bot_status(home_sid);
        status.bot.name = "团子".to_string();
        status.bot.description = "Persistent engineering Bot".to_string();

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());

        let snap_legacy = snap.clone();
        let status_legacy = status.clone();
        let bridge_legacy = bridge.clone();
        let mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            let clock = crate::avatar::use_avatar_clock();
            Some(view().w(px(340.0)).h(px(720.0)).child(render_bot_inspector(
                &snap_legacy,
                &status_legacy,
                theme,
                bridge_legacy,
                sig,
                clock,
            )))
        })
        .unwrap();
        let texts = mounted.all_texts();
        assert!(
            !texts.iter().any(|t| t == "Persistent engineering Bot"),
            "legacy generic description must not leak to Hero UI: {texts:?}"
        );
        let expected_orb_bio = crate::controls::resolved_bot_description(&status.bot, snap.locale);
        assert!(
            texts.iter().any(|t| t == &expected_orb_bio),
            "expected tailored preset bio `{expected_orb_bio}`, got: {texts:?}"
        );

        // Custom descriptions are preserved verbatim.
        status.bot.description = "负责整理发布说明与回归清单".to_string();
        assert_eq!(
            crate::controls::resolved_bot_description(&status.bot, BotSpaceLocale::ZhCn),
            "负责整理发布说明与回归清单"
        );
    }

    #[test]
    fn library_tab_renders_separate_memory_and_soul_colored_cards_with_actions() {
        let home_sid = VibexSessionId::parse("session_lib_split").unwrap();
        let status = make_bot_status(home_sid);
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());

        let snap_c = snap;
        let status_c = status.clone();
        let bridge_c = bridge;
        let mut mounted = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            Some(
                view()
                    .w(px(340.0))
                    .h(px(720.0))
                    .child(library::render_bot_library_tab(
                        &snap_c, &status_c, theme, bridge_c, sig,
                    )),
            )
        })
        .unwrap();
        let texts = mounted.all_texts();
        for expected in [
            "长期记忆",
            "MEMORY.md",
            "按关键词遗忘",
            "历史整理",
            "性格与原则",
            "SOUL.md",
        ] {
            assert!(
                texts.iter().any(|t| t == expected),
                "expected `{expected}` in split Library cards, got: {texts:?}"
            );
        }

        mounted.press_text("性格与原则");
        assert!(matches!(
            cmd_rx.try_recv().ok(),
            Some(BotSpaceCommand::OpenSoulDoc(bid)) if bid == status.bot.id
        ));

        mounted.press_text("长期记忆");
        assert!(matches!(
            cmd_rx.try_recv().ok(),
            Some(BotSpaceCommand::OpenGlobalMemory(bid)) if bid == status.bot.id
        ));
    }

    #[test]
    fn item_detail_quick_reply_prefers_question_session_id_over_origin_session_id() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let origin_sid = VibexSessionId::parse("session_origin_topic_a").unwrap();
        let asking_sid = VibexSessionId::parse("session_asking_topic_b").unwrap();
        let mut status = make_bot_status(home_sid.clone());
        let now_ms = 20 * 86_400 * 1000_i64;

        let mut item = make_item(
            &status.bot.id,
            "bot_item_42",
            42,
            "Ship cross-topic fix",
            BotItemStatus::NeedsYou,
            now_ms,
        );
        item.origin_session_id = Some(origin_sid.clone());
        item.question = Some(vibex_core::BotItemQuestion {
            prompt: "Confirm merge in Topic B?".to_string(),
            detail: None,
            session_id: Some(asking_sid.clone()),
            worker_session_id: None,
            approval_request_id: None,
            options: vec!["Merge now".to_string(), "Hold".to_string()],
        });
        status.open_items.push(item.clone());

        assert_eq!(
            items::resolve_item_reply_session_id(&item, None, Some(&origin_sid), Some(&home_sid)),
            Some(asking_sid.clone())
        );

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        snap.bot_topics.insert(
            status.bot.id.clone(),
            vec![
                make_topic(&status.bot.id, &origin_sid, "Topic A", false),
                make_topic(&status.bot.id, &asking_sid, "Topic B", false),
            ],
        );
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        let mut mounted =
            mount_item_detail(&snap, &status, &item.id, &bridge, now_ms, 8 * 60, |_| {});
        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "来源话题 · Topic B"));

        mounted.press_text("Merge now");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::ReplyNeedsYouItem {
                bot_id,
                item_id,
                session_id,
                reply_text,
                ..
            }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(item_id, item.id);
                assert_eq!(session_id, asking_sid);
                assert_eq!(reply_text, "Merge now");
            }
            other => panic!("expected ReplyNeedsYouItem routed to asking_sid, got {other:?}"),
        }

        mounted.press_text("来源话题 · Topic B");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::SelectBotTopic { bot_id, session_id }) => {
                assert_eq!(bot_id, status.bot.id);
                assert_eq!(session_id, asking_sid);
            }
            other => panic!("expected SelectBotTopic routed to asking_sid, got {other:?}"),
        }
    }

    #[test]
    fn resolve_item_reply_session_id_prefers_linked_needs_you_fallback_for_archived_topic() {
        let home_sid = VibexSessionId::parse("session_home").unwrap();
        let origin_sid = VibexSessionId::parse("session_live_topic_a").unwrap();
        let archived_asking_sid = VibexSessionId::parse("session_archived_topic_b").unwrap();
        let mut status = make_bot_status(home_sid.clone());
        let now_ms = 20 * 86_400 * 1000_i64;

        let mut item = make_item(
            &status.bot.id,
            "bot_item_43",
            43,
            "Confirm archived-topic fallback",
            BotItemStatus::NeedsYou,
            now_ms,
        );
        item.origin_session_id = Some(origin_sid.clone());
        item.question = Some(vibex_core::BotItemQuestion {
            prompt: "Confirm fallback reply?".to_string(),
            detail: None,
            session_id: Some(archived_asking_sid.clone()),
            worker_session_id: None,
            approval_request_id: None,
            options: vec!["Confirm".to_string()],
        });

        let linked_entry = vibex_core::BotNeedsYouEntry {
            id: format!("item:{}", item.id.as_str()),
            bot_id: status.bot.id.clone(),
            bot_name: status.bot.name.clone(),
            item_id: Some(item.id.clone()),
            item_number: Some(item.number),
            session_id: origin_sid.clone(),
            worker_session_id: None,
            title: "#43 Confirm archived-topic fallback".to_string(),
            detail: "Confirm fallback reply?".to_string(),
            question_detail: None,
            linked_pr_url: None,
            options: vec!["Confirm".to_string()],
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: now_ms,
        };

        // With linked_needs_you present, Inspector reuses the backend's live fallback session.
        assert_eq!(
            items::resolve_item_reply_session_id(
                &item,
                Some(&linked_entry),
                Some(&home_sid),
                Some(&home_sid),
            ),
            Some(origin_sid.clone())
        );
        // Without linked_needs_you, question.session_id is still preferred over origin_session_id.
        assert_eq!(
            items::resolve_item_reply_session_id(&item, None, Some(&home_sid), Some(&home_sid)),
            Some(archived_asking_sid.clone())
        );

        status.open_items.push(item.clone());
        status.needs_you.push(linked_entry);
        let mut archived_topic =
            make_topic(&status.bot.id, &archived_asking_sid, "Archived B", false);
        archived_topic.archived_at_ms = Some(now_ms - 1_000);
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        snap.bot_topics.insert(
            status.bot.id.clone(),
            vec![
                make_topic(&status.bot.id, &origin_sid, "Topic A", false),
                archived_topic,
            ],
        );
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        let mut mounted =
            mount_item_detail(&snap, &status, &item.id, &bridge, now_ms, 8 * 60, |_| {});
        let texts = mounted.all_texts();
        assert!(texts.iter().any(|t| t == "来源话题 · Topic A"));

        mounted.press_text("Confirm");
        match rx.try_recv().ok() {
            Some(BotSpaceCommand::ReplyNeedsYouItem { session_id, .. }) => {
                assert_eq!(session_id, origin_sid);
            }
            other => panic!("expected ReplyNeedsYouItem routed to live origin_sid, got {other:?}"),
        }
    }

    #[test]
    fn cloud_assistant_inspector_unifies_hero_and_trims_local_only_controls() {
        use vibex_core::{
            BotBackingKind, CloudAssistantAccountId, CloudAssistantAccountView,
            CloudAssistantCapabilities, CloudAssistantConnectionState, CloudAssistantConnectorId,
        };

        let home_sid = VibexSessionId::parse("session_cloud_insp").unwrap();
        let mut status = make_bot_status(home_sid);
        status.bot.name = "Muse".to_string();
        status.bot.backing_kind = BotBackingKind::CloudAssistant;
        let account_id = CloudAssistantAccountId::parse("ca_acc_muse").unwrap();
        status.bot.cloud_assistant_account_id = Some(account_id.clone());

        let now = unix_timestamp_ms();
        let account = CloudAssistantAccountView {
            account_id: account_id.clone(),
            connector_id: CloudAssistantConnectorId::plugin("vibex-ai.muse-assistant", "muse")
                .unwrap(),
            connector_display_name: "Muse".to_string(),
            bot_id: status.bot.id.clone(),
            remote_account_id: "vm_muse_1".to_string(),
            display_name: Some("Muse".to_string()),
            account_email: Some("user@example.com".to_string()),
            accent_color: Some("teal".to_string()),
            connection_state: CloudAssistantConnectionState::Ready,
            state_detail: None,
            receive_proactive: true,
            last_synced_at_ms: Some(now - 10_000),
            capabilities: CloudAssistantCapabilities {
                list_conversations: true,
                create_conversation: true,
                image_input: true,
                attachment_download: true,
                approvals: true,
                cancel_turn: true,
                subtasks: false,
                asleep_check: true,
                live_status_stream: true,
            },
            service_home_url: Some("https://muse.ai".to_string()),
            active_handoff_count: 0,
            pending_approval_count: 0,
            plugin_id: Some("vibex-ai.muse-assistant".to_string()),
            plugin_version: Some("0.1.3".to_string()),
            created_at_ms: now - 60_000,
            updated_at_ms: now - 10_000,
        };

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..BotSpaceSnapshot::default()
        };
        snap.statuses.push(status.clone());
        snap.cloud_assistant_accounts.push(account);
        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());

        // 1. WorkTabs: unified Hero + Activity | Delegation tabs (no Library / Access / SOUL / Export / New topic)
        let snap_work = snap.clone();
        let status_work = status.clone();
        let bridge_work = bridge.clone();
        let mut mounted_work = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            let clock = crate::avatar::use_avatar_clock();
            Some(view().w(px(340.0)).h(px(720.0)).child(render_bot_inspector(
                &snap_work,
                &status_work,
                theme,
                bridge_work,
                sig,
                clock,
            )))
        })
        .unwrap();
        let work_texts = mounted_work.all_texts();
        for expected in [
            "Muse",
            "已连接",
            "动态",
            "委派授权",
            "暂停",
            "同步",
            "重新登录",
            "打开",
        ] {
            assert!(
                work_texts.iter().any(|t| t == expected),
                "expected `{expected}` in unified Cloud Bot WorkTabs, got: {work_texts:?}"
            );
        }
        for forbidden in ["知识库", "设备与权限", "SOUL", "导出", "新对话"] {
            assert!(
                !work_texts.iter().any(|t| t == forbidden),
                "local-only `{forbidden}` must not appear in Cloud Bot WorkTabs: {work_texts:?}"
            );
        }

        // Pressing Sync quick tile dispatches RetryCloudAssistantSync
        mounted_work.press_text("同步");
        assert!(matches!(
            cmd_rx.try_recv().ok(),
            Some(BotSpaceCommand::RetryCloudAssistantSync { account_id: id }) if id == account_id
        ));

        // 2. SettingsRoot: trimmed to Identity & Appearance, Tag, Active, Cloud Connection, Disconnect
        let snap_settings = snap.clone();
        let status_settings = status.clone();
        let bridge_settings = bridge.clone();
        let mounted_settings = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.sync_for_bot(&status_settings, "");
            sig.route.set(BotInspectorRoute::SettingsRoot);
            let clock = crate::avatar::use_avatar_clock();
            Some(view().w(px(340.0)).h(px(720.0)).child(render_bot_inspector(
                &snap_settings,
                &status_settings,
                theme,
                bridge_settings,
                sig,
                clock,
            )))
        })
        .unwrap();
        let settings_texts = mounted_settings.all_texts();
        for expected in [
            "形象与资料",
            "标签",
            "启用状态",
            "云端连接",
            "连接器插件",
            "断开账号",
        ] {
            assert!(
                settings_texts.iter().any(|t| t == expected),
                "expected `{expected}` in Cloud Bot SettingsRoot, got: {settings_texts:?}"
            );
        }
        for forbidden in [
            "Agent 与模型",
            "主动巡检与例行任务",
            "记忆整理与性格",
            "SayGo 与本机环境",
            "互联与远程",
            "导出备份",
            "删除 Bot",
        ] {
            assert!(
                !settings_texts.iter().any(|t| t == forbidden),
                "local-only `{forbidden}` must not appear in Cloud Bot SettingsRoot: {settings_texts:?}"
            );
        }

        // 3. Identity & Appearance subpage hides local Behavior controls
        let snap_id = snap;
        let status_id = status;
        let bridge_id = bridge;
        let mounted_id = mount_optional_card(move || {
            let theme = SpaceTheme::for_mode(false);
            let sig = BotInspectorSignals::new();
            sig.sync_for_bot(&status_id, "");
            sig.route.set(BotInspectorRoute::SettingsSubpage(
                BotSettingsPage::IdentityBehavior,
            ));
            let clock = crate::avatar::use_avatar_clock();
            Some(view().w(px(340.0)).h(px(720.0)).child(render_bot_inspector(
                &snap_id, &status_id, theme, bridge_id, sig, clock,
            )))
        })
        .unwrap();
        let id_texts = mounted_id.all_texts();
        assert!(id_texts.iter().any(|t| t == "3D 形象与配色"));
        for forbidden in ["回复与自治", "回复风格", "自治级别", "委派代码任务"] {
            assert!(
                !id_texts.iter().any(|t| t == forbidden),
                "local-only `{forbidden}` must not appear in Cloud Bot Identity subpage: {id_texts:?}"
            );
        }
    }
}
