//! Three-tier tonal surface, hairline-framed card, centered workbench stage,
//! responsive 1-3 column grid, row, callout, empty-state, and skeleton
//! primitives.

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    controls::{attach_one_shot_reveal, take_pending_reveal, tonal_tooltip},
    icons,
    theme::{NshTheme, mix_hsla},
};

/// Grouped card plate (`card_surface` fill, 12px radius, subtle 1px hairline).
pub fn tonal_card(theme: NshTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
}

/// Nested tile sitting inside a [`tonal_card`] (`tile_surface` fill, 10px radius,
/// crisp 1px inner hairline).
pub fn tonal_tile(theme: NshTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .rounded(px(10.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border)
}

/// Interactive precision engineering card surface for workbench grids.
///
/// Uses Tier 1 `card_surface` framed by `card_border`, elevating cleanly to
/// `card_hover_bg` and `card_hover_border` on hover.
pub fn workbench_card(theme: NshTheme) -> View {
    let hover_bg = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    view()
        .flex_col()
        .w_full()
        .h_full()
        .rounded(px(14.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .transition_colors()
        .duration(140.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
}

/// Calm single-column grouped list container with inset hairline row dividers.
///
/// Ideal for installed resource management rows and settings-style option
/// lists where every row shares one coherent surface rather than floating in
/// separate bordered boxes.
pub fn grouped_list_card(rows: Vec<AnyElement>, inset_divider_px: f32, theme: NshTheme) -> View {
    let mut card = view()
        .flex_col()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden();

    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(
                view()
                    .w_full()
                    .pl(px(inset_divider_px))
                    .child(view().w_full().h(px(1.0)).bg(theme.divider_border)),
            );
        }
        card = card.child(row);
    }

    card
}

/// Clean section heading with inline muted tabular count, optional 1-line
/// subtitle, and optional trailing action (such as `See all >`).
pub fn section_heading(
    title: impl Into<String>,
    count: Option<String>,
    subtitle: Option<String>,
    trailing: Option<AnyElement>,
    theme: NshTheme,
) -> View {
    let mut title_line = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_baseline()
        .gap(px(7.0))
        .child(
            text(title.into())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(count_str) = count {
        title_line = title_line.child(
            text(count_str)
                .text_size(px(13.0))
                .font_weight(FontWeight::NORMAL)
                .tabular_nums()
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        );
    }

    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(3.0))
        .child(title_line);

    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        left = left.child(
            text(sub)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left);

    if let Some(act) = trailing {
        row = row.child(view().flex_shrink_0().child(act));
    }

    row
}

/// Quiet trailing `See all >` ghost button for section headers.
pub fn see_all_btn(
    label: impl Into<String>,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.surface_hover;
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .flex_shrink_0()
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            text(label.into())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .child(
            svg(icons::chevron_right())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .into_element()
}

/// Frameless centered icon alignment slot without an outer border or plate.
pub fn icon_tile(box_px: f32, _theme: NshTheme) -> View {
    view()
        .size(px(box_px))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
}

/// Centered reading-width workbench stage container.
///
/// Constrains content to `max_width_px` and centers it horizontally on wide
/// 2K/4K displays while smoothly filling narrow viewports with consistent
/// horizontal padding.
pub fn centered_stage(
    max_width_px: f32,
    horizontal_padding_px: f32,
    child: impl IntoElement,
) -> View {
    view().w_full().flex_row().justify_center().child(
        view()
            .w_full()
            .max_w(px(max_width_px))
            .px(px(horizontal_padding_px))
            .flex_col()
            .min_w(px(0.0))
            .child(child),
    )
}

/// Sticky breadcrumb detail header bar (`‹ Parent / Current` + right action
/// cluster) aligned to the centered workbench stage width.
#[allow(clippy::too_many_arguments)]
pub fn workbench_breadcrumb_bar(
    parent_label: impl Into<String>,
    current_label: impl Into<String>,
    current_badge: Option<AnyElement>,
    trailing_actions: Vec<AnyElement>,
    stage_max_width_px: f32,
    horizontal_padding_px: f32,
    theme: NshTheme,
    on_back: impl Fn() + 'static,
) -> View {
    let hover = theme.surface_hover;
    let back_btn = button()
        .on_press(on_back)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(28.0))
        .pl(px(4.0))
        .pr(px(8.0))
        .rounded(px(6.0))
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
            text(parent_label.into())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        );

    let mut crumb = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(back_btn)
        .child(
            text("/")
                .text_size(px(12.5))
                .text_color(theme.divider_border)
                .flex_shrink_0(),
        )
        .child(
            text(current_label.into())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(badge) = current_badge {
        crumb = crumb.child(view().flex_shrink_0().child(badge));
    }

    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    for act in trailing_actions {
        actions = actions.child(act);
    }

    view()
        .w_full()
        .min_h(px(48.0))
        .flex_shrink_0()
        .bg(theme.canvas_bg)
        .border_b_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            stage_max_width_px,
            horizontal_padding_px,
            view()
                .w_full()
                .min_h(px(48.0))
                .py(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(crumb)
                .child(actions),
        ))
}

/// Resolve the strict 1–3 column count for a workbench card grid given the
/// inner stage width in logical pixels.
///
/// Never exceeds 3 columns even on ultrawide displays.
#[inline]
pub fn card_grid_columns(available_width_px: f32) -> usize {
    if available_width_px < 640.0 {
        1
    } else if available_width_px < 940.0 {
        2
    } else {
        3
    }
}

/// Binds `slot` from an ambient [`crate::motion::CardGridReveal`] context onto
/// `target` so section headings, banners, and empty states participate cleanly
/// in the same entrance wave as cards.
pub fn bind_card_grid_reveal_slot(target: View, slot: usize) -> View {
    if let Some(crate::motion::CardGridReveal(reveal)) =
        use_context::<crate::motion::CardGridReveal>()
    {
        target.bind_motion(&reveal.slot_clamped(slot))
    } else {
        target
    }
}

/// Strict 1–3 column equal-width card grid built from stretched flex rows.
///
/// Pads partial trailing rows with empty flex spacers so every card retains
/// identical width and crisp column alignment. Every card participates in an
/// ambient [`crate::motion::CardGridReveal`] wave starting at slot `2` (after
/// header slot `0` and toolbar slot `1`).
pub fn card_grid(items: Vec<AnyElement>, columns: usize, gap_px: f32) -> View {
    card_grid_from(items, columns, gap_px, 2)
}

/// Like [`card_grid`], starting the ambient [`crate::motion::CardGridReveal`]
/// sequence at `start_slot` so multi-section pages cascade continuously from
/// top to bottom without leaving trailing cards unbound.
pub fn card_grid_from(
    items: Vec<AnyElement>,
    columns: usize,
    gap_px: f32,
    start_slot: usize,
) -> View {
    let cols = columns.clamp(1, 3);
    let card_reveal = use_context::<crate::motion::CardGridReveal>().map(|r| r.0);
    let mut grid = view().w_full().flex_col().gap(px(gap_px));
    let mut iter = items.into_iter();
    let mut card_index = 0_usize;

    loop {
        let mut row_items: Vec<AnyElement> = Vec::with_capacity(cols);
        for _ in 0..cols {
            if let Some(el) = iter.next() {
                row_items.push(el);
            } else {
                break;
            }
        }
        if row_items.is_empty() {
            break;
        }
        let missing = cols.saturating_sub(row_items.len());
        let mut row = view().w_full().flex_row().items_stretch().gap(px(gap_px));
        for item in row_items {
            let mut cell = view().flex_1().min_w(px(0.0)).child(item);
            if let Some(slot_motion) =
                card_reveal.map(|r| r.slot_clamped(start_slot.saturating_add(card_index)))
            {
                cell = cell.bind_motion(&slot_motion);
            }
            card_index += 1;
            row = row.child(cell);
        }
        for _ in 0..missing {
            row = row.child(view().flex_1().min_w(px(0.0)));
        }
        grid = grid.child(row);
    }

    grid
}

/// Cleanly collapse whitespace and clamp a card summary string to a target
/// visual-unit budget (`CJK`/fullwidth chars count as `2`, narrow chars as `1`)
/// so two-line card descriptions never clip vertically.
pub fn clamp_card_summary(raw: &str, max_visual_units: usize) -> String {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() || max_visual_units == 0 {
        return String::new();
    }

    let char_units = |ch: char| -> usize { if is_wide_visual_char(ch) { 2 } else { 1 } };

    let total_units: usize = normalized.chars().map(char_units).sum();
    if total_units <= max_visual_units {
        return normalized;
    }

    let budget = max_visual_units.saturating_sub(1);
    let mut units = 0usize;
    let mut last_fit_byte = 0usize;
    let mut last_space_byte = None;

    for (byte_idx, ch) in normalized.char_indices() {
        let w = char_units(ch);
        if units + w > budget {
            break;
        }
        units += w;
        last_fit_byte = byte_idx + ch.len_utf8();
        if ch == ' ' {
            last_space_byte = Some(byte_idx);
        }
    }

    let cut = match last_space_byte {
        Some(space_idx) if space_idx * 10 >= last_fit_byte * 6 => space_idx,
        _ => last_fit_byte,
    };

    let mut out = normalized[..cut]
        .trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':' | '，' | '。' | '、')
        })
        .to_string();
    if out.is_empty() {
        out = normalized[..last_fit_byte].trim_end().to_string();
    }
    out.push('…');
    out
}

#[inline]
fn is_wide_visual_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x2FFFD
    )
}

/// Grouped section card: optional header above a framed `card_surface` plate
/// (`rounded(12)`), containing rows separated by calm tonal spacing.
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

    let mut label_col = view()
        .flex_col()
        .gap(px(2.5))
        .min_w(px(0.0))
        .overflow_hidden();
    if !stacked {
        label_col = label_col.flex_1();
    }
    label_col = label_col.child(
        text(title_str)
            .w_full()
            .min_w(px(0.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg),
    );
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        label_col = label_col.child(
            text(desc)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(theme.fg_muted),
        );
    }

    let mut row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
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
        .min_w(px(0.0))
        .overflow_hidden()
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
/// on right). Enforces strict shrink + clip so long paths/URLs truncate cleanly
/// inside the right column without overlapping the left label.
pub fn kv_row(
    label: impl Into<String>,
    value: impl Into<String>,
    monospace_value: bool,
    theme: NshTheme,
) -> AnyElement {
    let val_str = value.into();
    let show_tip = val_str.chars().count() >= 24;
    let tip_text = val_str.clone();
    let mut val_text = text(val_str)
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .tabular_nums()
        .text_color(theme.fg)
        .truncate();
    if monospace_value {
        val_text = val_text.font_family(SharedString::from("monospace"));
    }

    let mut val_wrap = view()
        .min_w(px(0.0))
        .flex_1()
        .overflow_hidden()
        .flex_row()
        .justify_end()
        .child(val_text);
    if show_tip {
        val_wrap = val_wrap.tooltip(tonal_tooltip(tip_text, theme));
    }

    view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .child(
            text(label.into())
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        )
        .child(val_wrap)
        .into_element()
}

/// Soft tonal callout plate (info / warning / danger / success).
pub fn callout_banner(
    icon: ImageSrc,
    message: impl Into<String>,
    accent: Hsla,
    action: Option<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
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
                .overflow_hidden()
                .child(svg(icon).size(px(14.0)).flex_shrink_0().text_color(accent))
                .child(
                    text(message.into())
                        .flex_1()
                        .min_w(px(0.0))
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

/// Centered empty-state plate with framed icon tile, headline, optional detail,
/// and optional CTA element.
pub fn empty_state(
    icon: ImageSrc,
    title: impl Into<String>,
    description: Option<String>,
    action: Option<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut col = view()
        .w_full()
        .py(px(32.0))
        .px(px(24.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(icon_tile(36.0, theme).child(svg(icon).size(px(26.0)).text_color(theme.fg_muted)))
        .child(
            text(title.into())
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );

    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        col = col.child(
            text(desc)
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(theme.fg_muted)
                .max_w(px(400.0)),
        );
    }

    if let Some(act) = action {
        col = col.child(view().pt(px(6.0)).child(act));
    }

    col.into_element()
}

/// Restrained tonal skeleton placeholder bar with subtle breathing pulse for loading states.
pub fn skeleton_bar(width_px: Option<f32>, height_px: f32, theme: NshTheme) -> View {
    let base = mix_hsla(
        theme.card_surface,
        theme.fg,
        if theme.dark { 0.11 } else { 0.08 },
    );
    let mut bar = view()
        .h(px(height_px))
        .rounded(px((height_px * 0.5).min(8.0)))
        .bg(base);
    if !reduce_motion() {
        bar = bar.animation(KeyframeAnimation::new(Keyframes::Pulse).duration(1500.0));
    }
    if let Some(w) = width_px {
        bar = bar.w(px(w)).flex_shrink_0();
    } else {
        bar = bar.w_full();
    }
    bar
}
