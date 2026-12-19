//! Borderless tonal button primitives (`primary_btn`, `secondary_btn`,
//! `danger_btn`, `ghost_btn`, `icon_btn`, `spinning_icon_btn`).

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    icons,
    theme::{NshTheme, contrast_fg, mix_hsla, with_alpha},
};

/// Refined tinted accent CTA button for detail heroes and decision commits.
///
/// Uses a calm accent wash with crisp accent ink rather than a high-glare
/// solid slab, staying balanced across both monochrome and chromatic themes.
#[allow(clippy::too_many_arguments)]
pub fn accent_cta_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let fg = theme.accent_cta_fg();
    let bg = theme.accent_cta_bg();
    let hover = theme.accent_cta_hover_bg();
    let border = theme.accent_cta_border();
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(height_px))
        .px(px(14.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .border_1()
        .border_color(border)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

/// Flush-left quiet back button (`< Label`) for detail and sub-views.
pub fn quiet_back_btn(
    label: impl Into<String>,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.surface_hover;
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(28.0))
        .pl(px(4.0))
        .pr(px(9.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            svg(icons::chevron_left())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            text(label.into())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn primary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let fg = contrast_fg(theme.primary);
    let hover = mix_hsla(theme.primary, fg, 0.10);
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(height_px))
        .px(px(12.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(theme.primary)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn secondary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    elevated: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = if elevated {
        theme.tile_surface
    } else {
        theme.card_surface
    };
    let hover = mix_hsla(base_bg, theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let hover_border = theme.card_hover_border;
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(base_bg)
        .border_1()
        .border_color(theme.control_border)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover).border_color(hover_border))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(
            svg(ic)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        );
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    )
    .into_element()
}

/// Compact hairline-outlined action button for card headers and toolbars.
#[allow(clippy::too_many_arguments)]
pub fn outline_action_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover_bg = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.control_border)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(
            svg(ic)
                .size(px(12.5))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        );
    }
    btn.child(
        text(label.into())
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn danger_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    solid: bool,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let (bg, fg, hover) = if solid {
        let fg = contrast_fg(theme.danger);
        (theme.danger, fg, mix_hsla(theme.danger, fg, 0.12))
    } else {
        let base = with_alpha(theme.danger, if theme.dark { 0.16 } else { 0.11 });
        let hov = with_alpha(theme.danger, if theme.dark { 0.24 } else { 0.17 });
        (base, theme.danger, hov)
    };

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn ghost_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    active: bool,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = if active {
        theme.surface_active
    } else {
        rgba(0x00000000).into()
    };
    let hover = theme.surface_hover;
    let fg = if active { theme.fg } else { theme.fg_secondary };

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.85));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

pub fn icon_btn(
    icon: ImageSrc,
    size_px: f32,
    icon_px: f32,
    fg: Hsla,
    disabled: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.surface_hover;
    button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(size_px))
        .rounded(px(7.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .opacity(if disabled { 0.4 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.94).opacity(0.84))
        .child(svg(icon).size(px(icon_px)).flex_shrink_0().text_color(fg))
        .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn spinning_icon_btn(
    icon: ImageSrc,
    size_px: f32,
    icon_px: f32,
    fg: Hsla,
    spinning: bool,
    disabled: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.surface_hover;
    let mut glyph = svg(icon)
        .size(px(icon_px))
        .flex_shrink_0()
        .text_color(fg)
        .transition_opacity()
        .duration(180.0);
    if spinning && !reduce_motion() {
        glyph = glyph.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1100.0));
    }

    button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(size_px))
        .rounded(px(7.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.94).opacity(0.84))
        .child(glyph)
        .into_element()
}
