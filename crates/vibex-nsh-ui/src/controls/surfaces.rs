//! Borderless tonal surface, card, row, callout, empty-state, and skeleton
//! primitives.

use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    controls::{attach_one_shot_reveal, take_pending_reveal},
    theme::{NshTheme, mix_hsla},
};

/// Borderless grouped card plate (`surface_card` fill, 12px radius, zero outline).
pub fn tonal_card(theme: NshTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_card)
}

/// Borderless nested tile sitting inside a [`tonal_card`].
pub fn tonal_tile(theme: NshTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .rounded(px(10.0))
        .bg(theme.nested_tile_bg())
}

/// Borderless grouped section card: optional header above a solid `surface_card`
/// plate (`rounded(12)`), containing rows separated by calm tonal spacing.
pub fn section_card(
    title: Option<&str>,
    description: Option<&str>,
    trailing: Option<AnyElement>,
    rows: Vec<AnyElement>,
    theme: NshTheme,
) -> View {
    let mut section = view().flex_col().w_full().gap(px(8.0));

    if title.is_some() || trailing.is_some() {
        let mut header = view()
            .flex_row()
            .items_end()
            .justify_between()
            .w_full()
            .gap(px(12.0))
            .px(px(4.0));

        let mut left = view().flex_col().gap(px(2.0)).min_w(px(0.0)).flex_1();
        if let Some(t) = title {
            left = left.child(
                text(t.to_string())
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
        }
        if let Some(d) = description {
            left = left.child(
                text(d.to_string())
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(theme.fg_muted),
            );
        }
        header = header.child(left);
        if let Some(tr) = trailing {
            header = header.child(tr);
        }
        section = section.child(header);
    }

    let mut card = tonal_card(theme).p(px(6.0)).gap(px(2.0));
    for row in rows {
        card = card.child(row);
    }

    section.child(card)
}

/// One setting or configuration row inside a [`section_card`].
///
/// Adapts smoothly between inline (wide) and stacked (narrow) layouts and
/// paints a soft full-row highlight block when targeted by search.
#[allow(clippy::too_many_arguments)]
pub fn setting_row(
    title: impl Into<String>,
    description: Option<String>,
    control: AnyElement,
    stacked: bool,
    highlighted: bool,
    theme: NshTheme,
) -> AnyElement {
    let title_str = title.into();
    let row_bg = if highlighted {
        theme.search_highlight_bg()
    } else {
        rgba(0x00000000).into()
    };

    let mut label_col = view().flex_col().gap(px(2.5)).min_w(px(0.0));
    if !stacked {
        label_col = label_col.flex_1();
    }
    label_col = label_col.child(
        text(title_str)
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg),
    );
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        label_col = label_col.child(
            text(desc)
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(theme.fg_muted),
        );
    }

    let mut row = view()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(9.0))
        .bg(row_bg)
        .transition_colors()
        .duration(180.0)
        .ease_out();

    if highlighted && take_pending_reveal() {
        row = attach_one_shot_reveal(row);
    }

    if stacked {
        row = row
            .flex_col()
            .items_stretch()
            .gap(px(10.0))
            .child(label_col)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(control),
            );
    } else {
        row = row
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(label_col)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(8.0))
                    .child(control),
            );
    }

    row.into_element()
}

/// Full-width sub-block inside a [`section_card`] (for custom forms, previews,
/// or multi-line notices).
pub fn card_block(child: AnyElement, highlighted: bool, theme: NshTheme) -> AnyElement {
    let bg = if highlighted {
        theme.search_highlight_bg()
    } else {
        rgba(0x00000000).into()
    };
    let mut block = view()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(9.0))
        .bg(bg)
        .transition_colors()
        .duration(180.0)
        .ease_out();
    if highlighted && take_pending_reveal() {
        block = attach_one_shot_reveal(block);
    }
    block.child(child).into_element()
}

/// Compact key-value metadata row (`label` on left, monospace or regular `value`
/// on right).
pub fn kv_row(
    label: impl Into<String>,
    value: impl Into<String>,
    monospace_value: bool,
    theme: NshTheme,
) -> AnyElement {
    let mut val_text = text(value.into())
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .tabular_nums()
        .text_color(theme.fg)
        .truncate();
    if monospace_value {
        val_text = val_text.font_family(SharedString::from("monospace"));
    }

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .child(
            text(label.into())
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        )
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .flex_row()
                .justify_end()
                .child(val_text),
        )
        .into_element()
}

/// Soft tonal callout plate (info / warning / danger / success) with zero borders.
pub fn callout_banner(
    icon: ImageSrc,
    message: impl Into<String>,
    accent: Hsla,
    action: Option<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(theme.tinted_surface(accent))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .min_w(px(0.0))
                .flex_1()
                .child(svg(icon).size(px(14.0)).flex_shrink_0().text_color(accent))
                .child(
                    text(message.into())
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(theme.fg),
                ),
        );

    if let Some(act) = action {
        row = row.child(view().flex_shrink_0().child(act));
    }

    row.into_element()
}

/// Centered borderless empty-state plate with icon, headline, optional detail,
/// and optional CTA element.
pub fn empty_state(
    icon: ImageSrc,
    title: impl Into<String>,
    description: Option<String>,
    action: Option<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let badge_bg = mix_hsla(
        theme.surface_card,
        theme.fg,
        if theme.dark { 0.06 } else { 0.045 },
    );
    let mut col = view()
        .w_full()
        .py(px(28.0))
        .px(px(20.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            view()
                .size(px(36.0))
                .rounded(px(10.0))
                .bg(badge_bg)
                .flex_row()
                .items_center()
                .justify_center()
                .child(svg(icon).size(px(16.0)).text_color(theme.fg_muted)),
        )
        .child(
            text(title.into())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );

    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        col = col.child(
            text(desc)
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(theme.fg_muted)
                .max_w(px(360.0)),
        );
    }

    if let Some(act) = action {
        col = col.child(view().pt(px(4.0)).child(act));
    }

    col.into_element()
}

/// Restrained tonal skeleton placeholder bar for loading states.
pub fn skeleton_bar(width_px: Option<f32>, height_px: f32, theme: NshTheme) -> View {
    let base = mix_hsla(
        theme.surface_card,
        theme.fg,
        if theme.dark { 0.08 } else { 0.06 },
    );
    let mut bar = view()
        .h(px(height_px))
        .rounded(px((height_px * 0.5).min(8.0)))
        .bg(base);
    if let Some(w) = width_px {
        bar = bar.w(px(w)).flex_shrink_0();
    } else {
        bar = bar.w_full();
    }
    bar
}
