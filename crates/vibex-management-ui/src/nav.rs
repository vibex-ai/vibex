//! Responsive Config Center navigation rail (wide 184px / compact 56px icon
//! rail / narrow top segmented bar).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{
    NshLocale, NshTheme, icons, nav_rail_item, spinning_icon_btn, status_pill, tonal_tooltip,
    with_alpha,
};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, ManagementSnapshot},
    i18n,
    overlays::ConfirmModalState,
};

/// Responsive breakpoint for collapsing the 184px Nav Rail into a 56px icon rail.
pub const NAV_RAIL_WIDE_MIN_WIDTH: f32 = 1080.0;

/// Responsive breakpoint below which the shell switches to a compact stacked layout.
pub const COMPACT_LAYOUT_MAX_WIDTH: f32 = 780.0;

struct NavEntry {
    section: ManagementSection,
    label: &'static str,
    icon: ImageSrc,
    count: usize,
    gateway_dot: Option<bool>,
}

fn nav_entries(snap: &ManagementSnapshot) -> Vec<NavEntry> {
    let locale = snap.locale;
    vec![
        NavEntry {
            section: ManagementSection::Agents,
            label: i18n::nav_agents_label(locale),
            icon: icons::bot(),
            count: snap.nav.agents_count,
            gateway_dot: None,
        },
        NavEntry {
            section: ManagementSection::Providers,
            label: i18n::nav_providers_label(locale),
            icon: icons::server(),
            count: snap.nav.providers_count,
            gateway_dot: Some(snap.nav.gateway_running),
        },
        NavEntry {
            section: ManagementSection::Mcp,
            label: i18n::nav_mcp_label(locale),
            icon: icons::plug(),
            count: snap.nav.mcp_count,
            gateway_dot: None,
        },
        NavEntry {
            section: ManagementSection::Skills,
            label: i18n::nav_skills_label(locale),
            icon: icons::sparkles(),
            count: snap.nav.skills_count,
            gateway_dot: None,
        },
        NavEntry {
            section: ManagementSection::PromptsHooks,
            label: i18n::nav_prompts_label(locale),
            icon: icons::file_text(),
            count: snap.nav.prompts_count,
            gateway_dot: None,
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

/// Left vertical Nav Rail rendered in wide (`184px`) or icon-only (`56px`) mode.
pub fn render_nav_rail(
    snap: &ManagementSnapshot,
    compact_icons: bool,
    prompt_dirty: Signal<bool>,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let active = snap.active_section;
    let width = if compact_icons { 56.0 } else { 184.0 };

    let mut top = view().w_full().flex_col().gap(px(4.0));

    if !compact_icons {
        top = top.child(
            view()
                .w_full()
                .px(px(8.0))
                .pb(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(i18n::config_center_title(locale))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );
    }

    for entry in nav_entries(snap) {
        let is_active = entry.section == active;
        let b = bridge.clone();
        let target = entry.section;
        let badge = (!compact_icons && entry.count > 0).then(|| entry.count.to_string());
        let dot = entry
            .gateway_dot
            .and_then(|running| running.then_some(theme.success));
        let item = nav_rail_item(
            entry.icon,
            entry.label,
            is_active,
            compact_icons,
            badge,
            dot,
            theme,
            move || request_section(target, active, prompt_dirty, confirm_modal, &b),
        );

        let wrapped = if compact_icons {
            view()
                .w_full()
                .tooltip(tonal_tooltip(entry.label, theme))
                .child(item)
                .into_element()
        } else if entry.gateway_dot == Some(true) {
            let port_text = snap
                .nav
                .gateway_port
                .map(|p| format!("Gateway :{p}"))
                .unwrap_or_else(|| "Gateway".to_string());
            view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
                .child(item)
                .child(
                    view()
                        .pl(px(30.0))
                        .pb(px(4.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            view()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(theme.success)
                                .flex_shrink_0(),
                        )
                        .child(
                            text(port_text)
                                .text_size(px(10.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .into_element()
        } else {
            item
        };
        top = top.child(wrapped);
    }

    let mut bottom = view().w_full().flex_col().gap(px(8.0));
    if !compact_icons && let Some(remote) = snap.nav.remote_label.as_deref() {
        bottom = bottom.child(
            view()
                .w_full()
                .px(px(6.0))
                .child(status_pill(remote, theme.info, true, theme)),
        );
    }

    let b_refresh = bridge.clone();
    let refresh_row = if compact_icons {
        view()
            .w_full()
            .flex_row()
            .justify_center()
            .tooltip(tonal_tooltip(
                locale.tr("Refresh catalog", "刷新目录", "重新整理目錄"),
                theme,
            ))
            .child(spinning_icon_btn(
                icons::refresh(),
                32.0,
                14.0,
                theme.fg_secondary,
                snap.refreshing,
                snap.refreshing,
                theme,
                move || b_refresh.send(ManagementCommand::RefreshAll),
            ))
            .into_element()
    } else {
        let hover_bg = theme.card_hover_bg;
        let hover_border = theme.card_hover_border;
        button()
            .disabled(snap.refreshing)
            .on_press(move || b_refresh.send(ManagementCommand::RefreshAll))
            .w_full()
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .bg(theme.card_surface)
            .border_1()
            .border_color(theme.card_border)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .transition_colors()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .child(
                svg(icons::refresh())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_secondary),
            )
            .child(
                text(locale.tr("Refresh catalog", "刷新目录", "重新整理目錄"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary)
                    .truncate(),
            )
            .into_element()
    };
    bottom = bottom.child(refresh_row);

    view()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .justify_between()
        .bg(theme.sidebar_bg)
        .border_r_1()
        .border_color(theme.divider_border)
        .px(px(if compact_icons { 8.0 } else { 10.0 }))
        .py(px(14.0))
        .child(top)
        .child(bottom)
        .into_element()
}

/// Compact top navigation strip used when viewport width is `< 780px`.
pub fn render_compact_top_nav(
    snap: &ManagementSnapshot,
    prompt_dirty: Signal<bool>,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let active = snap.active_section;
    let mut tabs_row = view().flex_row().items_center().gap(px(4.0));

    for entry in nav_entries(snap) {
        let is_active = entry.section == active;
        let b = bridge.clone();
        let target = entry.section;
        let bg: Hsla = if is_active {
            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
        } else {
            rgba(0x00000000).into()
        };
        let hover = if is_active { bg } else { theme.surface_hover };
        let fg = if is_active {
            theme.primary
        } else {
            theme.fg_secondary
        };

        tabs_row = tabs_row.child(
            button()
                .on_press(move || request_section(target, active, prompt_dirty, confirm_modal, &b))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(bg)
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .hover(move |s| s.bg(hover))
                .child(svg(entry.icon).size(px(13.0)).text_color(fg))
                .child(
                    text(entry.label)
                        .text_size(px(12.0))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(fg),
                ),
        );
    }

    let b_refresh = bridge;
    view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.sidebar_bg)
        .border_b_1()
        .border_color(theme.divider_border)
        .px(px(10.0))
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            scroll()
                .horizontal()
                .flex_1()
                .min_w(px(0.0))
                .child(tabs_row),
        )
        .children(
            snap.nav
                .remote_label
                .as_deref()
                .map(|remote| status_pill(remote, theme.info, true, theme)),
        )
        .child(spinning_icon_btn(
            icons::refresh(),
            28.0,
            13.0,
            theme.fg_secondary,
            snap.refreshing,
            snap.refreshing,
            theme,
            move || b_refresh.send(ManagementCommand::RefreshAll),
        ))
        .into_element()
}

/// Section title helper for narrow-screen headers.
pub fn section_title(section: ManagementSection, locale: NshLocale) -> &'static str {
    match section {
        ManagementSection::Agents => i18n::nav_agents_label(locale),
        ManagementSection::Providers => i18n::nav_providers_label(locale),
        ManagementSection::Mcp => i18n::nav_mcp_label(locale),
        ManagementSection::Skills => i18n::nav_skills_label(locale),
        ManagementSection::PromptsHooks => i18n::nav_prompts_label(locale),
        _ => i18n::config_center_title(locale),
    }
}
