//! Navigation, segmented controls, underline tab bars, rail items, and
//! breadcrumb headers.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    icons,
    theme::{NshTheme, with_alpha},
};

pub struct SegmentItem {
    pub label: String,
    pub icon: Option<ImageSrc>,
}

impl SegmentItem {
    pub fn text(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
        }
    }

    pub fn with_icon(label: impl Into<String>, icon: ImageSrc) -> Self {
        Self {
            label: label.into(),
            icon: Some(icon),
        }
    }
}

/// Borderless recessed segmented control with raised active tile.
#[allow(clippy::too_many_arguments)]
pub fn segmented_control(
    items: Vec<SegmentItem>,
    active_index: usize,
    on_card: bool,
    height_px: f32,
    disabled: bool,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let inner_h = (height_px - 4.0).max(18.0);
    let count = items.len();
    let active_idx = active_index.min(count.saturating_sub(1));
    let inactive_hover = with_alpha(theme.fg, if theme.dark { 0.055 } else { 0.04 });

    let mut labels_layer = view().flex_row().items_center().h(px(inner_h));

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_idx;
        let on_select = on_select.clone();
        let fg = if selected { theme.fg } else { theme.fg_muted };

        let mut seg = button()
            .disabled(disabled)
            .on_press(move || on_select(idx))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(inner_h))
            .px(px(10.0))
            .rounded(px(6.0))
            .flex_shrink_0()
            .bg(if selected {
                theme.surface_tile
            } else {
                rgba(0x00000000).into()
            });

        if selected {
            seg = seg.shadow_sm();
        } else {
            seg = seg
                .transition_colors()
                .duration(90.0)
                .ease_out()
                .hover(move |s| s.bg(inactive_hover));
        }
        if let Some(ic) = item.icon {
            seg = seg.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }
        seg = seg.child(
            text(item.label)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        );
        labels_layer = labels_layer.child(seg);
    }

    view()
        .relative()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(height_px))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(theme.segmented_track(on_card))
        .opacity(if disabled { 0.48 } else { 1.0 })
        .child(labels_layer)
        .into_element()
}

/// Tab descriptor for [`underline_tabs`] (used for Provider, Route Group, and
/// Model Gateway sub-tab strips).
pub struct UnderlineTabItem {
    pub label: String,
    pub icon: Option<ImageSrc>,
    pub badge: Option<String>,
}

impl UnderlineTabItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            badge: None,
        }
    }

    pub fn with_badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn with_icon(mut self, icon: ImageSrc) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// Borderless tonal tab strip with a pill-shaped bottom accent indicator bar
/// (zero 1px hairline borders).
pub fn underline_tabs(
    items: Vec<UnderlineTabItem>,
    active_index: usize,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let hover_bg = theme.surface_hover;
    let mut strip = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(4.0))
        .w_full();

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_index;
        let cb = on_select.clone();
        let fg = if selected { theme.fg } else { theme.fg_muted };
        let indicator_bg = if selected {
            theme.primary
        } else {
            rgba(0x00000000).into()
        };

        let mut content = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .h(px(30.0));

        if let Some(ic) = item.icon {
            content = content.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }
        content = content.child(
            text(item.label)
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .truncate(),
        );
        if let Some(badge) = item.badge {
            content = content.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(if selected {
                        with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
                    } else {
                        theme.segmented_track(false)
                    })
                    .child(
                        text(badge)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(if selected {
                                theme.primary
                            } else {
                                theme.fg_muted
                            }),
                    ),
            );
        }

        let tab_btn = button()
            .on_press(move || cb(idx))
            .flex_col()
            .items_center()
            .rounded(px(7.0))
            .flex_shrink_0()
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(content)
            .child(
                view()
                    .w(px(24.0))
                    .h(px(2.5))
                    .rounded_full()
                    .bg(indicator_bg),
            );

        strip = strip.child(tab_btn);
    }

    strip.into_element()
}

/// Engineering-style workbench underline tab bar for switching primary section
/// views (such as `Installed (N)` | `Browse Catalog`).
///
/// Inline-sized so it pairs cleanly with compact search and filter controls on
/// the right edge of a workbench toolbar, with a crisp 2px active bottom
/// indicator bar and optional tabular count badge.
pub fn workbench_underline_tabs(
    items: Vec<UnderlineTabItem>,
    active_index: usize,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.05 } else { 0.04 });
    let mut strip = view().flex_row().items_end().gap(px(4.0)).flex_shrink_0();

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_index;
        let cb = on_select.clone();
        let fg = if selected { theme.fg } else { theme.fg_muted };
        let indicator_bg = if selected {
            theme.primary
        } else {
            rgba(0x00000000).into()
        };

        let mut label_row = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .h(px(32.0));

        if let Some(ic) = item.icon {
            label_row = label_row.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }

        label_row = label_row.child(
            text(item.label)
                .text_size(px(13.0))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .truncate(),
        );

        if let Some(badge) = item.badge {
            label_row = label_row.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(if selected {
                        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.12 })
                    } else {
                        theme.tile_surface
                    })
                    .border_1()
                    .border_color(if selected {
                        with_alpha(theme.primary, 0.28)
                    } else {
                        theme.tile_border
                    })
                    .child(
                        text(badge)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(if selected {
                                theme.primary
                            } else {
                                theme.fg_muted
                            }),
                    ),
            );
        }

        let tab_btn = button()
            .on_press(move || cb(idx))
            .flex_col()
            .items_stretch()
            .rounded_t(px(7.0))
            .flex_shrink_0()
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(label_row)
            .child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .child(view().w_full().h(px(2.0)).rounded_full().bg(indicator_bg)),
            );

        strip = strip.child(tab_btn);
    }

    strip.into_element()
}

/// Sidebar / navigation rail row supporting both wide labeled mode and compact
/// collapsed icon-only mode (`compact = true`).
#[allow(clippy::too_many_arguments)]
pub fn nav_rail_item(
    icon: ImageSrc,
    label: impl Into<String>,
    active: bool,
    compact: bool,
    count_badge: Option<String>,
    status_dot: Option<Hsla>,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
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
    let fg = if active { theme.fg } else { theme.fg_secondary };
    let icon_fg = if active {
        theme.primary
    } else {
        theme.fg_muted
    };

    if compact {
        let mut item = button()
            .on_press(on_press)
            .relative()
            .size(px(34.0))
            .rounded(px(8.0))
            .bg(bg)
            .flex_row()
            .items_center()
            .justify_center()
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(svg(icon).size(px(16.0)).flex_shrink_0().text_color(icon_fg));

        if let Some(dot) = status_dot {
            item = item.child(
                view()
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .size(px(6.0))
                    .rounded_full()
                    .bg(dot),
            );
        }

        return item.into_element();
    }

    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .flex_1()
                .child(svg(icon).size(px(14.0)).flex_shrink_0().text_color(icon_fg))
                .child(
                    text(label.into())
                        .text_size(px(12.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(fg)
                        .truncate(),
                ),
        );

    if status_dot.is_some() || count_badge.is_some() {
        let mut trailing = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0();
        if let Some(dot) = status_dot {
            trailing = trailing.child(view().size(px(6.0)).rounded_full().bg(dot));
        }
        if let Some(count) = count_badge {
            trailing = trailing.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(theme.segmented_track(false))
                    .child(
                        text(count)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        row = row.child(trailing);
    }

    row.into_element()
}

/// Top breadcrumb header for nested workbench detail views (e.g.
/// `Providers > DeepSeek > Models`).
pub fn breadcrumb_header(
    segments: Vec<String>,
    trailing: Option<AnyElement>,
    theme: NshTheme,
    on_navigate: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_navigate = Arc::new(on_navigate);
    let hover = theme.surface_hover;
    let total = segments.len();

    let mut trail = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .min_w(px(0.0))
        .flex_1();

    for (idx, seg) in segments.into_iter().enumerate() {
        let is_last = idx + 1 == total;
        if idx > 0 {
            trail = trail.child(
                svg(icons::chevron_right())
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            );
        }
        if is_last {
            trail = trail.child(
                text(seg)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
            );
        } else {
            let cb = on_navigate.clone();
            trail = trail.child(
                button()
                    .on_press(move || cb(idx))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .flex_shrink_0()
                    .transition_colors()
                    .duration(100.0)
                    .ease_out()
                    .hover(move |s| s.bg(hover))
                    .child(
                        text(seg)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }
    }

    let mut header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(trail);

    if let Some(tr) = trailing {
        header = header.child(view().flex_shrink_0().child(tr));
    }

    header.into_element()
}
