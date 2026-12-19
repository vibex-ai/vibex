//! Unified Config Center top navigation bar.
//!
//! Replaces the multi-rail shell with a single calm horizontal section bar
//! so single-canvas workspaces (`Agents`, `MCP`, `Skills`) breathe cleanly
//! and master-detail workspaces (`Providers`, `Prompts`) have only one sidebar.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{
    NshLocale, NshTheme, icons, spinning_icon_btn, status_pill, tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, ManagementSnapshot},
    i18n,
    overlays::ConfirmModalState,
};

/// Responsive breakpoint below which split workspaces stack vertically.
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

fn request_section(
    target: ManagementSection,
    active: ManagementSection,
    prompt_dirty: Signal<bool>,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    bridge: &Arc<ManagementBridge>,
) {
    if target == active {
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

/// Sleek horizontal top navigation bar shared across every Config Center view.
pub fn render_top_nav_bar(
    snap: &ManagementSnapshot,
    compact: bool,
    prompt_dirty: Signal<bool>,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let active = snap.active_section;

    let mut tabs = view().flex_row().items_center().gap(px(4.0));

    for entry in nav_entries(snap) {
        let is_active = entry.section == active
            || (entry.section == ManagementSection::Providers
                && active == ManagementSection::Gateway);
        let b = bridge.clone();
        let target = entry.section;

        let bg: Hsla = if is_active {
            theme.surface_active
        } else {
            rgba(0x00000000).into()
        };
        let hover_bg = if is_active {
            theme.surface_active
        } else {
            theme.surface_hover
        };
        let fg = if is_active { theme.fg } else { theme.fg_muted };
        let icon_fg = if is_active { theme.fg } else { theme.fg_muted };

        let mut item = button()
            .on_press(move || request_section(target, active, prompt_dirty, confirm_modal, &b))
            .h(px(32.0))
            .px(px(11.0))
            .rounded(px(8.0))
            .bg(bg)
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(7.0))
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
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(fg),
            );

        if entry.gateway_running {
            item = item.child(
                view()
                    .size(px(6.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(theme.success),
            );
        }

        if entry.count > 0 && !compact {
            item = item.child(
                text(entry.count.to_string())
                    .text_size(px(11.5))
                    .tabular_nums()
                    .text_color(if is_active {
                        theme.fg_secondary
                    } else {
                        with_alpha(theme.fg_muted, 0.78)
                    }),
            );
        }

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
        let hover_bg = theme.card_hover_bg;
        let hover_border = theme.card_hover_border;
        right = right.child(
            button()
                .on_press(move || {
                    request_section(
                        ManagementSection::Providers,
                        active,
                        prompt_dirty,
                        confirm_modal,
                        &b_gw,
                    );
                    b_gw.send(ManagementCommand::SelectWorkspaceGateway);
                })
                .h(px(28.0))
                .px(px(10.0))
                .rounded_full()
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
            30.0,
            14.0,
            theme.fg_muted,
            snap.refreshing,
            snap.refreshing,
            theme,
            move || b_refresh.send(ManagementCommand::RefreshAll),
        ),
    ));

    view()
        .w_full()
        .h(px(50.0))
        .flex_shrink_0()
        .bg(theme.canvas_bg)
        .border_b_1()
        .border_color(theme.divider_border)
        .px(px(if compact { 12.0 } else { 20.0 }))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(scroll().horizontal().flex_1().min_w(px(0.0)).child(tabs))
        .child(right)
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
