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
mod sections_connections;
mod sections_general;
mod sections_system;
mod sections_tools;
mod sections_workspace;
mod state;
pub mod theme;

use std::sync::Arc;

use futures_util::StreamExt;
use nsh_base::{button, input};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

pub use bridge::{
    AboutSettingsSnapshot, AboutUpdatePhase, ArchivedFolderItem, ArchivedGroupItem,
    ArchivedPreviewRole, ArchivedPreviewTurn, ArchivedProjectOption, ArchivedSelectionKey,
    ArchivedSessionItem, ArchivedSessionPreviewSnapshot, ArchivedSnapshot, ArchivedSortOrder,
    ArchivedTypeFilter, BrowserProfileSourceItem, BrowserProfileSourcesSnapshot,
    BrowserSettingsSnapshot, ComputerCapabilityRow, ComputerReadinessKind,
    ComputerSettingsSnapshot, ConnectionRowSnapshot, ConnectionRowStatus, ConnectionTransport,
    ConnectionsProbeSnapshot, ConnectionsSnapshot, HelperAiCatalogSnapshot,
    HelperAiGatewayModelItem, HelperAiProviderItem, HelperAiTestSnapshot, ImChannelRow,
    ImChannelsSnapshot, ImPairedIdentityRow, ImRecentSessionOption, ImReplyLanguage,
    ImSessionBindingRow, LocalClientsStatusSnapshot, NAV_GROUPS, OperatorAccessSnapshot,
    OperatorApprovalDefault, OperatorAuditRow, OperatorIssuedSecretBanner, OperatorListenerState,
    OperatorPrincipalRow, PendingSshSetupItem, ProvisioningPhase, SettingsBridge, SettingsCommand,
    SettingsLocale, SettingsSection, SettingsSnapshot, SettingsUiAppearance, ShortcutCategory,
    ShortcutRowSnapshot, ShortcutsSnapshot, SshDiscoveredHost, SshLogSnapshot,
    SshProvisioningDialogSnapshot, StorageUsageBreakdown, StorageUsageSnapshot,
    ThemePaletteCardSnapshot, ThemeSwatchColors, ThemeVariantSnapshot,
    WslProvisioningDialogSnapshot,
};
pub use search::{
    SETTINGS_SEARCH_MAX_RESULTS, SettingsSearchCandidate, search_candidates_for_query,
    section_for_query, settings_search_candidates, wrap_search_selection,
};
pub use theme::{SettingsTheme, SettingsThemePalette, ThemeRgba};

use crate::controls::{ghost_btn, icon_btn};
use crate::state::{ActiveSettingsModal, OperatorListenerDraft, SettingsUiSignals};
use crate::theme::{mix_hsla, with_alpha};

const SETTINGS_DIALOG_RADIUS: f32 = 14.0;
const SETTINGS_HEADER_HEIGHT: f32 = 46.0;
const SETTINGS_NAVIGATION_WIDTH: f32 = 236.0;
const SETTINGS_NAVIGATION_SEARCH_HEIGHT: f32 = 32.0;
const SETTINGS_NAVIGATION_ROW_HEIGHT: f32 = 30.0;
const SETTINGS_NAVIGATION_SECTION_GAP: f32 = 2.0;
const SETTINGS_NAVIGATION_GROUP_GAP: f32 = 14.0;

fn section_icon(section: SettingsSection) -> ImageSrc {
    match section {
        SettingsSection::General => icons::settings_2(),
        SettingsSection::Appearance => icons::palette(),
        SettingsSection::Shortcuts => icons::keyboard(),
        SettingsSection::Workbench => icons::layout_dashboard(),
        SettingsSection::Session => icons::bot(),
        SettingsSection::Archived => icons::archive(),
        SettingsSection::HelperAi => icons::sparkles(),
        SettingsSection::Terminal => icons::square_terminal(),
        SettingsSection::Browser => icons::globe(),
        SettingsSection::Computer => icons::monitor(),
        SettingsSection::Phone => icons::smartphone(),
        SettingsSection::Connections => icons::network(),
        SettingsSection::OperatorAccess => icons::key_round(),
        SettingsSection::Channels => icons::message_circle(),
        SettingsSection::Data => icons::hard_drive(),
        SettingsSection::Developer => icons::cpu(),
        SettingsSection::About => icons::info(),
    }
}

fn use_bridge_snapshot() -> (Arc<SettingsBridge>, Signal<SettingsSnapshot>) {
    let bridge: Arc<SettingsBridge> = engine_context::<Arc<SettingsBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| SettingsBridge::new(SettingsSnapshot::default()).0);

    let snapshot = signal(bridge.latest_snapshot());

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

    let root_width = signal(960.0_f32);
    let last_open_seq = signal(initial.open_seq);
    let last_focus_search_seq = signal(initial.focus_search_seq);
    let last_scroll_seq = signal(0_u64);
    let last_import_close_seq = signal(initial.browser_meta.import_close_seq);
    let last_shortcut_close_seq = signal(initial.shortcuts.modal_close_seq);
    let last_wsl_close_seq = signal(initial.connections.wsl_dialog_close_seq);
    let last_pair_close_seq = signal(initial.connections.pairing_dialog_close_seq);
    let last_proxy_url = signal(initial_proxy_url);
    let last_proxy_bypass = signal(initial.network_proxy.bypass.clone());
    let last_browser_start = signal(initial.browser.start_page_url.clone());
    let last_browser_search = signal(initial.browser.search_engine_url.clone());

    let b_body = bridge.clone();
    let body = dynamic(move || {
        let snap = snap_sig.get();

        // Sync snapshot-driven sequences into local UI signals cleanly
        if snap.open_seq != last_open_seq.get_untracked() {
            last_open_seq.set(snap.open_seq);
            signals.search_query.set(String::new());
            signals.search_selected_index.set(0);
            signals.search_focused.set(false);
            signals.highlighted_title.set(None);
            signals.close_popovers();
            signals.active_modal.set(None);
            signals.op_create_open.set(false);
            signals.op_confirm.set(None);
            signals
                .op_listener_draft
                .set(OperatorListenerDraft::default());
            signals.im_create_open.set(false);
            signals.nightly_confirm_open.set(false);
        }

        if snap.focus_search_seq != last_focus_search_seq.get_untracked() {
            last_focus_search_seq.set(snap.focus_search_seq);
            signals.search_input_ref.focus();
            signals.search_focused.set(true);
        }

        if let Some((seq, target)) = &snap.scroll_to_target
            && *seq != last_scroll_seq.get_untracked()
        {
            last_scroll_seq.set(*seq);
            signals.highlighted_title.set(Some(target.clone()));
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

        let theme = SettingsTheme::from_snapshot(snap.dark_mode, snap.theme_palette);
        let loc = snap.locale;
        let width = root_width.get();
        let wide_layout = width >= 768.0;
        let stacked_rows = width < 640.0;
        let page_width = (width
            - if wide_layout {
                SETTINGS_NAVIGATION_WIDTH
            } else {
                0.0
            })
        .max(320.0);
        let im_visible = snap.developer.im_channels_beta;

        let active_section = if snap.active_section == SettingsSection::Channels && !im_visible {
            SettingsSection::General
        } else {
            snap.active_section
        };

        let search_box = render_search_bar(&snap, signals, &b_body, theme);
        let inline_search_results = render_inline_search_results(&snap, signals, &b_body, theme);

        let content_inner = match active_section {
            SettingsSection::General => sections_general::render_general_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Appearance => sections_general::render_appearance_page(
                &snap,
                page_width,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Shortcuts => sections_general::render_shortcuts_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Workbench => sections_general::render_workbench_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Session => sections_workspace::render_session_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Archived => sections_workspace::render_archived_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::HelperAi => sections_workspace::render_helper_ai_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Terminal => sections_tools::render_terminal_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Browser => sections_tools::render_browser_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Computer => sections_tools::render_computer_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Phone => sections_tools::render_phone_page(
                &snap,
                stacked_rows,
                signals,
                theme,
                b_body.clone(),
            ),
            SettingsSection::Connections => {
                sections_connections::render_connections_section(&snap, signals, &b_body, theme)
            }
            SettingsSection::OperatorAccess => {
                sections_connections::render_operator_access_section(&snap, signals, &b_body, theme)
            }
            SettingsSection::Channels => sections_connections::render_channels_section(
                &snap,
                signals,
                &b_body,
                theme,
                page_width >= 560.0,
            ),
            SettingsSection::Data => {
                sections_system::render_data_section(&snap, signals, &b_body, theme)
            }
            SettingsSection::Developer => {
                sections_system::render_developer_section(&snap, signals, &b_body, theme)
            }
            SettingsSection::About => {
                sections_system::render_about_section(&snap, signals, &b_body, theme)
            }
        };

        // Top content header bar (46px, breadcrumb: Settings > <Section>, borderless tonal)
        let b_undo = b_body.clone();
        let b_close = b_body.clone();
        let mut header_right = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0();
        if snap.can_undo {
            header_right = header_right.child(icon_btn(
                icons::rotate_ccw(),
                28.0,
                14.0,
                theme.fg_muted,
                false,
                theme,
                move || b_undo.send(SettingsCommand::UndoChanges),
            ));
        }
        header_right = header_right.child(icon_btn(
            icons::x_mark(),
            28.0,
            14.0,
            theme.fg_muted,
            false,
            theme,
            move || b_close.send(SettingsCommand::CloseDialog),
        ));

        let mut content_header = view()
            .w_full()
            .h(px(SETTINGS_HEADER_HEIGHT))
            .px(px(24.0))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .bg(theme.canvas_bg)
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
                        text(active_section.label(loc))
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(header_right);

        if wide_layout {
            content_header = content_header.rounded_tr(px(SETTINGS_DIALOG_RADIUS));
        } else {
            content_header = content_header
                .rounded_tl(px(SETTINGS_DIALOG_RADIUS))
                .rounded_tr(px(SETTINGS_DIALOG_RADIUS));
        }

        // Main pane body (Channels manages its own master-detail split scroll)
        let mut viewport = view()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .bg(theme.canvas_bg)
            .overflow_hidden();
        if wide_layout {
            viewport = viewport.rounded_br(px(SETTINGS_DIALOG_RADIUS));
        } else {
            viewport = viewport
                .rounded_bl(px(SETTINGS_DIALOG_RADIUS))
                .rounded_br(px(SETTINGS_DIALOG_RADIUS));
        }

        let main_body: AnyElement = if active_section == SettingsSection::Channels {
            viewport.child(content_inner).into_element()
        } else {
            viewport
                .child(
                    scroll().size_full().child(
                        view()
                            .w_full()
                            .flex_col()
                            .items_center()
                            .px(px(if wide_layout { 26.0 } else { 16.0 }))
                            .pt(px(8.0))
                            .pb(px(36.0))
                            .child(view().w_full().max_w(px(820.0)).child(content_inner)),
                    ),
                )
                .into_element()
        };

        let mut shell = if wide_layout {
            let sidebar = render_wide_sidebar(
                active_section,
                im_visible,
                loc,
                search_box,
                inline_search_results,
                signals,
                &b_body,
                theme,
            );
            view()
                .size_full()
                .rounded(px(SETTINGS_DIALOG_RADIUS))
                .overflow_hidden()
                .flex_row()
                .bg(theme.canvas_bg)
                .child(sidebar)
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .rounded_tr(px(SETTINGS_DIALOG_RADIUS))
                        .rounded_br(px(SETTINGS_DIALOG_RADIUS))
                        .overflow_hidden()
                        .flex_col()
                        .bg(theme.canvas_bg)
                        .child(content_header)
                        .child(main_body),
                )
        } else {
            let compact_nav = render_compact_nav(
                active_section,
                im_visible,
                loc,
                search_box,
                inline_search_results,
                signals,
                &b_body,
                theme,
            );
            view()
                .size_full()
                .rounded(px(SETTINGS_DIALOG_RADIUS))
                .overflow_hidden()
                .flex_col()
                .bg(theme.canvas_bg)
                .child(content_header)
                .child(compact_nav)
                .child(main_body)
        };

        if let Some(family) = snap
            .ui_appearance
            .ui_font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
        {
            shell = shell.font_family(SharedString::from(family.to_string()));
        }

        let mut root = view()
            .relative()
            .size_full()
            .rounded(px(SETTINGS_DIALOG_RADIUS))
            .overflow_hidden()
            .bg(rgba(0x00000000))
            .on_press(move |_: &PressEvent| {
                signals.close_popovers();
            })
            .child(shell);

        if let Some(modal_el) = modals::render_active_modal(&snap, signals, &b_body, theme) {
            root = root.child(modal_el);
        }

        root.into_element()
    });

    view()
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(px(SETTINGS_DIALOG_RADIUS))
        .overflow_hidden()
        .bg(rgba(0x00000000))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (root_width.get_untracked() - w).abs() > 2.0 {
                root_width.set(w);
            }
        })
        .child(body)
}

#[allow(clippy::too_many_arguments)]
fn render_wide_sidebar(
    active_section: SettingsSection,
    im_visible: bool,
    loc: SettingsLocale,
    search_box: AnyElement,
    inline_search_results: Option<AnyElement>,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let body: AnyElement = if let Some(results_el) = inline_search_results {
        scroll()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .child(view().w_full().px(px(12.0)).pb(px(12.0)).child(results_el))
            .into_element()
    } else {
        let mut nav_groups = view()
            .w_full()
            .flex_col()
            .gap(px(SETTINGS_NAVIGATION_GROUP_GAP))
            .px(px(12.0))
            .pb(px(14.0));

        for group in NAV_GROUPS {
            let visible_sections: Vec<SettingsSection> = group
                .sections
                .iter()
                .copied()
                .filter(|s| *s != SettingsSection::Channels || im_visible)
                .collect();
            if visible_sections.is_empty() {
                continue;
            }

            let mut group_col = view()
                .w_full()
                .flex_col()
                .gap(px(SETTINGS_NAVIGATION_SECTION_GAP));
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
                let active = section == active_section;
                let b = bridge.clone();
                let bg = if active {
                    theme.surface_active
                } else {
                    rgba(0x00000000).into()
                };
                let hover = if active {
                    theme.surface_active
                } else {
                    theme.surface_hover
                };
                let fg = if active { theme.fg } else { theme.fg_muted };
                let icon_color = if active {
                    theme.fg
                } else {
                    with_alpha(theme.fg_muted, 0.85)
                };

                group_col = group_col.child(
                    button()
                        .on_press(move || {
                            signals.close_popovers();
                            signals.highlighted_title.set(None);
                            b.send(SettingsCommand::SelectSection(section));
                        })
                        .w_full()
                        .h(px(SETTINGS_NAVIGATION_ROW_HEIGHT))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .bg(bg)
                        .transition_all()
                        .duration(120.0)
                        .ease_bezier(0.2, 0.0, 0.0, 1.0)
                        .hover(move |s| s.bg(hover))
                        .active(|s| s.scale(0.985).opacity(0.90))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(section_icon(section))
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(icon_color),
                        )
                        .child(
                            text(section.label(loc))
                                .text_size(px(12.5))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(fg)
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
            .child(nav_groups)
            .into_element()
    };

    view()
        .w(px(SETTINGS_NAVIGATION_WIDTH))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .rounded_tl(px(SETTINGS_DIALOG_RADIUS))
        .rounded_bl(px(SETTINGS_DIALOG_RADIUS))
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
    active_section: SettingsSection,
    im_visible: bool,
    loc: SettingsLocale,
    search_box: AnyElement,
    inline_search_results: Option<AnyElement>,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let body: AnyElement = if let Some(results_el) = inline_search_results {
        scroll()
            .w_full()
            .max_h(px(220.0))
            .child(results_el)
            .into_element()
    } else {
        let mut pills = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(4.0));

        for section in SettingsSection::ALL {
            if section == SettingsSection::Channels && !im_visible {
                continue;
            }
            let active = section == active_section;
            let b = bridge.clone();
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
                    b.send(SettingsCommand::SelectSection(section));
                },
            ));
        }

        pills.into_element()
    };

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

fn render_search_bar(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let query = signals.search_query.get();
    let focused = signals.search_focused.get();
    let im_visible = snap.developer.im_channels_beta;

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
    let bar_bg = if focused {
        search_active
    } else {
        theme.sidebar_bg
    };
    let bar_hover = if focused { search_active } else { search_hover };
    let icon_color = if focused {
        with_alpha(theme.fg, 0.85)
    } else {
        with_alpha(theme.fg_muted, 0.78)
    };

    let b_key = bridge.clone();
    let inp = input()
        .element_ref(&signals.search_input_ref)
        .value(query.clone())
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
            signals.search_selected_index.set(0);
        })
        .on_key_down(move |ev: &KeyEvent| {
            let cur_query = signals.search_query.get_untracked();
            let results = search_candidates_for_query(&cur_query, loc, im_visible);
            match ev.key.as_str() {
                "ArrowDown" => {
                    if !results.is_empty() {
                        let cur = signals.search_selected_index.get_untracked();
                        signals.search_selected_index.set(wrap_search_selection(
                            cur,
                            1,
                            results.len(),
                        ));
                    }
                }
                "ArrowUp" => {
                    if !results.is_empty() {
                        let cur = signals.search_selected_index.get_untracked();
                        signals.search_selected_index.set(wrap_search_selection(
                            cur,
                            -1,
                            results.len(),
                        ));
                    }
                }
                "Enter" => {
                    if !results.is_empty() {
                        let idx = signals
                            .search_selected_index
                            .get_untracked()
                            .min(results.len() - 1);
                        let chosen = &results[idx];
                        let target_section = chosen.section;
                        let target_title = chosen.title.to_string();
                        signals.search_query.set(String::new());
                        signals.search_selected_index.set(0);
                        signals.highlighted_title.set(Some(target_title));
                        b_key.send(SettingsCommand::SelectSection(target_section));
                    }
                }
                "Escape" => {
                    if !cur_query.is_empty() {
                        signals.search_query.set(String::new());
                        signals.search_selected_index.set(0);
                    } else {
                        signals.search_input_ref.blur();
                    }
                }
                _ => {}
            }
        });

    let mut bar = view()
        .w_full()
        .h(px(SETTINGS_NAVIGATION_SEARCH_HEIGHT))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(bar_bg)
        .cursor(Cursor::Text)
        .transition_colors()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(bar_hover))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .on_press(move |_: &PressEvent| {
            signals.search_input_ref.focus();
            signals.search_focused.set(true);
        })
        .child(
            svg(icons::search())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(icon_color),
        )
        .child(inp);

    if !query.is_empty() {
        bar = bar.child(icon_btn(
            icons::x_mark(),
            20.0,
            12.0,
            theme.fg_muted,
            false,
            theme,
            move || {
                signals.search_query.set(String::new());
                signals.search_selected_index.set(0);
                signals.search_input_ref.focus();
            },
        ));
    }

    bar.into_element()
}

fn render_inline_search_results(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> Option<AnyElement> {
    let query = signals.search_query.get();
    if query.trim().is_empty() {
        return None;
    }

    let loc = snap.locale;
    let im_visible = snap.developer.im_channels_beta;
    let results = search_candidates_for_query(&query, loc, im_visible);
    let selected_idx = signals
        .search_selected_index
        .get()
        .min(results.len().saturating_sub(1));

    if results.is_empty() {
        return Some(
            view()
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
                .into_element(),
        );
    }

    let mut list = view().w_full().flex_col().gap(px(2.0));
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
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(section_icon(cand.section))
                            .size(px(11.5))
                            .flex_shrink_0()
                            .text_color(with_alpha(theme.fg_muted, 0.75)),
                    )
                    .child(
                        text(cand.section.label(loc))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(with_alpha(theme.fg_muted, 0.78))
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
        let hover = if is_sel {
            theme.surface_active
        } else {
            theme.surface_hover
        };
        let target_section = cand.section;
        let target_title = cand.title.to_string();
        let b = bridge.clone();

        list = list.child(
            button()
                .on_press(move || {
                    signals.search_query.set(String::new());
                    signals.search_selected_index.set(0);
                    signals.highlighted_title.set(Some(target_title.clone()));
                    b.send(SettingsCommand::SelectSection(target_section));
                })
                .w_full()
                .px(px(10.0))
                .py(px(6.5))
                .rounded(px(7.0))
                .bg(bg)
                .transition_colors()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(hover))
                .flex_col()
                .items_start()
                .gap(px(2.0))
                .child(
                    text(cand.title)
                        .text_size(px(12.0))
                        .font_weight(if is_sel {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(cand.description)
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );
    }

    Some(list.into_element())
}

// ===========================================================================
// Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_pushes_snapshots_and_emits_commands() {
        let initial = SettingsSnapshot::default();
        let (bridge, mut cmd_rx) = SettingsBridge::new(initial);
        let mut snap_rx = bridge.subscribe_snapshots();
        assert!(bridge.has_subscribers());

        let mut next = bridge.latest_snapshot();
        next.revision = 42;
        next.active_section = SettingsSection::Appearance;
        bridge.push_snapshot(next);

        let received = snap_rx.try_recv().expect("snapshot delivered");
        assert_eq!(received.revision, 42);
        assert_eq!(received.active_section, SettingsSection::Appearance);

        bridge.send(SettingsCommand::SelectSection(SettingsSection::About));
        let cmd = cmd_rx.try_recv().expect("command delivered");
        assert_eq!(cmd, SettingsCommand::SelectSection(SettingsSection::About));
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

        assert_eq!(wrap_search_selection(0, -1, 5), 4);
        assert_eq!(wrap_search_selection(4, 1, 5), 0);
        assert_eq!(wrap_search_selection(0, 1, 0), 0);
    }

    #[test]
    fn all_seventeen_sections_covered_by_nav_groups() {
        let mut count = 0;
        for group in NAV_GROUPS {
            count += group.sections.len();
        }
        assert_eq!(count, SettingsSection::ALL.len());
        assert_eq!(SettingsSection::ALL.len(), 17);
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

        let connections = include_str!("sections_connections.rs");
        assert!(
            !connections.contains(".z_index(45)"),
            "Row overflow menus must use anchored_menu_overlay instead of inline absolute positioning"
        );
    }
}
