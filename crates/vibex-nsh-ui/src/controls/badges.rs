//! Borderless badges, status pills, keycaps, brand mark slots, and interactive
//! agent target capsules (with optional independent default-star action).

use nsh_base::button;
use nsh_core::prelude::*;

use crate::{
    icons,
    theme::{NshTheme, with_alpha},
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

/// Frameless fixed-size alignment slot hosting an Agent or model brand mark
/// directly on the parent surface without an enclosing box or border.
pub fn brand_mark_slot(
    identity: &str,
    is_model: bool,
    box_px: f32,
    logo_px: f32,
    theme: NshTheme,
) -> View {
    let bare_px = (logo_px * 1.38).min(box_px * 0.90);
    let logo = if is_model {
        icons::model_brand_logo(identity, bare_px, theme.fg, theme.fg_muted)
    } else {
        icons::agent_brand_logo(identity, false, bare_px, theme.fg, theme.fg_muted)
    };
    view()
        .size(px(box_px))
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
        theme.capsule_active_bg()
    } else {
        theme.capsule_inactive_bg()
    };
    let hover_bg = if enabled {
        theme.capsule_active_hover_bg()
    } else {
        theme.capsule_inactive_hover_bg()
    };
    let border = if enabled {
        theme.capsule_active_border()
    } else {
        theme.control_border
    };
    let fg = if enabled {
        theme.capsule_active_fg()
    } else {
        theme.fg_muted
    };
    let logo = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .opacity(if enabled { 1.0 } else { 0.55 })
        .child(icons::agent_brand_logo(agent_identity, false, 14.0, fg, fg));

    let mut toggle_btn = button()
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
        .ease_out();
    if !disabled {
        toggle_btn = toggle_btn.hover(move |s| s.bg(hover_bg));
    }
    toggle_btn = toggle_btn.child(logo).child(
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
    if enabled && is_default.is_none() {
        toggle_btn = toggle_btn.child(
            svg(icons::check())
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(fg),
        );
    }

    let mut capsule = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .rounded(px(8.0))
        .bg(base_bg)
        .border_1()
        .border_color(border)
        .opacity(if disabled {
            if enabled { 0.65 } else { 0.48 }
        } else {
            1.0
        })
        .child(toggle_btn);

    if let (Some(starred), Some(on_star)) = (is_default, on_set_default) {
        let star_color = if starred {
            theme.warning
        } else if enabled {
            with_alpha(fg, 0.72)
        } else {
            theme.fg_muted
        };
        let star_icon = if starred {
            icons::star_filled()
        } else {
            icons::star()
        };
        let star_hover = if enabled {
            hover_bg
        } else {
            theme.surface_hover
        };
        let mut star_btn = button()
            .disabled(disabled)
            .on_press(on_star)
            .size(px(24.0))
            .mr(px(1.0))
            .rounded(px(6.0))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .justify_center()
            .transition_colors()
            .duration(110.0)
            .ease_out();
        if !disabled {
            star_btn = star_btn.hover(move |s| s.bg(star_hover));
        }
        capsule =
            capsule.child(star_btn.child(svg(star_icon).size(px(12.0)).text_color(star_color)));
    }

    capsule.into_element()
}
