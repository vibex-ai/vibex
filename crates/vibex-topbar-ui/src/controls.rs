//! Reusable 100%-borderless tonal color-block NSH primitives shared across
//! Global Search, Remote Instances, and Mobile Device Pairing.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    icons,
    theme::{TopbarTheme, contrast_fg, mix_hsla, with_alpha},
};

/// Borderless grouped card plate (`surface_card` tonal shift, 12px radius, zero outline).
pub fn tonal_card(theme: TopbarTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.card_bg())
}

/// Borderless nested tile sitting inside a `tonal_card`.
pub fn tonal_tile(theme: TopbarTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .rounded(px(10.0))
        .bg(theme.tile_bg())
}

/// Borderless elevated tooltip card passed to `.tooltip(...)`.
pub fn tonal_tooltip(message: impl Into<String>, theme: TopbarTheme) -> View {
    view()
        .max_w(px(300.0))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_elevated)
        .shadow_md()
        .child(
            text(message.into())
                .text_size(px(11.0))
                .text_color(theme.fg),
        )
}

/// Semantic status pill with crisp colored dot and soft tonal wash (zero border).
pub fn status_pill(
    label: impl Into<String>,
    color: Hsla,
    show_dot: bool,
    theme: TopbarTheme,
) -> View {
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
            .text_color(color)
            .truncate(),
    )
}

/// Compact borderless neutral badge (for counts, transport tags like SSH/WSL, etc.).
pub fn neutral_badge(label: impl Into<String>, on_card: bool, theme: TopbarTheme) -> View {
    let bg = if on_card {
        theme.segmented_track(true)
    } else {
        theme.card_bg()
    };
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(theme.fg_secondary)
                .truncate(),
        )
}

/// Borderless tonal keyboard shortcut keycap chip (e.g. `⌘K`, `Esc`).
pub fn keycap(label: impl Into<String>, theme: TopbarTheme) -> View {
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(20.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(theme.keycap_bg())
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

/// Primary decision CTA button (solid accent fill, zero border).
pub fn primary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let bg = theme.primary;
    let hover = mix_hsla(
        bg,
        if theme.dark {
            rgb(0xFFFFFF).into()
        } else {
            rgb(0x000000).into()
        },
        0.10,
    );
    let fg = contrast_fg(bg);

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
        .bg(bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.86));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.5)).flex_shrink_0().text_color(fg));
    }

    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
}

/// Solid borderless tonal secondary button.
///
/// Pass `on_card = true` when placed inside a `tonal_card` so it steps up to
/// `tile_bg`; pass `on_card = false` directly on `shell_bg` so it uses `card_bg`.
#[allow(clippy::too_many_arguments)]
pub fn secondary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    on_card: bool,
    height_px: f32,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let base_bg = if on_card {
        theme.tile_bg()
    } else {
        theme.card_bg()
    };
    let hover = mix_hsla(base_bg, theme.fg, if theme.dark { 0.08 } else { 0.055 });

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(height_px))
        .px(px(11.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(base_bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.84));

    if let Some(ic) = icon {
        btn = btn.child(
            svg(ic)
                .size(px(13.5))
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
}

/// Destructive CTA button (solid danger fill or soft danger tint).
pub fn danger_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    solid: bool,
    disabled: bool,
    height_px: f32,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let (bg, hover, fg) = if solid {
        let fg = contrast_fg(theme.danger);
        let hover = mix_hsla(theme.danger, rgb(0x000000).into(), 0.10);
        (theme.danger, hover, fg)
    } else {
        let bg = theme.status_pill_bg(theme.danger);
        let hover = with_alpha(theme.danger, if theme.dark { 0.25 } else { 0.18 });
        (bg, hover, theme.danger)
    };

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(height_px))
        .px(px(11.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.84));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.5)).flex_shrink_0().text_color(fg));
    }

    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
}

/// Low-emphasis ghost button for quiet utility actions.
pub fn ghost_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    active: bool,
    disabled: bool,
    height_px: f32,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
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
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.82));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.0)).flex_shrink_0().text_color(fg));
    }

    btn.child(
        text(label.into())
            .text_size(px(11.5))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate(),
    )
}

/// Compact square borderless icon button (back, close, docs help, copy, refresh).
#[allow(clippy::too_many_arguments)]
pub fn icon_btn(
    icon: ImageSrc,
    box_px: f32,
    icon_px: f32,
    fg: Hsla,
    base_bg: Option<Hsla>,
    disabled: bool,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let hover = theme.surface_hover;
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(box_px))
        .flex_shrink_0()
        .rounded(px(8.0))
        .items_center()
        .justify_center()
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.82));

    if let Some(bg) = base_bg {
        btn = btn.bg(bg);
    }

    btn.child(svg(icon).size(px(icon_px)).flex_shrink_0().text_color(fg))
}

/// One segment item for [`segmented_control`].
pub struct SegmentOption {
    pub label: String,
    pub badge: Option<String>,
    pub icon: Option<ImageSrc>,
}

/// Borderless tonal segmented control (recessed track with spring-animated sliding thumb).
///
/// Works reliably even when `disabled = true` (no broken disabled tab visuals).
#[allow(clippy::too_many_arguments)]
pub fn segmented_control(
    options: Vec<SegmentOption>,
    active_index: usize,
    on_card: bool,
    full_width: bool,
    disabled: bool,
    height_px: f32,
    theme: TopbarTheme,
    on_select: impl Fn(usize) + 'static,
) -> View {
    let on_select = Arc::new(on_select);
    let inner_h = (height_px - 4.0).max(20.0);
    let count = options.len();
    let fingerprint =
        vibex_nsh_ui::segment_labels_fingerprint(options.iter().map(|opt| opt.label.as_str()));
    let slide = vibex_nsh_ui::SegmentedSlideState::new(
        format!("topbar:seg:{fingerprint}"),
        count,
        active_index,
    );
    let active_idx = slide.active_idx();
    let active_ref = slide.active_ref();

    let mut track = view()
        .role(AccessibilityRole::Tablist)
        .relative()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .h(px(height_px))
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(theme.segmented_track(on_card))
        .opacity(if disabled { 0.60 } else { 1.0 });

    if full_width {
        track = track.w_full();
    } else {
        track = track.flex_shrink_0();
    }

    if let Some(indicator) = slide.indicator(2.0, inner_h, 7.0, theme.tile_bg()) {
        track = track.child(indicator.shadow_sm());
    }

    for (idx, opt) in options.into_iter().enumerate() {
        let selected = idx == active_idx;
        let on_select = on_select.clone();
        let record_press = slide.press_recorder(idx);
        let fg = if selected { theme.fg } else { theme.fg_muted };

        let mut seg = button()
            .role(AccessibilityRole::Tab)
            .selected(selected)
            .disabled(disabled)
            .on_layout(slide.layout_recorder(idx))
            .on_press(move || {
                if !disabled {
                    record_press();
                    on_select(idx);
                }
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(inner_h))
            .px(px(10.0))
            .rounded(px(7.0))
            .overflow_hidden()
            .bg(rgba(0x00000000));

        if full_width {
            seg = seg.flex_1().min_w(px(0.0));
        } else {
            seg = seg.flex_shrink_0();
        }

        if selected {
            seg = seg.element_ref(&active_ref);
        } else if !disabled {
            let hover_bg = theme.surface_hover;
            seg = seg
                .transition_colors()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.opacity(0.86));
        }

        if let Some(ic) = opt.icon {
            seg = seg.child(svg(ic).size(px(13.0)).flex_shrink_0().text_color(fg));
        }

        seg = seg.child(
            text(opt.label)
                .flex_shrink_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .truncate(),
        );

        if let Some(badge) = opt.badge {
            let badge_bg = if selected {
                theme.status_pill_bg(theme.primary)
            } else {
                theme.surface_subtle
            };
            let badge_fg = if selected {
                theme.primary
            } else {
                theme.fg_muted
            };
            seg = seg.child(
                view()
                    .flex_shrink_0()
                    .px(px(5.5))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(badge_bg)
                    .child(
                        text(badge)
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(badge_fg),
                    ),
            );
        }

        track = track.child(seg);
    }

    track
}

/// Borderless tonal pill switch toggle.
pub fn tonal_switch(
    checked: bool,
    disabled: bool,
    theme: TopbarTheme,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let track_bg = if checked {
        theme.primary
    } else if theme.is_frosted_shell() {
        with_alpha(theme.fg, if theme.dark { 0.24 } else { 0.20 })
    } else if theme.dark {
        mix_hsla(theme.card_bg(), theme.fg, 0.16)
    } else {
        mix_hsla(theme.card_bg(), theme.fg, 0.14)
    };
    let thumb_bg = if checked {
        contrast_fg(theme.primary)
    } else {
        rgb(0xFFFFFF).into()
    };

    let mut sw = button()
        .disabled(disabled)
        .on_press(move || {
            if !disabled {
                on_toggle(!checked);
            }
        })
        .w(px(34.0))
        .h(px(20.0))
        .p(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .bg(track_bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .child(
            view()
                .size(px(16.0))
                .rounded_full()
                .bg(thumb_bg)
                .shadow_sm(),
        );
    sw = if checked {
        sw.justify_end()
    } else {
        sw.justify_start()
    };
    sw
}

/// Borderless semantic banner plate for inline errors, warnings, or progress.
pub fn tonal_banner(
    icon: ImageSrc,
    accent: Hsla,
    message: String,
    dismiss_label: Option<&'static str>,
    theme: TopbarTheme,
    on_dismiss: Option<Arc<dyn Fn() + Send + Sync>>,
) -> View {
    let mut row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .w_full()
        .px(px(11.0))
        .py(px(8.5))
        .rounded(px(10.0))
        .bg(theme.tinted_plate(accent))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(
                    view()
                        .pt(px(1.5))
                        .flex_shrink_0()
                        .child(svg(icon).size(px(14.0)).text_color(accent)),
                )
                .child(
                    text(message)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg),
                ),
        );

    if let Some(cb) = on_dismiss {
        let mut close_btn = icon_btn(
            icons::x_mark(),
            22.0,
            12.0,
            theme.fg_secondary,
            None,
            false,
            theme,
            move || cb(),
        );
        if let Some(tip) = dismiss_label {
            close_btn = close_btn.tooltip(tonal_tooltip(tip, theme));
        }
        row = row.child(close_btn);
    }

    row
}

/// Quiet uppercase-style section heading with optional count pill.
pub fn section_heading(title: impl Into<String>, count: Option<usize>, theme: TopbarTheme) -> View {
    let mut row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .w_full()
        .px(px(4.0))
        .py(px(2.0))
        .child(
            text(title.into())
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        );

    if let Some(n) = count {
        row = row.child(neutral_badge(n.to_string(), false, theme));
    }

    row
}

/// Render a single-line text string with case-insensitive match highlights using
/// soft borderless primary-tinted pills.
pub fn highlighted_inline_text(
    source: &str,
    ranges: &[(usize, usize)],
    font_size: f32,
    weight: FontWeight,
    base_color: Hsla,
    theme: TopbarTheme,
) -> View {
    if ranges.is_empty() {
        return view().flex_1().min_w(px(0.0)).overflow_hidden().child(
            text(source.to_string())
                .text_size(px(font_size))
                .font_weight(weight)
                .text_color(base_color)
                .truncate(),
        );
    }

    let hl_bg = with_alpha(theme.primary, if theme.dark { 0.28 } else { 0.15 });
    let mut row = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .overflow_hidden();

    let mut cursor = 0usize;
    let len = source.len();
    for &(start, end) in ranges {
        let start = start.min(len);
        let end = end.min(len);
        if start < cursor
            || start >= end
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
        {
            continue;
        }
        if start > cursor {
            row = row.child(
                text(source[cursor..start].to_string())
                    .flex_shrink_0()
                    .text_size(px(font_size))
                    .font_weight(weight)
                    .text_color(base_color),
            );
        }
        row = row.child(
            view()
                .flex_shrink_0()
                .px(px(2.5))
                .rounded(px(4.0))
                .bg(hl_bg)
                .child(
                    text(source[start..end].to_string())
                        .text_size(px(font_size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.primary),
                ),
        );
        cursor = end;
    }

    if cursor < len {
        row = row.child(
            text(source[cursor..].to_string())
                .min_w(px(0.0))
                .text_size(px(font_size))
                .font_weight(weight)
                .text_color(base_color)
                .truncate(),
        );
    }

    row
}

/// Borderless icon-badge square used in connection rows, search rows, and headers.
pub fn icon_badge(icon: ImageSrc, size_px: f32, icon_px: f32, bg: Hsla, fg: Hsla) -> View {
    view()
        .size(px(size_px))
        .rounded(px(8.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(bg)
        .child(svg(icon).size(px(icon_px)).flex_shrink_0().text_color(fg))
}

/// Borderless centered empty state with icon badge, title, and muted description.
pub fn empty_state(
    icon: ImageSrc,
    title: impl Into<String>,
    description: Option<String>,
    theme: TopbarTheme,
) -> View {
    let mut col = view()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .w_full()
        .py(px(32.0))
        .px(px(20.0))
        .child(icon_badge(
            icon,
            40.0,
            20.0,
            theme.card_bg(),
            theme.fg_muted,
        ))
        .child(
            text(title.into())
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .text_center(),
        );

    if let Some(desc) = description {
        col = col.child(
            text(desc)
                .max_w(px(340.0))
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .text_center(),
        );
    }

    col
}

/// Tonal pagination bar (prev, page indicator pills, next) for device lists.
pub fn pagination_bar(
    current_page: usize,
    total_pages: usize,
    prev_label: &'static str,
    next_label: &'static str,
    theme: TopbarTheme,
    on_select: impl Fn(usize) + 'static,
) -> View {
    let on_select = Arc::new(on_select);
    let can_prev = current_page > 1;
    let can_next = current_page < total_pages;

    let mut row = view()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .w_full()
        .pt(px(4.0));

    let on_prev = on_select.clone();
    row = row.child(
        icon_btn(
            icons::chevron_left(),
            26.0,
            14.0,
            theme.fg_secondary,
            None,
            !can_prev,
            theme,
            move || {
                if can_prev {
                    on_prev(current_page.saturating_sub(1));
                }
            },
        )
        .tooltip(tonal_tooltip(prev_label, theme)),
    );

    for page in 1..=total_pages {
        let active = page == current_page;
        let on_page = on_select.clone();
        let bg = if active {
            theme.card_bg()
        } else {
            rgba(0x00000000).into()
        };
        let fg = if active { theme.fg } else { theme.fg_muted };
        let hover = if active { bg } else { theme.surface_hover };
        row = row.child(
            button()
                .on_press(move || on_page(page))
                .min_w(px(26.0))
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .bg(bg)
                .transition_all()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(hover))
                .child(
                    text(page.to_string())
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .tabular_nums()
                        .text_color(fg),
                ),
        );
    }

    let on_next = on_select;
    row = row.child(
        icon_btn(
            icons::chevron_right(),
            26.0,
            14.0,
            theme.fg_secondary,
            None,
            !can_next,
            theme,
            move || {
                if can_next {
                    on_next(current_page + 1);
                }
            },
        )
        .tooltip(tonal_tooltip(next_label, theme)),
    );

    row
}
