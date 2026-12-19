//! Borderless badges, status pills, keycaps, brand mark slots, and interactive
//! agent target capsules (with optional independent default-star action).

use nsh_base::button;
use nsh_core::prelude::*;

use crate::{
    icons,
    theme::{NshTheme, mix_hsla, with_alpha},
};

/// Compact borderless semantic status badge (no status dot).
pub fn status_badge(label: impl Into<String>, color: Hsla) -> View {
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(2.5))
        .rounded_full()
        .bg(with_alpha(color, 0.15))
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(color),
        )
}

/// Semantic status pill with optional crisp colored dot and soft tonal wash.
pub fn status_pill(label: impl Into<String>, color: Hsla, show_dot: bool, theme: NshTheme) -> View {
    let mut pill = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(3.0))
        .rounded_full()
        .bg(theme.status_pill_bg(color));

    if show_dot {
        pill = pill.child(
            view()
                .size(px(6.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(color),
        );
    }

    pill.child(
        text(label.into())
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(color)
            .truncate(),
    )
}

/// Muted neutral pill (e.g. counts, protocol tags, read-only badges).
pub fn muted_pill(label: impl Into<String>, monospace: bool, theme: NshTheme) -> View {
    let mut t = text(label.into())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .tabular_nums()
        .text_color(theme.fg_secondary);
    if monospace {
        t = t.font_family(SharedString::from("monospace"));
    }
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(theme.segmented_track(true))
        .child(t)
}

/// Compact borderless keyboard shortcut keycap chip (`Esc`, `⌘K`, `Enter`).
pub fn keycap(label: impl Into<String>, theme: NshTheme) -> View {
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .min_w(px(20.0))
        .h(px(20.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(theme.keycap_bg())
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .font_family(SharedString::from("monospace"))
                .text_color(theme.fg_secondary),
        )
}

/// Fixed-size Tier 2 square tile hosting an Agent or model brand mark with a
/// subtle 1px inner hairline.
pub fn brand_mark_slot(
    identity: &str,
    is_model: bool,
    box_px: f32,
    logo_px: f32,
    theme: NshTheme,
) -> View {
    let logo = if is_model {
        icons::model_brand_logo(identity, logo_px, theme.fg, theme.fg_muted)
    } else {
        icons::agent_brand_logo(identity, false, logo_px, theme.fg, theme.fg_muted)
    };
    view()
        .size(px(box_px))
        .rounded(px((box_px * 0.28).clamp(5.0, 9.0)))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .child(logo)
}

/// Interactive Agent target capsule used across MCP / Skills / Prompts / Hooks /
/// Provider bindings.
///
/// Renders a brand mark + label toggle button, plus an optional sibling star
/// button for setting the default target without nesting interactive controls.
#[allow(clippy::too_many_arguments)]
pub fn agent_capsule(
    agent_identity: &str,
    label: impl Into<String>,
    enabled: bool,
    disabled: bool,
    is_default: Option<bool>,
    theme: NshTheme,
    on_toggle: impl Fn() + 'static,
    on_set_default: Option<Box<dyn Fn() + 'static>>,
) -> AnyElement {
    let base_bg = if enabled {
        mix_hsla(
            theme.surface_card,
            theme.primary,
            if theme.dark { 0.22 } else { 0.13 },
        )
    } else {
        theme.segmented_track(true)
    };
    let hover_bg = if enabled {
        mix_hsla(
            theme.surface_card,
            theme.primary,
            if theme.dark { 0.30 } else { 0.19 },
        )
    } else {
        mix_hsla(base_bg, theme.fg, if theme.dark { 0.08 } else { 0.05 })
    };
    let fg = if enabled { theme.fg } else { theme.fg_muted };
    let logo = icons::agent_brand_logo(agent_identity, false, 14.0, fg, fg);

    let toggle_btn = button()
        .disabled(disabled)
        .on_press(on_toggle)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(rgba(0x00000000))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(logo)
        .child(
            text(label.into())
                .text_size(px(11.5))
                .font_weight(if enabled {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .truncate(),
        );

    let mut capsule = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .rounded(px(8.0))
        .p(px(1.0))
        .bg(base_bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .child(toggle_btn);

    if let (Some(starred), Some(on_star)) = (is_default, on_set_default) {
        let star_color = if starred {
            theme.warning
        } else {
            theme.fg_muted
        };
        let star_icon = if starred {
            icons::star_filled()
        } else {
            icons::star()
        };
        let star_hover = theme.surface_hover;
        capsule = capsule.child(
            button()
                .disabled(disabled)
                .on_press(on_star)
                .size(px(24.0))
                .rounded(px(6.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .transition_colors()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(star_hover))
                .child(svg(star_icon).size(px(12.0)).text_color(star_color)),
        );
    }

    capsule.into_element()
}
