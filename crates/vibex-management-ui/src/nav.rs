//! Unified Config Center top navigation chrome.
//!
//! Renders a single `48px` horizontal navigation bar aligned to the exact
//! centered workbench stage width (`1120px`), with crisp bottom-accent active
//! indicators, live Gateway access, remote host badge, and catalog refresh.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{
    NshLocale, NshTheme, centered_stage, icons, spinning_icon_btn, status_pill, tonal_tooltip,
    with_alpha,
};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, ManagementSnapshot},
    i18n,
    overlays::ConfirmModalState,
    shared::{STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH},
};

/// Responsive breakpoint below which narrow-width adjustments apply.
pub const COMPACT_LAYOUT_MAX_WIDTH: f32 = 780.0;

struct NavEntry {
    section: ManagementSection,
    label: &'static str,
    icon: ImageSrc,
    count: usize,
    gateway_running: bool,
}

fn nav_entries(snap: &ManagementSnapshot) -> Vec<NavEntry> {
    let locale = snap.locale;
    vec![
        NavEntry {
            section: ManagementSection::Agents,
            label: i18n::nav_agents_label(locale),
            icon: icons::bot(),
            count: snap.nav.agents_count,
            gateway_running: false,
        },
        NavEntry {
            section: ManagementSection::Providers,
            label: i18n::nav_providers_label(locale),
            icon: icons::server(),
            count: snap.nav.providers_count,
            gateway_running: snap.nav.gateway_running,
        },
        NavEntry {
            section: ManagementSection::Mcp,
            label: i18n::nav_mcp_label(locale),
            icon: icons::plug(),
            count: snap.nav.mcp_count,
            gateway_running: false,
        },
        NavEntry {
            section: ManagementSection::Skills,
            label: i18n::nav_skills_label(locale),
            icon: icons::sparkles(),
            count: snap.nav.skills_count,
            gateway_running: false,
        },
        NavEntry {
            section: ManagementSection::PromptsHooks,
            label: i18n::nav_prompts_label(locale),
            icon: icons::file_text(),
            count: snap.nav.prompts_count,
            gateway_running: false,
        },
    ]
}

fn section_matches(entry: ManagementSection, active: ManagementSection) -> bool {
    entry == active
        || (entry == ManagementSection::Providers && active == ManagementSection::Gateway)
}

fn request_section(
    target: ManagementSection,
    active: ManagementSection,
    prompt_dirty: Signal<bool>,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    bridge: &Arc<ManagementBridge>,
    on_reset_active: &Arc<dyn Fn(ManagementSection)>,
) {
    if section_matches(target, active) {
        if active == ManagementSection::PromptsHooks && prompt_dirty.get_untracked() {
            confirm_modal.set(Some(ConfirmModalState::DiscardPromptBackToList));
            return;
        }
        on_reset_active(target);
        return;
    }
    if active == ManagementSection::PromptsHooks && prompt_dirty.get_untracked() {
        confirm_modal.set(Some(ConfirmModalState::DiscardPromptChanges {
            target_section: target,
        }));
        return;
    }
    bridge.send(ManagementCommand::SelectSection {
        section: target,
        discard_dirty: false,
    });
}

/// Precision `48px` top navigation bar shared across all five Config Center
/// sections, aligned horizontally with the `1120px` workbench stage below.
#[allow(clippy::too_many_arguments)]
pub fn render_top_nav_bar(
    snap: &ManagementSnapshot,
    compact: bool,
    prompt_dirty: Signal<bool>,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    providers_detail_open: Signal<bool>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
    on_reset_active: impl Fn(ManagementSection) + 'static,
) -> AnyElement {
    let locale = snap.locale;
    let active = snap.active_section;
    let on_reset_active: Arc<dyn Fn(ManagementSection)> = Arc::new(on_reset_active);

    let mut tabs = view().h_full().flex_row().items_stretch().gap(px(4.0));

    for entry in nav_entries(snap) {
        let is_active = section_matches(entry.section, active);
        let b = bridge.clone();
        let reset_cb = on_reset_active.clone();
        let target = entry.section;

        let hover_bg = if is_active {
            rgba(0x00000000).into()
        } else {
            theme.surface_hover
        };
        let fg = if is_active { theme.fg } else { theme.fg_muted };
        let icon_fg = if is_active {
            theme.info
        } else {
            theme.fg_muted
        };

        let mut content = view()
            .flex_row()
            .items_center()
            .gap(px(6.5))
            .px(px(10.0))
            .h(px(30.0))
            .rounded(px(7.0))
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(
                svg(entry.icon)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(icon_fg),
            )
            .child(
                text(entry.label)
                    .text_size(px(13.0))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(fg),
            );

        if entry.gateway_running {
            content = content.child(
                view()
                    .size(px(5.5))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(theme.success),
            );
        }

        if entry.count > 0 && !compact {
            content = content.child(
                text(entry.count.to_string())
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(if is_active {
                        theme.fg_secondary
                    } else {
                        with_alpha(theme.fg_muted, 0.72)
                    }),
            );
        }

        let indicator: Hsla = if is_active {
            theme.info
        } else {
            rgba(0x00000000).into()
        };

        let item = button()
            .on_press(move || {
                request_section(target, active, prompt_dirty, confirm_modal, &b, &reset_cb)
            })
            .h_full()
            .flex_shrink_0()
            .flex_col()
            .items_center()
            .justify_between()
            .pt(px(9.0))
            .child(content)
            .child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .child(view().w_full().h(px(2.0)).rounded_full().bg(indicator)),
            );

        tabs = tabs.child(item);
    }

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();

    if !compact && snap.nav.gateway_running {
        let port_label = snap
            .nav
            .gateway_port
            .map(|p| format!("Gateway :{p}"))
            .unwrap_or_else(|| "Gateway".to_string());
        let b_gw = bridge.clone();
        let reset_gw = on_reset_active;
        let hover_bg = theme.card_hover_bg;
        let hover_border = theme.card_hover_border;
        right = right.child(
            button()
                .on_press(move || {
                    if active == ManagementSection::PromptsHooks && prompt_dirty.get_untracked() {
                        confirm_modal.set(Some(ConfirmModalState::DiscardPromptChanges {
                            target_section: ManagementSection::Gateway,
                        }));
                        return;
                    }
                    if !section_matches(ManagementSection::Providers, active) {
                        request_section(
                            ManagementSection::Providers,
                            active,
                            prompt_dirty,
                            confirm_modal,
                            &b_gw,
                            &reset_gw,
                        );
                    }
                    providers_detail_open.set(true);
                    b_gw.send(ManagementCommand::SelectWorkspaceGateway);
                })
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .transition_colors()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(theme.success),
                )
                .child(
                    text(port_label)
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    if let Some(remote) = snap.nav.remote_label.as_deref() {
        right = right.child(status_pill(remote, theme.info, true, theme));
    }

    let b_refresh = bridge;
    let refresh_tip = locale.tr("Refresh catalog", "刷新目录", "重新整理目錄");
    right = right.child(view().tooltip(tonal_tooltip(refresh_tip, theme)).child(
        spinning_icon_btn(
            icons::refresh(),
            28.0,
            13.5,
            theme.fg_muted,
            snap.refreshing,
            snap.refreshing,
            theme,
            move || b_refresh.send(ManagementCommand::RefreshAll),
        ),
    ));

    let inner_bar = view()
        .w_full()
        .h(px(48.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            scroll()
                .horizontal()
                .flex_1()
                .h_full()
                .min_w(px(0.0))
                .child(tabs),
        )
        .child(right);

    view()
        .w_full()
        .h(px(48.0))
        .flex_shrink_0()
        .bg(theme.sidebar_bg)
        .border_b_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            if compact {
                12.0
            } else {
                STAGE_HORIZONTAL_PADDING
            },
            inner_bar,
        ))
        .into_element()
}

/// Section title helper for narrow headers and breadcrumbs.
pub fn section_title(section: ManagementSection, locale: NshLocale) -> &'static str {
    match section {
        ManagementSection::Agents => i18n::nav_agents_label(locale),
        ManagementSection::Providers | ManagementSection::Gateway => {
            i18n::nav_providers_label(locale)
        }
        ManagementSection::Mcp => i18n::nav_mcp_label(locale),
        ManagementSection::Skills => i18n::nav_skills_label(locale),
        ManagementSection::PromptsHooks => i18n::nav_prompts_label(locale),
        _ => i18n::config_center_title(locale),
    }
}
