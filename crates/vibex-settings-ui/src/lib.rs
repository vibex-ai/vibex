//! Native Shell (`nsh`) desktop Settings surface (`vibex-settings-ui`).
//!
//! 100% borderless tonal color-block design (`无边框色块设计`): zero `.border*`
//! calls or 1px hairline dividers anywhere in this crate. Visual hierarchy is
//! expressed purely through tonal surface elevation, padding, spacing, and
//! typography.

pub mod bridge;
mod controls;
mod icons;
mod modals;
pub mod search;
mod sections_compute;
mod sections_connections;
mod sections_general;
mod sections_layout;
mod sections_system;
mod sections_tools;
mod sections_workspace;
mod state;
pub mod theme;

use std::cell::Cell;
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{
    RevealOptions, ScrollAlignment,
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    element::ImageSrc,
    geometry::{Point, Points},
    keymap::{OverFocused, When},
    prelude::*,
};
use vibex_nsh_ui::HoverHighlightState;

pub use bridge::{
    AboutSettingsSnapshot, AboutUpdatePhase, ArchivedFolderItem, ArchivedGroupItem,
    ArchivedPreviewRole, ArchivedPreviewTurn, ArchivedProjectOption, ArchivedSelectionKey,
    ArchivedSessionItem, ArchivedSessionPreviewSnapshot, ArchivedSnapshot, ArchivedSortOrder,
    ArchivedTypeFilter, BrowserProfileSourceItem, BrowserProfileSourcesSnapshot,
    BrowserSettingsSnapshot, ComputerCapabilityRow, ComputerReadinessKind,
    ComputerSettingsSnapshot, ConnectionRowSnapshot, ConnectionRowStatus, ConnectionTransport,
    ConnectionsProbeSnapshot, ConnectionsSnapshot, HelperAiAgentItem, HelperAiCatalogSnapshot,
    HelperAiGatewayModelItem, HelperAiProviderItem, HelperAiTestSnapshot, ImChannelRow,
    ImChannelsSnapshot, ImPairedIdentityRow, ImRecentSessionOption, ImReplyLanguage,
    ImSessionBindingRow, LayoutSettingsSnapshot, LocalClientsStatusSnapshot, NAV_GROUPS,
    OperatorAccessSnapshot, OperatorApprovalDefault, OperatorAuditRow, OperatorIssuedSecretBanner,
    OperatorListenerState, OperatorPrincipalRow, PairedPhoneDeviceRow, PendingSshSetupItem,
    PhoneDeviceTone, PhoneDevicesSnapshot, PhoneDevicesStatus, PluginImChannelOption,
    ProvisioningPhase, RightWorkbenchToolRowSnapshot, SettingsBridge, SettingsCommand,
    SettingsInstanceOption, SettingsInstanceSwitcherSnapshot, SettingsLocale, SettingsSection,
    SettingsSnapshot, SettingsUiAppearance, ShortcutCategory, ShortcutRowSnapshot,
    ShortcutsSnapshot, SpeechDownloadSnapshot, SpeechModelRowSnapshot, SpeechRuntimeMetaSnapshot,
    SshDiscoveredHost, SshLogSnapshot, SshProvisioningDialogSnapshot, StorageUsageBreakdown,
    StorageUsageSnapshot, ThemePaletteCardSnapshot, ThemeSwatchColors, ThemeVariantSnapshot,
    WslProvisioningDialogSnapshot,
};
pub use search::{
    SETTINGS_SEARCH_MAX_RESULTS, SettingsSearchCandidate, SettingsSearchVisibility,
    search_candidates_for_query, search_candidates_for_query_with_visibility, section_for_query,
    section_for_query_with_visibility, settings_search_candidates,
    settings_search_candidates_with_visibility, wrap_search_selection,
};
pub use theme::{SettingsTheme, SettingsThemePalette, ThemeRgba};

use crate::controls::{anchored_menu_overlay, begin_page_render, ghost_btn, icon_btn};
use crate::state::{ActiveSettingsModal, OperatorListenerDraft, SettingsUiSignals};
use crate::theme::{mix_hsla, with_alpha};

const INSTANCE_SWITCHER_DROPDOWN_ID: &str = "settings-header-instance-switcher";

const SETTINGS_HEADER_HEIGHT: f32 = 46.0;
const SETTINGS_NAVIGATION_WIDTH: f32 = 236.0;
const SETTINGS_NAVIGATION_SEARCH_HEIGHT: f32 = 32.0;
const SETTINGS_NAVIGATION_ROW_HEIGHT: f32 = 30.0;
const SETTINGS_NAVIGATION_SECTION_GAP: f32 = 2.0;
const SETTINGS_NAVIGATION_GROUP_GAP: f32 = 14.0;

fn section_index(section: SettingsSection) -> usize {
    SettingsSection::ALL
        .iter()
        .position(|s| *s == section)
        .unwrap_or(0)
}

fn page_enter_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(210.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [6.0, 0.0])
}

fn section_icon(section: SettingsSection) -> ImageSrc {
    match section {
        SettingsSection::General => icons::settings_2(),
        SettingsSection::Appearance => icons::palette(),
        SettingsSection::Layout => icons::panel_left(),
        SettingsSection::Shortcuts => icons::keyboard(),
        SettingsSection::Workbench => icons::layout_dashboard(),
        SettingsSection::Session => icons::bot(),
        SettingsSection::Archived => icons::archive(),
        SettingsSection::HelperAi => icons::sparkles(),
        SettingsSection::Bot => icons::bot(),
        SettingsSection::RepoHub => icons::git_branch(),
        SettingsSection::Terminal => icons::square_terminal(),
        SettingsSection::Browser => icons::globe(),
        SettingsSection::Computer => icons::monitor(),
        SettingsSection::Phone => icons::smartphone(),
        SettingsSection::Speech => icons::mic(),
        SettingsSection::ComputeWorkers => icons::layers(),
        SettingsSection::Connections => icons::network(),
        SettingsSection::OperatorAccess => icons::key_round(),
        SettingsSection::Channels => icons::message_circle(),
        SettingsSection::Data => icons::hard_drive(),
        SettingsSection::Developer => icons::cpu(),
        SettingsSection::About => icons::info(),
    }
}

fn use_bridge_snapshot() -> (Arc<SettingsBridge>, Signal<Arc<SettingsSnapshot>>) {
    vibex_nsh_ui::use_bridge_snapshot()
}

fn section_visible(section: SettingsSection, visibility: SettingsSearchVisibility) -> bool {
    match section {
        SettingsSection::Channels => visibility.im_channels,
        _ => true,
    }
}

fn effective_section_for(snap: &SettingsSnapshot) -> SettingsSection {
    if snap.active_section == SettingsSection::Channels && !snap.developer.im_channels_beta {
        SettingsSection::General
    } else {
        snap.active_section
    }
}

#[allow(clippy::too_many_arguments)]
fn preview_search_selection(
    query: &str,
    index: usize,
    loc: SettingsLocale,
    search_visibility: SettingsSearchVisibility,
    active_section_sig: Signal<SettingsSection>,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
) {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        signals.search_selected_index.set(0);
        signals.highlighted_title.set(None);
        return;
    }

    let candidates = search_candidates_for_query_with_visibility(trimmed, loc, search_visibility);
    if let Some(chosen) = candidates
        .get(index.min(candidates.len().saturating_sub(1)))
        .copied()
    {
        let clamped = index.min(candidates.len().saturating_sub(1));
        signals.search_selected_index.set(clamped);
        signals
            .highlighted_title
            .set(Some(chosen.title.to_string()));
        signals.bump_highlight_reveal();
        if active_section_sig.get_untracked() != chosen.section {
            active_section_sig.set(chosen.section);
        }
        bridge.send(SettingsCommand::SelectSection(chosen.section));
    } else {
        signals.search_selected_index.set(0);
        signals.highlighted_title.set(None);
        if let Some(section) = section_for_query_with_visibility(trimmed, loc, search_visibility) {
            if active_section_sig.get_untracked() != section {
                active_section_sig.set(section);
            }
            bridge.send(SettingsCommand::SelectSection(section));
        }
    }
}

/// Root NSH component mounted inside the desktop Settings dialog via
/// `nsh_platform_gpui::AppView`.
#[component]
pub fn SettingsRoot() -> impl IntoElement {
    let (bridge, snap_sig) = use_bridge_snapshot();
    let initial = snap_sig.get_untracked();

    let signals = SettingsUiSignals::new();
    let initial_proxy_url = initial.network_proxy.proxy_url.clone().unwrap_or_default();
    signals.proxy_url_draft.set(initial_proxy_url.clone());
    signals
        .proxy_bypass_draft
        .set(initial.network_proxy.bypass.clone());
    signals
        .browser_start_url_draft
        .set(initial.browser.start_page_url.clone());
    signals
        .browser_search_url_draft
        .set(initial.browser.search_engine_url.clone());
    signals
        .speech_local_url_draft
        .set(initial.speech.local_base_url.clone());
    signals
        .speech_provider_model_draft
        .set(initial.speech.provider_model.clone());

    let root_width = signal(960.0_f32);
    let wide_layout_sig = signal(true);

    let initial_theme_key = (initial.dark_mode, initial.theme_palette);
    let theme_key_sig = signal(initial_theme_key);
    let theme_sig = signal(SettingsTheme::from_snapshot(
        initial.dark_mode,
        initial.theme_palette,
    ));
    let locale_sig = signal(initial.locale);
    let search_visibility_sig =
        signal(SettingsSearchVisibility::from_developer(&initial.developer));
    let active_section_sig = signal(effective_section_for(&initial));
    let last_snap_section = signal(effective_section_for(&initial));
    let can_undo_sig = signal(initial.can_undo);
    let instance_switcher_sig = signal(initial.instance_switcher.clone());
    let ui_font_sig = signal(
        initial
            .ui_appearance
            .ui_font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(str::to_string),
    );

    let page_motion = motion();
    let page_scroll_ref = element_ref();
    let last_animated_section = signal(effective_section_for(&initial));
    let suppress_page_motion_for_reopen = signal(false);
    let last_consumed_reveal_seq = signal(0_u64);

    let last_open_seq = signal(initial.open_seq);
    let last_focus_search_seq = signal(initial.focus_search_seq);
    let last_scroll_seq = signal(0_u64);
    let last_import_close_seq = signal(initial.browser_meta.import_close_seq);
    let last_shortcut_close_seq = signal(initial.shortcuts.modal_close_seq);
    let last_wsl_close_seq = signal(initial.connections.wsl_dialog_close_seq);
    let last_pair_close_seq = signal(initial.connections.pairing_dialog_close_seq);
    let last_op_config_sync_seq = signal(initial.operator_access.config_sync_seq);
    let last_op_token_close_seq = signal(initial.operator_access.token_form_close_seq);
    let last_im_create_close_seq = signal(initial.im_channels.create_close_seq);
    let last_proxy_url = signal(initial_proxy_url);
    let last_proxy_bypass = signal(initial.network_proxy.bypass.clone());
    let last_browser_start = signal(initial.browser.start_page_url.clone());
    let last_browser_search = signal(initial.browser.search_engine_url.clone());
    let last_speech_local_url = signal(initial.speech.local_base_url.clone());
    let last_speech_provider_model = signal(initial.speech.provider_model.clone());

    // Keep lightweight shell signals, sequences, and drafts synchronized
    // without tearing down the persistent sidebar or search input.
    {
        effect(move || {
            let snap = snap_sig.get();
            let mut reopened = false;

            if snap.open_seq != last_open_seq.get_untracked() {
                reopened = true;
                last_open_seq.set(snap.open_seq);
                signals.search_query.set(String::new());
                signals.search_selected_index.set(0);
                signals.search_focused.set(false);
                signals.search_input_ref.blur();
                signals.highlighted_title.set(None);
                signals.close_popovers();
                signals.active_modal.set(None);
                signals.op_create_open.set(false);
                signals.op_form_error.set(None);
                signals.op_confirm.set(None);
                signals
                    .op_listener_draft
                    .set(OperatorListenerDraft::default());
                signals.op_listener_error.set(None);
                signals.im_create_open.set(false);
                signals.im_create_error.set(None);
                signals.nightly_confirm_open.set(false);
            }

            if snap.focus_search_seq != last_focus_search_seq.get_untracked() {
                last_focus_search_seq.set(snap.focus_search_seq);
                signals.search_input_ref.focus();
            }

            if let Some((seq, target)) = &snap.scroll_to_target
                && *seq != last_scroll_seq.get_untracked()
            {
                last_scroll_seq.set(*seq);
                signals.highlighted_title.set(Some(target.clone()));
                signals.bump_highlight_reveal();
            }

            if snap.browser_meta.import_close_seq != last_import_close_seq.get_untracked() {
                last_import_close_seq.set(snap.browser_meta.import_close_seq);
                if matches!(
                    signals.active_modal.get_untracked(),
                    Some(ActiveSettingsModal::BrowserProfileImport)
                ) {
                    signals.active_modal.set(None);
                }
            }

            if snap.shortcuts.modal_close_seq != last_shortcut_close_seq.get_untracked() {
                last_shortcut_close_seq.set(snap.shortcuts.modal_close_seq);
                if matches!(
                    signals.active_modal.get_untracked(),
                    Some(ActiveSettingsModal::EditShortcut { .. })
                ) {
                    signals.active_modal.set(None);
                }
            }

            if snap.connections.wsl_dialog_close_seq != last_wsl_close_seq.get_untracked() {
                last_wsl_close_seq.set(snap.connections.wsl_dialog_close_seq);
                if matches!(
                    signals.active_modal.get_untracked(),
                    Some(ActiveSettingsModal::ConnectionsAddWsl)
                ) {
                    signals.active_modal.set(None);
                }
            }

            if snap.connections.pairing_dialog_close_seq != last_pair_close_seq.get_untracked() {
                last_pair_close_seq.set(snap.connections.pairing_dialog_close_seq);
                if matches!(
                    signals.active_modal.get_untracked(),
                    Some(ActiveSettingsModal::ConnectionsPairLink)
                ) {
                    signals.active_modal.set(None);
                }
            }

            let op_sync_changed =
                snap.operator_access.config_sync_seq != last_op_config_sync_seq.get_untracked();
            if op_sync_changed
                || (!signals.op_listener_draft.get_untracked().initialized
                    && snap.operator_access.has_backend)
            {
                last_op_config_sync_seq.set(snap.operator_access.config_sync_seq);
                let prev_expanded = signals.op_listener_draft.get_untracked().advanced_expanded;
                let op = &snap.operator_access;
                signals.op_listener_draft.set(OperatorListenerDraft {
                    initialized: true,
                    enabled: op.enabled,
                    bind_address: op.bind_address.clone(),
                    port_str: op.port.to_string(),
                    public_mode: op.public_mode,
                    allowed_hosts_csv: op.allowed_hosts_csv.clone(),
                    allowed_origins_csv: op.allowed_origins_csv.clone(),
                    default_rate_limit_str: op.default_rate_limit_per_minute.to_string(),
                    advanced_expanded: prev_expanded,
                });
                signals.op_listener_error.set(None);
            }

            if snap.operator_access.token_form_close_seq != last_op_token_close_seq.get_untracked()
            {
                last_op_token_close_seq.set(snap.operator_access.token_form_close_seq);
                signals.op_create_open.set(false);
                signals.op_form_error.set(None);
            }

            if snap.im_channels.create_close_seq != last_im_create_close_seq.get_untracked() {
                last_im_create_close_seq.set(snap.im_channels.create_close_seq);
                signals.im_create_open.set(false);
                signals.im_create_error.set(None);
                signals.im_name_draft.set(String::new());
                signals.im_token_draft.set(String::new());
                signals.im_chat_id_draft.set(String::new());
                signals.im_topic_mode_draft.set(false);
                if let Some(cid) = &snap.im_channels.last_created_channel_id {
                    signals.im_selected_channel_id.set(Some(cid.clone()));
                }
            }

            let snap_proxy_url = snap.network_proxy.proxy_url.clone().unwrap_or_default();
            if snap_proxy_url != last_proxy_url.get_untracked() {
                last_proxy_url.set(snap_proxy_url.clone());
                signals.proxy_url_draft.set(snap_proxy_url);
            }
            if snap.network_proxy.bypass != last_proxy_bypass.get_untracked() {
                last_proxy_bypass.set(snap.network_proxy.bypass.clone());
                signals
                    .proxy_bypass_draft
                    .set(snap.network_proxy.bypass.clone());
            }
            if snap.browser.start_page_url != last_browser_start.get_untracked() {
                last_browser_start.set(snap.browser.start_page_url.clone());
                signals
                    .browser_start_url_draft
                    .set(snap.browser.start_page_url.clone());
            }
            if snap.browser.search_engine_url != last_browser_search.get_untracked() {
                last_browser_search.set(snap.browser.search_engine_url.clone());
                signals
                    .browser_search_url_draft
                    .set(snap.browser.search_engine_url.clone());
            }
            if snap.speech.local_base_url != last_speech_local_url.get_untracked() {
                last_speech_local_url.set(snap.speech.local_base_url.clone());
                signals
                    .speech_local_url_draft
                    .set(snap.speech.local_base_url.clone());
            }
            if snap.speech.provider_model != last_speech_provider_model.get_untracked() {
                last_speech_provider_model.set(snap.speech.provider_model.clone());
                signals
                    .speech_provider_model_draft
                    .set(snap.speech.provider_model.clone());
            }

            let next_theme_key = (snap.dark_mode, snap.theme_palette);
            if next_theme_key != theme_key_sig.get_untracked() {
                theme_key_sig.set(next_theme_key);
                theme_sig.set(SettingsTheme::from_snapshot(
                    snap.dark_mode,
                    snap.theme_palette,
                ));
            }
            if snap.locale != locale_sig.get_untracked() {
                locale_sig.set(snap.locale);
                signals.highlighted_title.set(None);
                signals.custom_shell_error.set(None);
                signals.op_form_error.set(None);
                signals.op_listener_error.set(None);
                signals.im_create_error.set(None);
            }
            let next_visibility = SettingsSearchVisibility::from_developer(&snap.developer);
            if next_visibility != search_visibility_sig.get_untracked() {
                search_visibility_sig.set(next_visibility);
            }
            if snap.can_undo != can_undo_sig.get_untracked() {
                can_undo_sig.set(snap.can_undo);
            }
            if snap.instance_switcher != instance_switcher_sig.get_untracked() {
                instance_switcher_sig.set(snap.instance_switcher.clone());
            }
            let next_font = snap
                .ui_appearance
                .ui_font_family
                .as_deref()
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_string);
            if next_font != ui_font_sig.get_untracked() {
                ui_font_sig.set(next_font);
            }

            let next_section = effective_section_for(&snap);
            if reopened || next_section != last_snap_section.get_untracked() {
                last_snap_section.set(next_section);
                if reopened {
                    suppress_page_motion_for_reopen.set(true);
                    if next_section == active_section_sig.get_untracked() {
                        let reveal_pending = signals.highlight_reveal_seq.get_untracked()
                            != last_consumed_reveal_seq.get_untracked();
                        if !reveal_pending {
                            page_scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
                        }
                        suppress_page_motion_for_reopen.set(false);
                    }
                }
                if next_section != active_section_sig.get_untracked() {
                    active_section_sig.set(next_section);
                }
            }
        });

        effect(move || {
            let next_section = active_section_sig.get();
            if next_section != last_animated_section.get_untracked() {
                last_animated_section.set(next_section);
                let reveal_pending = signals.highlight_reveal_seq.get_untracked()
                    != last_consumed_reveal_seq.get_untracked();
                if !reveal_pending {
                    page_scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
                }
                if suppress_page_motion_for_reopen.get_untracked() {
                    suppress_page_motion_for_reopen.set(false);
                } else {
                    page_motion.play(page_enter_motion_spec());
                }
            }
        });
    }

    let snapshot_modal_key_sig =
        signal(modals::active_snapshot_modal_key(&snap_sig.get_untracked()));
    let has_snapshot_modal_sig = signal(snapshot_modal_key_sig.get_untracked().is_some());
    let archived_preview_sig = signal(snap_sig.get_untracked().archived.preview.clone());
    effect(move || {
        let snap = snap_sig.get();
        if snap.archived.preview != archived_preview_sig.get_untracked() {
            archived_preview_sig.set(snap.archived.preview.clone());
        }
        let next_key = modals::active_snapshot_modal_key(&snap);
        let next_has = next_key.is_some();
        if next_key != snapshot_modal_key_sig.get_untracked() {
            match &next_key {
                Some(modals::SnapshotModalKey::SshProgress(_)) => {
                    if matches!(
                        signals.active_modal.get_untracked(),
                        Some(ActiveSettingsModal::ConnectionsAddSsh)
                    ) {
                        signals.active_modal.set(None);
                    }
                }
                Some(modals::SnapshotModalKey::WslProgress(_)) => {
                    if matches!(
                        signals.active_modal.get_untracked(),
                        Some(ActiveSettingsModal::ConnectionsAddWsl)
                    ) {
                        signals.active_modal.set(None);
                    }
                }
                _ => {}
            }
            snapshot_modal_key_sig.set(next_key);
        }
        if next_has != has_snapshot_modal_sig.get_untracked() {
            has_snapshot_modal_sig.set(next_has);
        }
    });

    let b_shell = bridge.clone();
    let page_motion_shell = page_motion;
    let page_scroll_shell = page_scroll_ref;
    let shell_view = dynamic(move || {
        let wide_layout = wide_layout_sig.get();
        let theme = theme_sig.get();
        let loc = locale_sig.get();
        let search_visibility = search_visibility_sig.get();
        let ui_font = ui_font_sig.get();

        let search_box = render_search_bar(
            active_section_sig,
            has_snapshot_modal_sig,
            loc,
            search_visibility,
            signals,
            &b_shell,
            theme,
        );

        // Top content header bar (46px, breadcrumb: Settings > <Section> [Instance v], borderless tonal)
        let b_header = b_shell.clone();
        let b_switcher = b_shell.clone();
        let switcher_ref = element_ref();
        let header_instance_switcher = dynamic(move || {
            let sw = instance_switcher_sig.get();
            if sw.options.len() <= 1 {
                return view().size(px(0.0)).into_element();
            }
            let is_local = sw.active_is_local;
            let is_connecting = sw.active_is_connecting;
            let rest_bg = if is_local {
                theme.surface_subtle
            } else {
                theme.tinted_surface(theme.primary)
            };
            let open_bg = if is_local {
                theme.surface_active
            } else {
                mix_hsla(rest_bg, theme.primary, if theme.dark { 0.14 } else { 0.10 })
            };
            let hover_bg = if is_local {
                mix_hsla(rest_bg, theme.fg, if theme.dark { 0.08 } else { 0.05 })
            } else {
                mix_hsla(rest_bg, theme.primary, if theme.dark { 0.09 } else { 0.06 })
            };
            let pill_fg = if is_local { theme.fg } else { theme.primary };
            let icon_fg = if is_local {
                theme.fg_muted
            } else {
                theme.primary
            };

            let trigger_open = signals.open_dropdown;
            let trigger_search = signals.dropdown_search;
            let mut trigger = button()
                .element_ref(&switcher_ref)
                .on_press(move || {
                    if trigger_open.get_untracked().as_deref()
                        == Some(INSTANCE_SWITCHER_DROPDOWN_ID)
                    {
                        trigger_open.set(None);
                        trigger_search.set(String::new());
                    } else {
                        signals.close_popovers();
                        trigger_open.set(Some(INSTANCE_SWITCHER_DROPDOWN_ID.to_string()));
                    }
                })
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(7.5))
                .bg(move || {
                    if trigger_open.get().as_deref() == Some(INSTANCE_SWITCHER_DROPDOWN_ID) {
                        open_bg
                    } else {
                        rest_bg
                    }
                })
                .flex_row()
                .items_center()
                .gap(px(5.5))
                .flex_shrink_0()
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(open_bg))
                .child(
                    svg(if is_local {
                        icons::monitor()
                    } else {
                        icons::server()
                    })
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(icon_fg),
                )
                .child(
                    text(sw.active_label.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pill_fg)
                        .max_w(px(160.0))
                        .truncate(),
                );
            if is_connecting {
                trigger = trigger.child(
                    view()
                        .size(px(6.0))
                        .rounded(px(999.0))
                        .flex_shrink_0()
                        .bg(theme.warning),
                );
            }
            trigger = trigger.child(dynamic(move || {
                svg(
                    if trigger_open.get().as_deref() == Some(INSTANCE_SWITCHER_DROPDOWN_ID) {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    },
                )
                .size(px(11.0))
                .flex_shrink_0()
                .text_color(with_alpha(pill_fg, 0.75))
                .into_element()
            }));

            let b_menu = b_switcher.clone();
            let popover_layer = dynamic(move || {
                if signals.open_dropdown.get().as_deref() != Some(INSTANCE_SWITCHER_DROPDOWN_ID) {
                    return view().size(px(0.0)).into_element();
                }
                let sw_menu = instance_switcher_sig.get();
                let mut menu_body = view()
                    .w_full()
                    .min_w(px(184.0))
                    .max_w(px(260.0))
                    .flex_col()
                    .gap(px(2.0));

                for opt in &sw_menu.options {
                    let selected = opt.runtime_id == sw_menu.active_runtime_id;
                    let opt_id = opt.runtime_id.clone();
                    let b_item = b_menu.clone();
                    let row_bg: Hsla = if selected {
                        theme.surface_subtle
                    } else {
                        rgba(0x00000000).into()
                    };
                    let row_hover = theme.surface_hover;
                    let check_color = if opt.is_local {
                        theme.fg
                    } else {
                        theme.primary
                    };
                    let label_color = if opt.is_online || opt.is_local || opt.is_connecting {
                        theme.fg
                    } else {
                        theme.fg_muted
                    };

                    let mut check_slot = view()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center();
                    if selected {
                        check_slot = check_slot
                            .child(svg(icons::check()).size(px(13.0)).text_color(check_color));
                    }

                    let mut item = button()
                        .on_press(move || {
                            signals.open_dropdown.set(None);
                            signals.dropdown_search.set(String::new());
                            b_item.send(SettingsCommand::SwitchRuntimeInstance(opt_id.clone()));
                        })
                        .w_full()
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(row_bg)
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .transition_colors()
                        .duration(100.0)
                        .ease_out()
                        .hover(move |s| s.bg(row_hover))
                        .child(check_slot)
                        .child(
                            text(opt.label.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(label_color)
                                .truncate(),
                        );

                    if opt.is_connecting {
                        item = item.child(
                            text(loc.tr("Connecting", "连接中", "連線中"))
                                .text_size(px(11.0))
                                .text_color(theme.warning)
                                .flex_shrink_0(),
                        );
                    } else if !opt.is_local && !opt.is_online {
                        item = item.child(
                            text(loc.tr("Offline", "离线", "離線"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .flex_shrink_0(),
                        );
                    } else if opt.is_local
                        && !matches!(
                            opt.label.trim().to_ascii_lowercase().as_str(),
                            "local" | "this machine"
                        )
                        && !matches!(opt.label.trim(), "本机" | "本地" | "本機")
                    {
                        item = item.child(
                            text(loc.tr("Local", "本机", "本機"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .flex_shrink_0(),
                        );
                    }

                    menu_body = menu_body.child(item);
                }

                anchored_menu_overlay(
                    &switcher_ref,
                    196.0,
                    theme,
                    move || {
                        signals.open_dropdown.set(None);
                        signals.dropdown_search.set(String::new());
                    },
                    menu_body.into_element(),
                )
            });

            view()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .child(trigger)
                .child(popover_layer)
                .into_element()
        });

        let header_right = dynamic(move || {
            let can_undo = can_undo_sig.get();
            let b_undo = b_header.clone();
            let b_close = b_header.clone();
            let mut row = view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0();
            if can_undo {
                row = row.child(icon_btn(
                    icons::rotate_ccw(),
                    28.0,
                    14.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || b_undo.send(SettingsCommand::UndoChanges),
                ));
            }
            row = row.child(icon_btn(
                icons::x_mark(),
                28.0,
                14.0,
                theme.fg_muted,
                false,
                theme,
                move || b_close.send(SettingsCommand::CloseDialog),
            ));
            row.into_element()
        });

        let content_header = view()
            .w_full()
            .h(px(SETTINGS_HEADER_HEIGHT))
            .px(px(24.0))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .min_w(px(0.0))
                    .flex_1()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .min_w(px(0.0))
                            .child(
                                text(loc.tr("Settings", "设置", "設定"))
                                    .text_size(px(13.5))
                                    .text_color(theme.fg_muted)
                                    .flex_shrink_0(),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(with_alpha(theme.fg_muted, 0.65)),
                            )
                            .child(
                                text(move || active_section_sig.get().label(loc))
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            ),
                    )
                    .child(header_instance_switcher),
            )
            .child(header_right);

        // Main page body with smooth section-switch entrance transition
        let wide_channels_sig = computed(move || {
            let width = root_width.get();
            let page_width = (width
                - if wide_layout {
                    SETTINGS_NAVIGATION_WIDTH
                } else {
                    0.0
                })
            .max(320.0);
            page_width >= 560.0
        });
        let stacked_sig = computed(move || root_width.get() < 640.0);
        let b_page = b_shell.clone();
        let make_page_content = move || {
            let b_page = b_page.clone();
            dynamic(move || {
                let active_section = active_section_sig.get();
                match active_section {
                    SettingsSection::General => {
                        let reveal_seq = signals.highlight_reveal_seq.get_untracked();
                        let should_reveal = reveal_seq != last_consumed_reveal_seq.get_untracked();
                        if should_reveal {
                            last_consumed_reveal_seq.set(reveal_seq);
                        }
                        begin_page_render(section_index(active_section) as u32, should_reveal);
                        sections_general::render_general_page(
                            snap_sig,
                            stacked_sig,
                            loc,
                            signals,
                            theme,
                            b_page.clone(),
                        )
                    }
                    SettingsSection::Archived => {
                        let reveal_seq = signals.highlight_reveal_seq.get_untracked();
                        let should_reveal = reveal_seq != last_consumed_reveal_seq.get_untracked();
                        if should_reveal {
                            last_consumed_reveal_seq.set(reveal_seq);
                        }
                        begin_page_render(section_index(active_section) as u32, should_reveal);
                        sections_workspace::render_archived_page(
                            snap_sig,
                            stacked_sig,
                            loc,
                            signals,
                            theme,
                            b_page.clone(),
                        )
                    }
                    SettingsSection::Browser => {
                        let reveal_seq = signals.highlight_reveal_seq.get_untracked();
                        let should_reveal = reveal_seq != last_consumed_reveal_seq.get_untracked();
                        if should_reveal {
                            last_consumed_reveal_seq.set(reveal_seq);
                        }
                        begin_page_render(section_index(active_section) as u32, should_reveal);
                        sections_tools::render_browser_page(
                            snap_sig,
                            stacked_sig,
                            loc,
                            signals,
                            theme,
                            b_page.clone(),
                        )
                    }
                    SettingsSection::OperatorAccess => {
                        sections_connections::render_operator_access_section(
                            snap_sig,
                            loc,
                            signals,
                            &b_page,
                            theme,
                            last_consumed_reveal_seq,
                        )
                    }
                    SettingsSection::Channels => sections_connections::render_channels_section(
                        snap_sig,
                        loc,
                        signals,
                        &b_page,
                        theme,
                        wide_channels_sig,
                    ),
                    other => {
                        let b_inner = b_page.clone();
                        dynamic(move || {
                            let snap = snap_sig.get();
                            let width = root_width.get();
                            let stacked_rows = width < 640.0;
                            let page_width = (width
                                - if wide_layout {
                                    SETTINGS_NAVIGATION_WIDTH
                                } else {
                                    0.0
                                })
                            .max(320.0);

                            let reveal_seq = signals.highlight_reveal_seq.get();
                            let should_reveal =
                                reveal_seq != last_consumed_reveal_seq.get_untracked();
                            if should_reveal {
                                last_consumed_reveal_seq.set(reveal_seq);
                            }
                            begin_page_render(section_index(other) as u32, should_reveal);

                            match other {
                                SettingsSection::Appearance => {
                                    sections_general::render_appearance_page(
                                        &snap,
                                        page_width,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::Layout => sections_layout::render_layout_page(
                                    &snap,
                                    page_width,
                                    stacked_rows,
                                    signals,
                                    theme,
                                    b_inner.clone(),
                                ),
                                SettingsSection::Shortcuts => {
                                    sections_general::render_shortcuts_page(
                                        &snap,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::Workbench => {
                                    sections_general::render_workbench_page(
                                        &snap,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::Session => {
                                    sections_workspace::render_session_page(
                                        &snap,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::HelperAi => {
                                    sections_workspace::render_helper_ai_page(
                                        &snap,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::Bot => sections_workspace::render_bot_page(
                                    &snap,
                                    stacked_rows,
                                    signals,
                                    theme,
                                    b_inner.clone(),
                                ),
                                SettingsSection::RepoHub => {
                                    sections_workspace::render_repo_hub_page(
                                        &snap,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::Terminal => sections_tools::render_terminal_page(
                                    &snap,
                                    stacked_rows,
                                    signals,
                                    theme,
                                    b_inner.clone(),
                                ),
                                SettingsSection::Computer => sections_tools::render_computer_page(
                                    &snap,
                                    stacked_rows,
                                    signals,
                                    theme,
                                    b_inner.clone(),
                                ),
                                SettingsSection::Phone => sections_tools::render_phone_page(
                                    &snap,
                                    stacked_rows,
                                    signals,
                                    theme,
                                    b_inner.clone(),
                                ),
                                SettingsSection::Speech => sections_tools::render_speech_page(
                                    &snap,
                                    stacked_rows,
                                    signals,
                                    theme,
                                    b_inner.clone(),
                                ),
                                SettingsSection::ComputeWorkers => {
                                    sections_compute::render_compute_workers_page(
                                        &snap,
                                        stacked_rows,
                                        signals,
                                        theme,
                                        b_inner.clone(),
                                    )
                                }
                                SettingsSection::Connections => {
                                    sections_connections::render_connections_section(
                                        &snap, signals, &b_inner, theme,
                                    )
                                }
                                SettingsSection::Data => sections_system::render_data_section(
                                    &snap, signals, &b_inner, theme,
                                ),
                                SettingsSection::Developer => {
                                    sections_system::render_developer_section(
                                        &snap, signals, &b_inner, theme,
                                    )
                                }
                                SettingsSection::About => sections_system::render_about_section(
                                    &snap, signals, &b_inner, theme,
                                ),
                                SettingsSection::General
                                | SettingsSection::Archived
                                | SettingsSection::Browser
                                | SettingsSection::OperatorAccess
                                | SettingsSection::Channels => view().into_element(),
                            }
                        })
                        .into_element()
                    }
                }
            })
        };

        let viewport = view().w_full().flex_1().min_h(px(0.0)).overflow_hidden();

        let is_channels_sig =
            signal(active_section_sig.get_untracked() == SettingsSection::Channels);
        effect(move || {
            let next = active_section_sig.get() == SettingsSection::Channels;
            if next != is_channels_sig.get_untracked() {
                is_channels_sig.set(next);
            }
        });

        let pm_body = page_motion_shell;
        let ps_ref = page_scroll_shell;
        let main_body = viewport.child(dynamic(move || {
            if is_channels_sig.get() {
                view()
                    .size_full()
                    .bind_motion(&pm_body)
                    .child(make_page_content())
                    .into_element()
            } else {
                let inner = view()
                    .w_full()
                    .flex_col()
                    .items_center()
                    .px(px(if wide_layout { 26.0 } else { 16.0 }))
                    .pt(px(8.0))
                    .pb(px(36.0))
                    .bind_motion(&pm_body)
                    .child(view().w_full().max_w(px(820.0)).child(make_page_content()));
                let scroller = scroll().size_full().smooth_wheel(true).child(inner);
                scroller.element_ref(&ps_ref).into_element()
            }
        }));

        let mut shell = if wide_layout {
            let sidebar = render_wide_sidebar(
                active_section_sig,
                search_visibility,
                loc,
                search_box,
                signals,
                &b_shell,
                theme,
            );
            view()
                .size_full()
                .overflow_hidden()
                .flex_row()
                .child(sidebar)
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .overflow_hidden()
                        .flex_col()
                        .bg(theme.canvas_bg)
                        .child(content_header)
                        .child(main_body),
                )
        } else {
            let compact_nav = render_compact_nav(
                active_section_sig,
                search_visibility,
                loc,
                search_box,
                signals,
                &b_shell,
                theme,
            );
            view()
                .size_full()
                .overflow_hidden()
                .flex_col()
                .bg(theme.canvas_bg)
                .child(content_header)
                .child(compact_nav)
                .child(main_body)
        };

        if let Some(family) = ui_font {
            shell = shell.font_family(SharedString::from(family));
        }

        shell.into_element()
    });

    let b_modal = bridge.clone();
    let modal_layer = dynamic(move || {
        let snapshot_key = snapshot_modal_key_sig.get();
        let local_modal = signals.active_modal.get();
        if local_modal.is_none() && snapshot_key.is_none() {
            return view().size(px(0.0)).into_element();
        }
        let theme = theme_sig.get();
        let loc = locale_sig.get();
        modals::render_active_modal_live(
            snapshot_key,
            local_modal,
            snap_sig,
            archived_preview_sig,
            loc,
            signals,
            &b_modal,
            theme,
        )
        .unwrap_or_else(|| view().size(px(0.0)).into_element())
    });

    // Non-pressable focusable root wrapper: any pointer-down outside a text
    // input moves keyboard focus here and natively blurs focused fields
    // without intercepting Space/Return (since this wrapper has no on_press).
    view()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .focusable(true)
        .child(
            view()
                .relative()
                .size_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .bg(rgba(0x00000000))
                .on_layout(move |b: &Bounds<Points>| {
                    let w = b.size.width.0;
                    if w > 0.0 && (root_width.get_untracked() - w).abs() > 2.0 {
                        root_width.set(w);
                        let next_wide = w >= 768.0;
                        if next_wide != wide_layout_sig.get_untracked() {
                            wide_layout_sig.set(next_wide);
                        }
                    }
                })
                .on_press(move |_: &PressEvent| {
                    signals.close_popovers();
                })
                .child(shell_view)
                .child(modal_layer),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_wide_sidebar(
    active_section_sig: Signal<SettingsSection>,
    search_visibility: SettingsSearchVisibility,
    loc: SettingsLocale,
    search_box: AnyElement,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_body = bridge.clone();
    let search_active = signal(!signals.search_query.get_untracked().trim().is_empty());
    effect(move || {
        let active = !signals.search_query.get().trim().is_empty();
        if active != search_active.get_untracked() {
            search_active.set(active);
        }
    });

    let body = dynamic(move || {
        if search_active.get() {
            let b_res = b_body.clone();
            return scroll()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .smooth_wheel(true)
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .pb(px(12.0))
                        .child(dynamic(move || {
                            render_inline_search_results(
                                active_section_sig,
                                loc,
                                search_visibility,
                                signals,
                                &b_res,
                                theme,
                            )
                        })),
                )
                .into_element();
        }

        let hover_highlight =
            HoverHighlightState::with_initial_height(SETTINGS_NAVIGATION_ROW_HEIGHT);
        effect(move || {
            let active_key = active_section_sig.get() as u32;
            hover_highlight.set_suppressed(hover_highlight.hovered_row() == Some(active_key));
        });

        let mut nav_groups = view()
            .relative()
            .w_full()
            .flex_col()
            .gap(px(SETTINGS_NAVIGATION_GROUP_GAP))
            .px(px(12.0))
            .pb(px(14.0))
            .on_mouse_leave(move |_: &MouseEvent| {
                hover_highlight.leave();
            })
            .child(hover_highlight.indicator(12.0, 7.0, theme.surface_hover));

        for (group_idx, group) in NAV_GROUPS.iter().enumerate() {
            let visible_sections: Vec<SettingsSection> = group
                .sections
                .iter()
                .copied()
                .filter(|&s| section_visible(s, search_visibility))
                .collect();
            if visible_sections.is_empty() {
                continue;
            }

            let group_key = group_idx as u32;
            let mut group_col = view()
                .w_full()
                .flex_col()
                .gap(px(SETTINGS_NAVIGATION_SECTION_GAP))
                .on_layout(move |bounds: &Bounds<Points>| {
                    hover_highlight.record_group_layout(group_key, bounds);
                });
            if let Some((en, zh_cn, zh_tw)) = group.label {
                group_col = group_col.child(
                    view().px(px(10.0)).pb(px(4.0)).child(
                        text(loc.tr(en, zh_cn, zh_tw))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(with_alpha(theme.fg_muted, 0.72)),
                    ),
                );
            }

            for section in visible_sections {
                let b = b_body.clone();
                let icon_muted = with_alpha(theme.fg_muted, 0.85);
                let row_key = section as u32;

                group_col = group_col.child(
                    button()
                        .on_layout(move |bounds: &Bounds<Points>| {
                            hover_highlight.record_row_layout(row_key, Some(group_key), bounds);
                        })
                        .on_press(move || {
                            signals.close_popovers();
                            signals.highlighted_title.set(None);
                            if active_section_sig.get_untracked() != section {
                                active_section_sig.set(section);
                            }
                            hover_highlight.suppress_at(row_key);
                            b.send(SettingsCommand::SelectSection(section));
                        })
                        .on_mouse_enter(move |_: &MouseEvent| {
                            hover_highlight
                                .enter(row_key, active_section_sig.get_untracked() == section);
                        })
                        .w_full()
                        .h(px(SETTINGS_NAVIGATION_ROW_HEIGHT))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .bg(move || {
                            if active_section_sig.get() == section {
                                theme.surface_active
                            } else {
                                rgba(0x00000000).into()
                            }
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(section_icon(section))
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(move || {
                                    if active_section_sig.get() == section {
                                        theme.fg
                                    } else {
                                        icon_muted
                                    }
                                }),
                        )
                        .child(
                            text(section.label(loc))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    if active_section_sig.get() == section {
                                        theme.fg
                                    } else {
                                        theme.fg_muted
                                    }
                                })
                                .truncate(),
                        ),
                );
            }

            nav_groups = nav_groups.child(group_col);
        }

        scroll()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .smooth_wheel(true)
            .child(nav_groups)
            .into_element()
    });

    view()
        .w(px(SETTINGS_NAVIGATION_WIDTH))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .flex_col()
        .bg(theme.sidebar_bg)
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(12.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .child(search_box),
        )
        .child(body)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_compact_nav(
    active_section_sig: Signal<SettingsSection>,
    search_visibility: SettingsSearchVisibility,
    loc: SettingsLocale,
    search_box: AnyElement,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_body = bridge.clone();
    let body = dynamic(move || {
        if !signals.search_query.get().trim().is_empty() {
            return scroll()
                .w_full()
                .max_h(px(220.0))
                .smooth_wheel(true)
                .child(render_inline_search_results(
                    active_section_sig,
                    loc,
                    search_visibility,
                    signals,
                    &b_body,
                    theme,
                ))
                .into_element();
        }

        let active_section = active_section_sig.get();
        let mut pills = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(4.0));

        for section in SettingsSection::ALL {
            if !section_visible(section, search_visibility) {
                continue;
            }
            let active = section == active_section;
            let b = b_body.clone();
            pills = pills.child(ghost_btn(
                section.label(loc),
                Some(section_icon(section)),
                active,
                false,
                28.0,
                theme,
                move || {
                    signals.close_popovers();
                    signals.highlighted_title.set(None);
                    if active_section_sig.get_untracked() != section {
                        active_section_sig.set(section);
                    }
                    b.send(SettingsCommand::SelectSection(section));
                },
            ));
        }

        pills.into_element()
    });

    view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.sidebar_bg)
        .px(px(12.0))
        .py(px(8.0))
        .flex_col()
        .gap(px(8.0))
        .child(search_box)
        .child(body)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_search_bar(
    active_section_sig: Signal<SettingsSection>,
    has_snapshot_modal_sig: Signal<bool>,
    loc: SettingsLocale,
    search_visibility: SettingsSearchVisibility,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let search_hover = mix_hsla(
        theme.sidebar_bg,
        theme.fg,
        if theme.dark { 0.06 } else { 0.045 },
    );
    let search_active = mix_hsla(
        theme.sidebar_bg,
        theme.fg,
        if theme.dark { 0.10 } else { 0.075 },
    );
    let icon_focused = with_alpha(theme.fg, 0.85);
    let icon_idle = with_alpha(theme.fg_muted, 0.78);
    let search_hovered = signal(false);

    // Scoped keymap bindings active only while the search input is focused and
    // no modal is covering the dialog. NSH suppresses raw `on_key_down` while
    // editing text fields, so `on_key_with(..., OverFocused::Always)` is the
    // authoritative path for ArrowUp/ArrowDown/Enter/Escape search control.
    let key_scope_state = signal((
        signals.search_focused.get_untracked()
            && signals.active_modal.get_untracked().is_none()
            && !has_snapshot_modal_sig.get_untracked(),
        !signals.search_query.get_untracked().trim().is_empty(),
    ));
    effect(move || {
        let next = (
            signals.search_focused.get()
                && signals.active_modal.get().is_none()
                && !has_snapshot_modal_sig.get(),
            !signals.search_query.get().trim().is_empty(),
        );
        if next != key_scope_state.get_untracked() {
            key_scope_state.set(next);
        }
    });
    let b_keys = bridge.clone();
    let search_keybindings = dynamic(move || {
        let (focused, has_query) = key_scope_state.get();
        if focused && has_query {
            let b_down = b_keys.clone();
            on_key_with(
                "down",
                KeyOptions {
                    when: When::Always,
                    over_focused: OverFocused::Always,
                    repeat: true,
                    pass_through: false,
                    ..Default::default()
                },
                move |_| {
                    let cur_query = signals.search_query.get_untracked();
                    let results = search_candidates_for_query_with_visibility(
                        &cur_query,
                        loc,
                        search_visibility,
                    );
                    if !results.is_empty() {
                        let cur = signals.search_selected_index.get_untracked();
                        let next = wrap_search_selection(cur, 1, results.len());
                        preview_search_selection(
                            &cur_query,
                            next,
                            loc,
                            search_visibility,
                            active_section_sig,
                            signals,
                            &b_down,
                        );
                    }
                },
            );

            let b_up = b_keys.clone();
            on_key_with(
                "up",
                KeyOptions {
                    when: When::Always,
                    over_focused: OverFocused::Always,
                    repeat: true,
                    pass_through: false,
                    ..Default::default()
                },
                move |_| {
                    let cur_query = signals.search_query.get_untracked();
                    let results = search_candidates_for_query_with_visibility(
                        &cur_query,
                        loc,
                        search_visibility,
                    );
                    if !results.is_empty() {
                        let cur = signals.search_selected_index.get_untracked();
                        let next = wrap_search_selection(cur, -1, results.len());
                        preview_search_selection(
                            &cur_query,
                            next,
                            loc,
                            search_visibility,
                            active_section_sig,
                            signals,
                            &b_up,
                        );
                    }
                },
            );

            let b_enter = b_keys.clone();
            on_key_with(
                "enter",
                KeyOptions {
                    when: When::Always,
                    over_focused: OverFocused::Always,
                    repeat: false,
                    pass_through: false,
                    ..Default::default()
                },
                move |_| {
                    let cur_query = signals.search_query.get_untracked();
                    let results = search_candidates_for_query_with_visibility(
                        &cur_query,
                        loc,
                        search_visibility,
                    );
                    if !results.is_empty() {
                        let idx = signals
                            .search_selected_index
                            .get_untracked()
                            .min(results.len() - 1);
                        preview_search_selection(
                            &cur_query,
                            idx,
                            loc,
                            search_visibility,
                            active_section_sig,
                            signals,
                            &b_enter,
                        );
                    }
                },
            );
        }

        if focused {
            on_key_with(
                "escape",
                KeyOptions {
                    when: When::Always,
                    over_focused: OverFocused::Always,
                    repeat: false,
                    pass_through: false,
                    ..Default::default()
                },
                move |_| {
                    if !signals.search_query.get_untracked().is_empty() {
                        signals.search_query.set(String::new());
                        signals.search_selected_index.set(0);
                        signals.highlighted_title.set(None);
                    } else {
                        signals.search_input_ref.blur();
                    }
                },
            );
        }

        view()
            .absolute()
            .size(px(0.0))
            .pointer_events(PointerEvents::None)
            .into_element()
    });

    let b_change = bridge.clone();
    let inp = input()
        .element_ref(&signals.search_input_ref)
        .value(move || signals.search_query.get())
        .placeholder(loc.tr("Search settings", "搜索设置", "搜尋設定"))
        .placeholder_color(with_alpha(theme.fg_muted, 0.75))
        .caret_color(theme.primary)
        .text_size(px(12.5))
        .text_color(theme.fg)
        .flex_1()
        .on_focus(move || {
            signals.search_focused.set(true);
        })
        .on_blur(move || {
            signals.search_focused.set(false);
        })
        .on_change(move |v: &str| {
            signals.search_query.set(v.to_string());
            preview_search_selection(
                v,
                0,
                loc,
                search_visibility,
                active_section_sig,
                signals,
                &b_change,
            );
        });

    let clear_slot = dynamic(move || {
        if signals.search_query.get().is_empty() {
            return view()
                .absolute()
                .size(px(0.0))
                .pointer_events(PointerEvents::None)
                .into_element();
        }
        icon_btn(
            icons::x_mark(),
            20.0,
            12.0,
            theme.fg_muted,
            false,
            theme,
            move || {
                signals.search_query.set(String::new());
                signals.search_selected_index.set(0);
                signals.highlighted_title.set(None);
                signals.search_input_ref.focus();
            },
        )
    });

    view()
        .relative()
        .w_full()
        .h(px(SETTINGS_NAVIGATION_SEARCH_HEIGHT))
        .px(px(10.0))
        .rounded(px(7.0))
        .cursor(Cursor::Text)
        .bg(move || {
            if signals.search_focused.get() {
                search_active
            } else if search_hovered.get() {
                search_hover
            } else {
                theme.sidebar_bg
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            search_hovered.set(true);
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            search_hovered.set(false);
        })
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .on_press(move |_: &PressEvent| {
            signals.search_input_ref.focus();
        })
        .child(search_keybindings)
        .child(
            svg(icons::search())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(move || {
                    if signals.search_focused.get() {
                        icon_focused
                    } else {
                        icon_idle
                    }
                }),
        )
        .child(inp)
        .child(clear_slot)
        .into_element()
}

fn render_inline_search_results(
    active_section_sig: Signal<SettingsSection>,
    loc: SettingsLocale,
    search_visibility: SettingsSearchVisibility,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let query = signals.search_query.get();
    let results = search_candidates_for_query_with_visibility(&query, loc, search_visibility);
    let selected_idx = signals
        .search_selected_index
        .get()
        .min(results.len().saturating_sub(1));

    if results.is_empty() {
        return view()
            .w_full()
            .px(px(10.0))
            .py(px(12.0))
            .child(
                text(loc.tr(
                    "No matching settings",
                    "未找到匹配的设置项",
                    "找不到相符的設定項目",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element();
    }

    let hover_highlight = HoverHighlightState::new();
    let mut list = view()
        .relative()
        .w_full()
        .flex_col()
        .gap(px(2.0))
        .on_mouse_leave(move |_: &MouseEvent| hover_highlight.leave())
        .child(hover_highlight.indicator(0.0, 7.0, theme.surface_hover));
    let mut last_section: Option<SettingsSection> = None;

    for (idx, cand) in results.iter().enumerate() {
        if last_section != Some(cand.section) {
            let top_pad = if last_section.is_some() { 10.0 } else { 2.0 };
            last_section = Some(cand.section);
            list = list.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .pt(px(top_pad))
                    .pb(px(3.0))
                    .child(
                        text(cand.section.label(loc))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(with_alpha(theme.fg_muted, 0.72))
                            .truncate(),
                    ),
            );
        }

        let is_sel = idx == selected_idx;
        let bg = if is_sel {
            theme.surface_active
        } else {
            rgba(0x00000000).into()
        };
        let icon_color = if is_sel {
            theme.fg
        } else {
            with_alpha(theme.fg_muted, 0.82)
        };
        let title_color = if is_sel {
            theme.fg
        } else {
            with_alpha(theme.fg, 0.90)
        };
        let target_section = cand.section;
        let target_title = cand.title.to_string();
        let b = bridge.clone();

        let mut text_col = view()
            .flex_col()
            .items_start()
            .min_w(px(0.0))
            .flex_1()
            .gap(px(1.5))
            .child(
                text(cand.title)
                    .text_size(px(12.0))
                    .font_weight(if is_sel {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(title_color)
                    .truncate(),
            );
        if is_sel {
            text_col = text_col.child(
                text(cand.description)
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }

        let row_key = idx as u32;
        let row_ref = element_ref();
        let revealed = Cell::new(false);
        let row_btn = button()
            .element_ref(&row_ref)
            .on_layout(move |bounds: &Bounds<Points>| {
                hover_highlight.record_row_layout(row_key, None, bounds);
                if is_sel && !revealed.replace(true) {
                    row_ref.reveal(
                        RevealOptions::default()
                            .vertical(ScrollAlignment::Nearest)
                            .animated(!reduce_motion()),
                    );
                }
            })
            .on_mouse_enter(move |_: &MouseEvent| hover_highlight.enter(row_key, is_sel))
            .on_press(move || {
                signals.search_selected_index.set(idx);
                signals.highlighted_title.set(Some(target_title.clone()));
                signals.bump_highlight_reveal();
                if active_section_sig.get_untracked() != target_section {
                    active_section_sig.set(target_section);
                }
                b.send(SettingsCommand::SelectSection(target_section));
                signals.search_input_ref.focus();
            })
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(bg)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                svg(section_icon(cand.section))
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(icon_color),
            )
            .child(text_col);

        list = list.child(row_btn);
    }

    list.into_element()
}

// ===========================================================================
// Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_pushes_snapshots_and_emits_commands() {
        let initial = Arc::new(SettingsSnapshot::default());
        let (bridge, mut cmd_rx) = SettingsBridge::new(Arc::clone(&initial));
        let mut snap_rx = bridge.subscribe_snapshots();
        assert!(bridge.has_subscribers());
        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &initial));

        let mut next = (*bridge.latest_snapshot()).clone();
        next.revision = 42;
        next.active_section = SettingsSection::Appearance;
        let next = Arc::new(next);
        bridge.push_snapshot(Arc::clone(&next));

        let received = snap_rx.try_recv().expect("snapshot delivered");
        assert!(Arc::ptr_eq(&received, &next));
        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &next));
        assert_eq!(received.revision, 42);
        assert_eq!(received.active_section, SettingsSection::Appearance);

        bridge.send(SettingsCommand::SelectSection(SettingsSection::About));
        let cmd = cmd_rx.try_recv().expect("command delivered");
        assert_eq!(cmd, SettingsCommand::SelectSection(SettingsSection::About));
    }

    #[test]
    fn external_control_label_and_search_align_with_original() {
        assert_eq!(
            SettingsSection::OperatorAccess.label(SettingsLocale::En),
            "External control"
        );
        assert_eq!(
            SettingsSection::OperatorAccess.label(SettingsLocale::ZhCn),
            "外部控制"
        );
        assert_eq!(
            SettingsSection::OperatorAccess.label(SettingsLocale::ZhTw),
            "外部控制"
        );

        let zh_hits = search_candidates_for_query("外部控制", SettingsLocale::ZhCn, false);
        assert!(
            zh_hits
                .iter()
                .any(|c| c.section == SettingsSection::OperatorAccess && c.title == "外部控制"),
            "External control must be searchable by 外部控制"
        );
        let en_hits = search_candidates_for_query("external control", SettingsLocale::En, false);
        assert!(
            en_hits
                .iter()
                .any(|c| c.section == SettingsSection::OperatorAccess),
            "External control must be searchable by external control"
        );
    }

    #[test]
    fn search_respects_beta_im_channels_visibility_and_wraps_selection() {
        let hidden = search_candidates_for_query("telegram", SettingsLocale::En, false);
        assert!(
            hidden
                .iter()
                .all(|c| c.section != SettingsSection::Channels),
            "IM Channels must not surface in search when beta is disabled"
        );

        let visible = search_candidates_for_query("telegram", SettingsLocale::En, true);
        assert!(
            visible
                .iter()
                .any(|c| c.section == SettingsSection::Channels),
            "IM Channels should surface in search when beta is enabled"
        );

        // Bot and Repo Hub graduated from beta and always appear in search
        // even when IM Channels beta is off.
        let bot_default = search_candidates_for_query_with_visibility(
            "Bot inspector width",
            SettingsLocale::En,
            SettingsSearchVisibility::default(),
        );
        assert!(
            bot_default
                .iter()
                .any(|c| c.section == SettingsSection::Bot)
        );

        let repo_default = search_candidates_for_query_with_visibility(
            "仓库中心",
            SettingsLocale::ZhCn,
            SettingsSearchVisibility::default(),
        );
        assert!(
            repo_default
                .iter()
                .any(|c| c.section == SettingsSection::RepoHub)
        );

        // Workflows lives under Developer -> Experimental features and is
        // discoverable via Settings Search in both English and Chinese.
        let wf_en = search_candidates_for_query_with_visibility(
            "workflow",
            SettingsLocale::En,
            SettingsSearchVisibility::default(),
        );
        assert!(
            wf_en
                .iter()
                .any(|c| c.section == SettingsSection::Developer && c.title == "Workflows (Beta)"),
            "Workflows (Beta) should surface under Developer settings search"
        );
        let wf_zh = search_candidates_for_query_with_visibility(
            "工作流",
            SettingsLocale::ZhCn,
            SettingsSearchVisibility::default(),
        );
        assert!(
            wf_zh
                .iter()
                .any(|c| c.section == SettingsSection::Developer && c.title == "工作流（Beta）"),
            "Workflows (Beta) should surface under Developer settings search in Chinese"
        );

        assert_eq!(wrap_search_selection(0, -1, 5), 4);
        assert_eq!(wrap_search_selection(4, 1, 5), 0);
        assert_eq!(wrap_search_selection(0, 1, 0), 0);
    }

    #[test]
    fn all_sections_covered_by_nav_groups() {
        let mut count = 0;
        for group in NAV_GROUPS {
            count += group.sections.len();
        }
        assert_eq!(count, SettingsSection::ALL.len());
        assert_eq!(SettingsSection::ALL.len(), 22);
    }

    #[test]
    fn borderless_color_block_design_has_no_ui_borders() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let forbidden = [
            ".border(",
            ".border_1(",
            ".border_2(",
            ".border_t(",
            ".border_b(",
            ".border_l(",
            ".border_r(",
            ".border_color(",
        ];

        for entry in std::fs::read_dir(&src_dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            let content = std::fs::read_to_string(&path).expect("read rs file");
            for (line_idx, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("//") || trimmed.starts_with('"') {
                    continue;
                }
                for pat in forbidden {
                    assert!(
                        !line.contains(pat),
                        "Borderless color-block invariant violated: found `{pat}` in {}:{}",
                        path.display(),
                        line_idx + 1
                    );
                }
            }
        }
    }

    #[test]
    fn button_labels_do_not_use_ellipsis() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let btn_fns = [
            "primary_btn(",
            "secondary_btn(",
            "danger_btn(",
            "ghost_btn(",
        ];

        for entry in std::fs::read_dir(&src_dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            if path.file_name().and_then(|s| s.to_str()) == Some("lib.rs") {
                continue;
            }
            let content = std::fs::read_to_string(&path).expect("read rs file");
            let lines: Vec<&str> = content.lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                if !btn_fns.iter().any(|f| line.contains(f)) {
                    continue;
                }
                let window_end = (idx + 6).min(lines.len());
                let slice = lines[idx..window_end].join("\n");
                assert!(
                    !slice.contains('…') && !slice.contains("..."),
                    "Button label must not contain ellipsis near {}:{}",
                    path.display(),
                    idx + 1
                );
            }
        }
    }

    #[test]
    fn dropdown_and_overflow_menus_use_root_overlay() {
        let controls = include_str!("controls.rs");
        assert!(controls.contains("pub fn anchored_menu_overlay("));
        assert!(controls.contains("overlay()"));
        let anchored_body = controls
            .split_once("pub fn anchored_menu_overlay(")
            .and_then(|(_, tail)| tail.split_once("\n#[derive(Clone)]\npub struct DropdownOption"))
            .map(|(body, _)| body)
            .expect("anchored_menu_overlay should remain inspectable");
        assert!(
            anchored_body.contains(".inset_0()") && !anchored_body.contains(".anchor("),
            "Settings anchored menus must stay unanchored inside the Dialog surface rather than deferring behind Dialog at priority 1"
        );
        assert!(
            anchored_body.contains("watch_measure(")
                && !anchored_body.contains("anchor_ref.measure()"),
            "anchored_menu_overlay must resolve anchor and panel bounds via watch_measure rather than racing spawn+measure() before commit"
        );

        // Placement math: below & right-aligned when space fits, flip above near bottom edge.
        let (x_below, y_below) = controls::compute_anchored_menu_position(
            (600.0, 120.0, 190.0, 32.0),
            (960.0, 640.0),
            (220.0, 200.0),
            4.0,
            10.0,
        );
        assert_eq!(x_below, 570.0);
        assert_eq!(y_below, 156.0);

        let (x_above, y_above) = controls::compute_anchored_menu_position(
            (600.0, 560.0, 190.0, 32.0),
            (960.0, 640.0),
            (220.0, 200.0),
            4.0,
            10.0,
        );
        assert_eq!(x_above, 570.0);
        assert_eq!(y_above, 356.0);

        let connections = include_str!("sections_connections.rs");
        assert!(
            !connections.contains(".z_index(45)"),
            "Row overflow menus must use anchored_menu_overlay instead of inline absolute positioning"
        );
        assert!(
            !connections.contains("let open_menu_id = signals.conn_open_row_menu.get();"),
            "render_connections_section must read conn_open_row_menu inside a per-row dynamic, not at page level"
        );
        assert!(
            !connections.contains("let open_row_menu = signals.op_open_row_menu.get();"),
            "principals_list must read op_open_row_menu inside a per-row dynamic, not at list level"
        );
    }

    #[derive(Default)]
    struct TestTextEngine;

    impl nsh_core::TextEngine for TestTextEngine {
        type Prepared = usize;

        fn prepare(&self, text: &nsh_core::AttributedText) -> usize {
            text.text.chars().count()
        }

        fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
            let w = (chars as f32) * 8.0;
            match max_width.map(|m| m.0) {
                Some(max) if max > 0.0 && w > max => Size {
                    width: Points(max),
                    height: Points((w / max).ceil().max(1.0) * 16.0),
                },
                _ => Size {
                    width: Points(w),
                    height: Points(16.0),
                },
            }
        }

        fn layout(&self, _: &usize, _: Size<Points>) -> nsh_core::TextLayout {
            nsh_core::TextLayout(Arc::new(()))
        }
    }

    #[derive(Default)]
    struct HeadlessMountState {
        parents: std::collections::HashMap<nsh_core::NodeId, nsh_core::NodeId>,
        frames: std::collections::HashMap<nsh_core::NodeId, Bounds<Points>>,
        opacities: std::collections::HashMap<nsh_core::NodeId, f32>,
        texts: std::collections::HashMap<nsh_core::NodeId, String>,
        press_nodes: Vec<nsh_core::NodeId>,
    }

    impl HeadlessMountState {
        fn apply(&mut self, batch: Option<nsh_core::MountBatch>) {
            let Some(batch) = batch else { return };
            for item in batch.items {
                match item {
                    nsh_core::MountItem::Insert { parent, child, .. } => {
                        self.parents.insert(child, parent);
                    }
                    nsh_core::MountItem::Remove { id } => {
                        self.parents.remove(&id);
                    }
                    nsh_core::MountItem::Delete { id } => {
                        self.parents.remove(&id);
                        self.frames.remove(&id);
                        self.opacities.remove(&id);
                        self.texts.remove(&id);
                        self.press_nodes.retain(|&n| n != id);
                    }
                    nsh_core::MountItem::Frame { id, frame } => {
                        self.frames.insert(id, frame);
                    }
                    nsh_core::MountItem::ViewStyle { id, style } => {
                        self.opacities.insert(id, style.opacity);
                    }
                    nsh_core::MountItem::Text { id, text, .. } => {
                        self.texts.insert(id, text.text.clone());
                    }
                    nsh_core::MountItem::Events { id, events } => {
                        if events.contains(nsh_core::EventKind::Press) {
                            if !self.press_nodes.contains(&id) {
                                self.press_nodes.push(id);
                            }
                        } else {
                            self.press_nodes.retain(|&n| n != id);
                        }
                    }
                    _ => {}
                }
            }
        }

        fn find_text_node(&self, expected: &str) -> Option<nsh_core::NodeId> {
            self.texts
                .iter()
                .find_map(|(&id, text)| (text == expected).then_some(id))
        }

        /// Walks ancestors of `node` to find the floating menu panel (a direct
        /// child of the full-root overlay) and returns `(frame, opacity)`.
        fn ancestor_panel_frame_and_opacity(
            &self,
            mut node: nsh_core::NodeId,
            viewport: (f32, f32),
        ) -> Option<(Bounds<Points>, f32)> {
            while let Some(&parent) = self.parents.get(&node) {
                if let (Some(&frame), Some(&parent_frame)) =
                    (self.frames.get(&node), self.frames.get(&parent))
                {
                    let parent_is_full_overlay = (parent_frame.size.width.0 - viewport.0).abs()
                        < 1.0
                        && (parent_frame.size.height.0 - viewport.1).abs() < 1.0
                        && frame.size.width.0 < viewport.0 - 1.0;
                    if parent_is_full_overlay {
                        let opacity = self.opacities.get(&node).copied().unwrap_or(1.0);
                        return Some((frame, opacity));
                    }
                }
                node = parent;
            }
            None
        }
    }

    #[test]
    fn anchored_menu_overlay_positions_newly_created_anchor_in_same_render_pass() {
        #[component]
        fn SamePassAnchorHarness() -> impl IntoElement {
            let open = signal(false);
            let theme = SettingsTheme::for_mode(true);
            view().size_full().p(px(20.0)).child(dynamic(move || {
                let is_open = open.get();
                // Deliberately create a fresh ElementRef in the same render pass
                // as `anchored_menu_overlay` to guard against the pre-commit
                // `spawn + measure()` race.
                let anchor = element_ref();
                let trigger = view()
                    .element_ref(&anchor)
                    .ml(px(580.0))
                    .mt(px(100.0))
                    .w(px(28.0))
                    .h(px(28.0))
                    .on_press(move || open.set(true))
                    .child(text("More"));
                let mut container = view().flex_row().child(trigger);
                if is_open {
                    container = container.child(controls::anchored_menu_overlay(
                        &anchor,
                        184.0,
                        theme,
                        move || open.set(false),
                        view()
                            .w(px(184.0))
                            .h(px(96.0))
                            .child(text("Menu Action"))
                            .into_element(),
                    ));
                }
                container
            }))
        }

        let mut core = nsh_core::Core::new(
            TestTextEngine,
            Size {
                width: Points(960.0),
                height: Points(640.0),
            },
        );
        let root = nsh_core::element::Root::new::<SamePassAnchorHarness>(|| ());
        core.mount_root(&root);

        let mut mounted = HeadlessMountState::default();
        mounted.apply(core.commit());
        let trigger_btn = mounted
            .press_nodes
            .first()
            .copied()
            .expect("trigger button should mount with a Press listener");

        // Reproduce nsh-engine `Driver::turn()` ordering: dispatch press, then
        // `run_component_tasks()` BEFORE `commit()`.
        assert!(core.component_event(
            trigger_btn,
            nsh_core::EventKind::Press,
            &nsh_core::EventPayload::None,
        ));
        core.run_component_tasks();
        mounted.apply(core.commit());

        let action_node = mounted
            .find_text_node("Menu Action")
            .expect("overflow menu content should mount after pressing trigger");
        let (panel_frame, panel_opacity) = mounted
            .ancestor_panel_frame_and_opacity(action_node, (960.0, 640.0))
            .expect("menu panel should mount inside the full-viewport overlay");

        assert!(
            (panel_opacity - 1.0).abs() < 0.01,
            "menu panel must settle to visible opacity 1.0 on the opening commit, got {panel_opacity}"
        );
        assert!(
            panel_frame.origin.x.0 >= 0.0
                && panel_frame.origin.y.0 >= 0.0
                && panel_frame.origin.x.0 + panel_frame.size.width.0 <= 960.0
                && panel_frame.origin.y.0 + panel_frame.size.height.0 <= 640.0,
            "menu panel must be positioned on-screen rather than parked at -10000: {panel_frame:?}"
        );
        // Trigger is at x = 20 + 580 = 600, y = 20 + 100 = 120, size = 28x28;
        // panel right edge aligns with trigger right edge (628), top = 120 + 28 + 4 = 152.
        let expected_left = 628.0 - panel_frame.size.width.0;
        assert!(
            (panel_frame.origin.x.0 - expected_left).abs() <= 1.0,
            "expected right-aligned left {expected_left}, got {:?}",
            panel_frame.origin.x
        );
        assert!(
            (panel_frame.origin.y.0 - 152.0).abs() <= 1.0,
            "expected top 152.0 (4px below trigger), got {:?}",
            panel_frame.origin.y
        );
    }

    #[test]
    fn connections_and_operator_overflow_menus_open_visible_on_press() {
        use std::cell::RefCell;
        use std::sync::atomic::{AtomicUsize, Ordering};

        thread_local! {
            static CONN_TEST_CTX: RefCell<Option<(Arc<SettingsBridge>, Arc<AtomicUsize>)>> =
                const { RefCell::new(None) };
            static OP_TEST_CTX: RefCell<Option<Arc<SettingsBridge>>> =
                const { RefCell::new(None) };
        }

        // 1. Remote instances ("Configured connections") overflow menu
        #[component]
        fn ConnectionsOverflowHarness() -> impl IntoElement {
            let (bridge, outer_renders) = CONN_TEST_CTX
                .with(|slot| slot.borrow().clone())
                .expect("connections test context");
            let signals = SettingsUiSignals::new();
            let theme = SettingsTheme::for_mode(true);
            let snap_sig = signal(bridge.latest_snapshot());
            view().size_full().child(dynamic(move || {
                outer_renders.fetch_add(1, Ordering::SeqCst);
                let snap = snap_sig.get();
                sections_connections::render_connections_section(&snap, signals, &bridge, theme)
            }))
        }

        let mut conn_snap = SettingsSnapshot {
            locale: SettingsLocale::En,
            ..Default::default()
        };
        Arc::make_mut(&mut conn_snap.connections)
            .rows
            .push(ConnectionRowSnapshot {
                id: "ssh-txy".into(),
                name: "txy".into(),
                alias: "txy".into(),
                user: "ubuntu".into(),
                host: "43.167.162.82".into(),
                port: 22,
                version: Some("0.1.13".into()),
                status: ConnectionRowStatus::Connected,
                transport: ConnectionTransport::Ssh,
                wsl_provisioning: false,
                registered_runtime_id: Some("rt-txy".into()),
                ssh_operation: None,
                ssh_maintenance_busy: false,
                uses_adopted_home: false,
            });
        let (conn_bridge, _conn_rx) = SettingsBridge::new(Arc::new(conn_snap));
        let outer_renders = Arc::new(AtomicUsize::new(0));
        CONN_TEST_CTX.with(|slot| {
            *slot.borrow_mut() = Some((conn_bridge, outer_renders.clone()));
        });

        let mut conn_core = nsh_core::Core::new(
            TestTextEngine,
            Size {
                width: Points(960.0),
                height: Points(640.0),
            },
        );
        let conn_root = nsh_core::element::Root::new::<ConnectionsOverflowHarness>(|| ());
        conn_core.mount_root(&conn_root);
        let mut conn_state = HeadlessMountState::default();
        conn_state.apply(conn_core.commit());
        assert_eq!(outer_renders.load(Ordering::SeqCst), 1);

        // Press the row's overflow button (the last pressable button in the row).
        let more_btn = *conn_state
            .press_nodes
            .last()
            .expect("connections row should mount the overflow button");
        assert!(conn_core.component_event(
            more_btn,
            nsh_core::EventKind::Press,
            &nsh_core::EventPayload::None,
        ));
        conn_core.run_component_tasks();
        conn_state.apply(conn_core.commit());

        assert_eq!(
            outer_renders.load(Ordering::SeqCst),
            1,
            "opening a connection row overflow menu must not re-render the outer page dynamic"
        );
        let edit_ssh_node = conn_state
            .find_text_node("Edit SSH profile")
            .expect("pressing Remote instances overflow button must open the row menu");
        assert!(conn_state.find_text_node("Reconnect").is_some());
        assert!(conn_state.find_text_node("View server log").is_some());
        assert!(conn_state.find_text_node("Remove").is_some());
        let (conn_panel_frame, conn_panel_opacity) = conn_state
            .ancestor_panel_frame_and_opacity(edit_ssh_node, (960.0, 640.0))
            .expect("connections row menu must render inside the full-viewport overlay");
        assert!((conn_panel_opacity - 1.0).abs() < 0.01);
        assert!(
            conn_panel_frame.origin.x.0 >= 0.0
                && conn_panel_frame.origin.y.0 >= 0.0
                && conn_panel_frame.origin.x.0 + conn_panel_frame.size.width.0 <= 960.0
                && conn_panel_frame.origin.y.0 + conn_panel_frame.size.height.0 <= 640.0,
            "connections overflow menu must be visible within the viewport: {conn_panel_frame:?}"
        );

        // 2. Operator access ("Access tokens") overflow menu
        #[component]
        fn OperatorOverflowHarness() -> impl IntoElement {
            let bridge = OP_TEST_CTX
                .with(|slot| slot.borrow().clone())
                .expect("operator test context");
            let signals = SettingsUiSignals::new();
            let theme = SettingsTheme::for_mode(true);
            let snap_sig = signal(bridge.latest_snapshot());
            let reveal_seq = signal(0u64);
            view()
                .size_full()
                .child(sections_connections::render_operator_access_section(
                    snap_sig,
                    SettingsLocale::En,
                    signals,
                    &bridge,
                    theme,
                    reveal_seq,
                ))
        }

        let mut op_snap = SettingsSnapshot {
            locale: SettingsLocale::En,
            ..Default::default()
        };
        {
            let op = Arc::make_mut(&mut op_snap.operator_access);
            op.has_backend = true;
            op.principals.push(OperatorPrincipalRow {
                id: "tok-1".into(),
                name: "mcp-local".into(),
                scopes: vec!["sessions.read".into()],
                token_prefix: "vbx_1234".into(),
                created_at_ms: 1_700_000_000_000,
                expires_at_ms: None,
                last_used_at_ms: None,
                revoked: false,
                default_approval_policy: None,
                allowed_workspaces: Vec::new(),
                allowed_agents: Vec::new(),
                rate_limit_per_minute: None,
                revealed_secret: None,
                revealing: false,
            });
        }
        let (op_bridge, _op_rx) = SettingsBridge::new(Arc::new(op_snap));
        OP_TEST_CTX.with(|slot| {
            *slot.borrow_mut() = Some(op_bridge);
        });

        let mut op_core = nsh_core::Core::new(
            TestTextEngine,
            Size {
                width: Points(960.0),
                height: Points(640.0),
            },
        );
        let op_root = nsh_core::element::Root::new::<OperatorOverflowHarness>(|| ());
        op_core.mount_root(&op_root);
        let mut op_state = HeadlessMountState::default();
        op_state.apply(op_core.commit());
        assert!(
            op_state.find_text_node("mcp-local").is_some(),
            "operator token row should be rendered"
        );

        // Find the principal row's 26x26 overflow icon button (immediately following Copy/Show).
        let op_more_btn = op_state
            .press_nodes
            .iter()
            .copied()
            .find(|id| {
                op_state.frames.get(id).is_some_and(|f| {
                    (f.size.width.0 - 26.0).abs() < 0.5 && (f.size.height.0 - 26.0).abs() < 0.5
                })
            })
            .expect("operator token row should mount its 26x26 overflow icon button");
        assert!(op_core.component_event(
            op_more_btn,
            nsh_core::EventKind::Press,
            &nsh_core::EventPayload::None,
        ));
        op_core.run_component_tasks();
        op_state.apply(op_core.commit());

        let rotate_node = op_state
            .find_text_node("Rotate token")
            .expect("pressing Access token overflow button must open the token row menu");
        assert!(op_state.find_text_node("Edit").is_some());
        assert!(op_state.find_text_node("Revoke").is_some());
        assert!(op_state.find_text_node("Delete").is_some());
        let (op_panel_frame, op_panel_opacity) = op_state
            .ancestor_panel_frame_and_opacity(rotate_node, (960.0, 640.0))
            .expect("operator token row menu must render inside the full-viewport overlay");
        assert!((op_panel_opacity - 1.0).abs() < 0.01);
        assert!(
            op_panel_frame.origin.x.0 >= 0.0
                && op_panel_frame.origin.y.0 >= 0.0
                && op_panel_frame.origin.x.0 + op_panel_frame.size.width.0 <= 960.0
                && op_panel_frame.origin.y.0 + op_panel_frame.size.height.0 <= 640.0,
            "operator token overflow menu must be visible within the viewport: {op_panel_frame:?}"
        );
    }

    #[test]
    fn search_focus_keyboard_and_sidebar_interaction_contracts() {
        let root_src = include_str!("lib.rs");
        let prod_src = root_src
            .split_once("#[cfg(test)]")
            .map(|(head, _)| head)
            .unwrap_or(root_src);

        // Root has a non-pressable `.focusable(true)` wrapper so outside clicks
        // natively blur the search input without leaving a stale caret/highlight.
        assert!(prod_src.contains(".focusable(true)"));

        // Search keyboard navigation uses scoped `on_key_with` with
        // `OverFocused::Always` because NSH suppresses raw `on_key_down` while
        // an input is editing.
        assert!(prod_src.contains("on_key_with("));
        assert!(prod_src.contains("OverFocused::Always"));
        assert!(!prod_src.contains(".on_key_down("));

        // Active sidebar row paints a direct instant fill with no press-scale
        // ghosting, while a shared sliding hover highlight follows the pointer
        // across rows and steps aside over the active section.
        assert!(prod_src.contains("HoverHighlightState::with_initial_height("));
        assert!(prod_src.contains("HoverHighlightState::new()"));
        assert!(!prod_src.contains("active_pill"));
        assert!(!prod_src.contains(".active(|s| s.scale("));

        // Controls inside dynamic-rebuilt pages must not use `shared_element`
        // (which lifts z-index and computes window-space frames across component
        // hosts, causing thumbs to jump to the top-left corner and spring back).
        let controls_src = include_str!("controls.rs");
        assert!(!controls_src.contains(".shared_element("));
        assert!(!controls_src.contains(".shared_transition("));
    }

    #[test]
    fn archived_checkbox_contrast_row_expand_and_preview_modal_contracts() {
        // 1. Snapshot-driven modals (including archived session read-only preview)
        // must be detected by `modals::active_snapshot_modal_key`, stay keyed by
        // session id across loading->loaded updates so the modal shell never
        // remounts/flashes, and use a fixed-height preview viewport.
        let mut snap = SettingsSnapshot::default();
        assert_eq!(modals::active_snapshot_modal_key(&snap), None);

        let mut archived = (*snap.archived).clone();
        archived.preview = Some(ArchivedSessionPreviewSnapshot {
            session_id: "sess-1".into(),
            title: "Preview test".into(),
            badge: "codex".into(),
            meta_line: "vibex".into(),
            loading: true,
            loading_older: false,
            has_older: false,
            error: None,
            turns: Vec::new(),
        });
        snap.archived = Arc::new(archived);
        let loading_key = modals::active_snapshot_modal_key(&snap);
        assert_eq!(
            loading_key,
            Some(modals::SnapshotModalKey::ArchivedPreview("sess-1".into()))
        );

        let mut archived_loaded = (*snap.archived).clone();
        if let Some(preview) = archived_loaded.preview.as_mut() {
            preview.loading = false;
        }
        snap.archived = Arc::new(archived_loaded);
        assert_eq!(
            modals::active_snapshot_modal_key(&snap),
            loading_key,
            "transitioning archived preview from loading to loaded must keep the same modal key"
        );

        let root_src = include_str!("lib.rs");
        let prod_src = root_src
            .split_once("#[cfg(test)]")
            .map(|(head, _)| head)
            .unwrap_or(root_src);
        let modal_layer_src = prod_src
            .split_once("let modal_layer = dynamic(move || {")
            .and_then(|(_, tail)| tail.split_once("    });"))
            .map(|(body, _)| body)
            .expect("modal_layer should remain inspectable");
        assert!(
            modal_layer_src.contains("modals::render_active_modal_live("),
            "modal_layer must mount all modals via render_active_modal_live"
        );
        assert!(
            !modal_layer_src.contains("snap_sig.get()"),
            "modal_layer must never subscribe to snap_sig so background snapshot ticks never remount open modals"
        );

        let controls_src = include_str!("controls.rs");
        assert!(
            controls_src.contains("inp = inp.masked(true);")
                && !controls_src.contains("let _ = masked;"),
            "text_field must wire input masking via .masked(true)"
        );

        let modals_src = include_str!("modals.rs");
        let preview_shell_src = modals_src
            .split_once("fn render_archived_preview_shell(")
            .map(|(_, tail)| tail)
            .expect("render_archived_preview_shell should remain inspectable");
        assert!(
            preview_shell_src.contains(".h(px(420.0))"),
            "archived preview shell must reserve fixed viewport height so loading does not jump from a small box"
        );

        // 2. Archived session/group/folder checkboxes must derive unchecked contrast
        // from the hosting row background via `render_archived_checkbox`, not
        // `segmented_track(true)` which blended into `surface_subtle` rows.
        let ws_src = include_str!("sections_workspace.rs");
        assert!(ws_src.contains("fn render_archived_checkbox("));
        assert_eq!(
            ws_src.matches("render_archived_checkbox(").count(),
            4,
            "render_archived_checkbox should be defined once and used by session, group, and folder rows"
        );

        // 3. Clicking anywhere on a group or folder row body must toggle expand,
        // rather than only the small chevron `icon_btn`.
        let group_fn = ws_src
            .split_once("fn render_archived_group_tree(")
            .and_then(|(_, tail)| {
                tail.split_once(
                    "\n#[allow(clippy::too_many_arguments)]\nfn render_archived_folder_tree(",
                )
            })
            .map(|(body, _)| body)
            .expect("render_archived_group_tree should remain inspectable");
        assert!(group_fn.contains("signals.archived_expanded.set(set);"));
        assert!(
            !group_fn.contains("icon_btn(\n                            if expanded"),
            "group expand must wrap the full row body, not only a chevron icon_btn"
        );

        let folder_fn = ws_src
            .split_once("fn render_archived_folder_tree(")
            .and_then(|(_, tail)| tail.split_once("\npub fn render_archived_page("))
            .map(|(body, _)| body)
            .expect("render_archived_folder_tree should remain inspectable");
        assert!(folder_fn.contains("signals.archived_expanded.set(set);"));
        assert!(
            !folder_fn.contains("icon_btn(\n                            if expanded"),
            "folder expand must wrap the full row body, not only a chevron icon_btn"
        );
    }

    #[test]
    fn search_candidate_titles_align_with_section_highlights() {
        let all_sections_src = [
            include_str!("sections_general.rs"),
            include_str!("sections_layout.rs"),
            include_str!("sections_workspace.rs"),
            include_str!("sections_tools.rs"),
            include_str!("sections_connections.rs"),
            include_str!("sections_system.rs"),
            include_str!("sections_compute.rs"),
        ]
        .join("\n");

        // Dynamic shortcut row titles are supplied by the desktop shortcut registry.
        let dynamic_shortcut_titles = [
            "Toggle sidebar",
            "切换侧栏",
            "切換側邊欄",
            "Toggle conversation / terminal",
            "切换对话/终端模式",
            "切換對話/終端機模式",
        ];

        for locale in [
            SettingsLocale::En,
            SettingsLocale::ZhCn,
            SettingsLocale::ZhTw,
        ] {
            for candidate in search::settings_search_candidates(locale, true) {
                if dynamic_shortcut_titles.contains(&candidate.title) {
                    continue;
                }
                let quoted = format!("\"{}\"", candidate.title);
                assert!(
                    all_sections_src.contains(&quoted),
                    "search candidate {:?} ({:?}, {:?}) must match a rendered section highlight title",
                    candidate.title,
                    candidate.section,
                    locale,
                );
            }
        }
    }

    #[test]
    fn provisioning_banner_hides_ready_and_cancelled_runs() {
        assert!(ProvisioningPhase::Pending.shows_page_banner());
        assert!(ProvisioningPhase::Running.shows_page_banner());
        assert!(ProvisioningPhase::Cancelling.shows_page_banner());
        assert!(ProvisioningPhase::Failed.shows_page_banner());
        assert!(!ProvisioningPhase::Ready.shows_page_banner());
        assert!(!ProvisioningPhase::Cancelled.shows_page_banner());

        let connections_src = include_str!("sections_connections.rs");
        assert!(
            connections_src.matches(".shows_page_banner()").count() >= 2,
            "both SSH and WSL provisioning banners must filter via shows_page_banner()"
        );

        let modals_src = include_str!("modals.rs");
        assert!(
            modals_src
                .matches("if prov.status == ProvisioningPhase::Ready {\n            total_steps")
                .count()
                >= 2,
            "both SSH and WSL progress modals must clamp Ready display_step to total_steps"
        );
    }

    #[test]
    fn shell_uses_single_background_layer_and_suppresses_reopen_page_flash() {
        let root_src = include_str!("lib.rs");
        let prod_src = root_src
            .split_once("#[cfg(test)]")
            .map(|(head, _)| head)
            .unwrap_or(root_src);
        assert!(
            !prod_src.contains("SETTINGS_DIALOG_RADIUS"),
            "SettingsRoot must leave outer dialog corner clipping to the desktop host so sidebar and canvas paint as clean solid blocks"
        );
        assert!(
            prod_src.contains("suppress_page_motion_for_reopen"),
            "reopening Settings must not trigger a delayed nested page fade-in during the dialog entrance"
        );
    }

    #[test]
    fn settings_header_instance_switcher_supports_multi_instance_dropdown() {
        let root_src = include_str!("lib.rs");
        let prod_src = root_src
            .split_once("#[cfg(test)]")
            .map(|(head, _)| head)
            .unwrap_or(root_src);
        assert!(
            prod_src.contains("SettingsCommand::SwitchRuntimeInstance"),
            "Settings header switcher must dispatch SwitchRuntimeInstance for any selected host"
        );
        assert!(
            prod_src.contains("anchored_menu_overlay("),
            "Settings header switcher must open an anchored dropdown menu overlay"
        );
    }

    #[test]
    fn settings_locale_translates_all_ten_shipped_languages() {
        for loc in [
            SettingsLocale::ZhCn,
            SettingsLocale::ZhTw,
            SettingsLocale::Ja,
            SettingsLocale::Ko,
            SettingsLocale::De,
            SettingsLocale::Fr,
            SettingsLocale::Es,
            SettingsLocale::PtBr,
            SettingsLocale::Ru,
        ] {
            assert_ne!(
                loc.tr("Settings", "设置", "設定"),
                "Settings",
                "SettingsLocale::{loc:?} must translate through locale_copy"
            );
            assert_ne!(
                loc.tr("Cancel", "取消", "取消"),
                "Cancel",
                "SettingsLocale::{loc:?} must translate common labels"
            );
        }
    }
}
