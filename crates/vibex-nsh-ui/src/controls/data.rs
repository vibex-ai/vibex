//! Data presentation and list management controls: pagination bar, filter chip
//! bar, sortable table header, and accessible reorder controls.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;

use crate::{
    controls::buttons::icon_btn,
    icons,
    locale::NshLocale,
    theme::{NshTheme, with_alpha},
};

/// Filter chip descriptor for [`filter_chip_bar`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterChipItem {
    pub id: String,
    pub label: String,
    pub count: Option<usize>,
}

impl FilterChipItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            count: None,
        }
    }

    pub fn with_count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }
}

/// Borderless horizontal filter chip bar (e.g. Skills/Prompts/Logs filtering).
pub fn filter_chip_bar(
    items: Vec<FilterChipItem>,
    active_id: &str,
    theme: NshTheme,
    on_select: impl Fn(String) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let mut row = view().flex_row().items_center().flex_wrap().gap(px(6.0));

    for item in items {
        let selected = item.id == active_id;
        let cb = on_select.clone();
        let id = item.id;
        let bg = if selected {
            with_alpha(theme.primary, if theme.dark { 0.20 } else { 0.13 })
        } else {
            theme.card_surface
        };
        let border = if selected {
            with_alpha(theme.primary, if theme.dark { 0.42 } else { 0.34 })
        } else {
            theme.control_border
        };
        let hover = if selected {
            with_alpha(theme.primary, if theme.dark { 0.28 } else { 0.19 })
        } else {
            theme.card_hover_bg
        };
        let hover_border = if selected {
            with_alpha(theme.primary, if theme.dark { 0.52 } else { 0.44 })
        } else {
            theme.card_hover_border
        };
        let fg = if selected {
            theme.primary
        } else {
            theme.fg_secondary
        };

        let mut chip = button()
            .on_press(move || cb(id.clone()))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover).border_color(hover_border))
            .child(
                text(item.label)
                    .text_size(px(11.5))
                    .font_weight(if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(fg)
                    .truncate(),
            );

        if let Some(count) = item.count {
            chip = chip.child(
                text(count.to_string())
                    .text_size(px(10.5))
                    .tabular_nums()
                    .text_color(if selected {
                        theme.primary
                    } else {
                        theme.fg_muted
                    }),
            );
        }

        row = row.child(chip);
    }

    row.into_element()
}

/// Refined tonal-accent horizontal filter chip bar.
///
/// Inactive chips rest quietly on the canvas (`fg_muted`, soft hover lift);
/// the active chip uses a calm tinted accent surface with a crisp 1px border
/// and `7px` concentric radius so toolbars stay cohesive across dark and light
/// themes without high-glare inverted capsules.
pub fn pill_filter_bar(
    items: Vec<FilterChipItem>,
    active_id: &str,
    theme: NshTheme,
    on_select: impl Fn(String) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let mut row = view().flex_row().items_center().flex_wrap().gap(px(4.0));

    for item in items {
        let selected = item.id == active_id;
        let cb = on_select.clone();
        let id = item.id;
        let bg: Hsla = if selected {
            theme.chip_active_bg()
        } else {
            rgba(0x00000000).into()
        };
        let border: Hsla = if selected {
            theme.chip_active_border()
        } else {
            rgba(0x00000000).into()
        };
        let hover = if selected {
            theme.chip_active_bg()
        } else {
            theme.surface_hover
        };
        let fg = if selected {
            theme.chip_active_fg()
        } else {
            theme.fg_muted
        };
        let count_fg = if selected {
            with_alpha(theme.chip_active_fg(), 0.78)
        } else {
            with_alpha(theme.fg_muted, 0.78)
        };

        let mut chip = button()
            .on_press(move || cb(id.clone()))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(
                text(item.label)
                    .text_size(px(12.0))
                    .font_weight(if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(fg)
                    .truncate(),
            );

        if let Some(count) = item.count {
            chip = chip.child(
                text(count.to_string())
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(count_fg),
            );
        }

        row = row.child(chip);
    }

    row.into_element()
}

/// One column in a hairline-divided [`facts_strip`].
pub struct FactItem {
    pub label: String,
    pub value: AnyElement,
}

impl FactItem {
    pub fn text(
        label: impl Into<String>,
        value: impl Into<String>,
        monospace: bool,
        theme: NshTheme,
    ) -> Self {
        let mut t = text(value.into())
            .w_full()
            .min_w(px(0.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(theme.fg)
            .truncate();
        if monospace {
            t = t.font_family(SharedString::from("monospace"));
        }
        Self {
            label: label.into(),
            value: t.into_element(),
        }
    }

    pub fn custom(label: impl Into<String>, value: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            value: value.into_element(),
        }
    }
}

/// Horizontal hairline-bounded metadata facts strip for detail pages.
///
/// Displays 3–5 concise key facts separated by subtle vertical hairlines
/// directly on the canvas ground, avoiding outer card box clutter.
pub fn facts_strip(items: Vec<FactItem>, theme: NshTheme) -> AnyElement {
    let mut row = view()
        .w_full()
        .py(px(13.0))
        .border_t_1()
        .border_b_1()
        .border_color(theme.divider_border)
        .flex_row()
        .flex_wrap()
        .items_start()
        .gap(px(0.0));

    for (idx, item) in items.into_iter().enumerate() {
        let mut cell = view()
            .flex_1()
            .min_w(px(132.0))
            .overflow_hidden()
            .flex_col()
            .gap(px(4.0))
            .pr(px(16.0));
        if idx > 0 {
            cell = cell
                .pl(px(16.0))
                .border_l_1()
                .border_color(theme.divider_border);
        }
        cell = cell
            .child(
                text(item.label)
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            )
            .child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(item.value),
            );
        row = row.child(cell);
    }

    row.into_element()
}

/// Compact borderless pagination bar (`Prev`, `Page X / Y`, `Next`, plus
/// optional total-items summary).
#[allow(clippy::too_many_arguments)]
pub fn pagination_bar(
    page: usize,
    total_pages: usize,
    total_items: Option<usize>,
    locale: NshLocale,
    theme: NshTheme,
    on_page: impl Fn(usize) + 'static,
) -> AnyElement {
    let total_pages = total_pages.max(1);
    let current = page.clamp(1, total_pages);
    let can_prev = current > 1;
    let can_next = current < total_pages;
    let on_page = Arc::new(on_page);
    let on_prev = on_page.clone();
    let on_next = on_page;

    let mut left = view().flex_row().items_center().gap(px(8.0));
    if let Some(total) = total_items {
        left = left.child(
            text(locale.tr_fmt(
                "{n} items",
                "共 {n} 项",
                "共 {n} 項",
                &[("n", total.to_string())],
            ))
            .text_size(px(11.5))
            .tabular_nums()
            .text_color(theme.fg_muted),
        );
    }

    let page_label = locale.tr_fmt(
        "Page {cur} / {total}",
        "第 {cur} / {total} 页",
        "第 {cur} / {total} 頁",
        &[
            ("cur", current.to_string()),
            ("total", total_pages.to_string()),
        ],
    );

    let controls = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(icon_btn(
            icons::chevron_left(),
            26.0,
            12.0,
            theme.fg_secondary,
            !can_prev,
            theme,
            move || on_prev(current.saturating_sub(1).max(1)),
        ))
        .child(
            view()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(theme.segmented_track(false))
                .child(
                    text(page_label)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_secondary),
                ),
        )
        .child(icon_btn(
            icons::chevron_right(),
            26.0,
            12.0,
            theme.fg_secondary,
            !can_next,
            theme,
            move || on_next((current + 1).min(total_pages)),
        ));

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left)
        .child(controls)
        .into_element()
}

/// Sort direction for [`sortable_table_header`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// Column descriptor for [`sortable_table_header`].
#[derive(Clone, Debug)]
pub struct TableColumn {
    pub key: String,
    pub label: String,
    pub width_px: Option<f32>,
    pub align_right: bool,
    pub sortable: bool,
}

impl TableColumn {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            width_px: None,
            align_right: false,
            sortable: false,
        }
    }

    pub fn width(mut self, width_px: f32) -> Self {
        self.width_px = Some(width_px);
        self
    }

    pub fn align_right(mut self) -> Self {
        self.align_right = true;
        self
    }

    pub fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }
}

/// Borderless tonal table header band with clickable sortable column toggles.
pub fn sortable_table_header(
    columns: Vec<TableColumn>,
    active_sort: Option<(&str, SortDirection)>,
    theme: NshTheme,
    on_sort: impl Fn(String, SortDirection) + 'static,
) -> AnyElement {
    let on_sort = Arc::new(on_sort);
    let hover = theme.surface_hover;

    let mut header = view()
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .bg(theme.table_header_bg())
        .flex_row()
        .items_center()
        .gap(px(8.0));

    for col in columns {
        let active_dir = active_sort.and_then(|(k, d)| (k == col.key).then_some(d));
        let fg = if active_dir.is_some() {
            theme.fg
        } else {
            theme.fg_muted
        };

        let mut cell = view()
            .flex_row()
            .items_center()
            .min_w(px(0.0))
            .overflow_hidden();
        if let Some(w) = col.width_px {
            cell = cell.w(px(w)).flex_shrink_0();
        } else {
            cell = cell.flex_1();
        }
        if col.align_right {
            cell = cell.justify_end();
        }

        if col.sortable {
            let cb = on_sort.clone();
            let key = col.key;
            let next_dir = active_dir
                .map(SortDirection::toggle)
                .unwrap_or(SortDirection::Desc);
            let sort_icon = match active_dir {
                Some(SortDirection::Asc) => icons::arrow_up(),
                Some(SortDirection::Desc) => icons::arrow_down(),
                None => icons::arrow_up_down(),
            };
            let btn = button()
                .on_press(move || cb(key.clone(), next_dir))
                .flex_row()
                .items_center()
                .min_w(px(0.0))
                .overflow_hidden()
                .gap(px(4.0))
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .transition_colors()
                .duration(100.0)
                .ease_out()
                .hover(move |s| s.bg(hover))
                .child(
                    text(col.label)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .truncate(),
                )
                .child(svg(sort_icon).size(px(12.0)).flex_shrink_0().text_color(
                    if active_dir.is_some() {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                ));
            cell = cell.child(btn);
        } else {
            cell = cell.child(
                text(col.label)
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .truncate(),
            );
        }

        header = header.child(cell);
    }

    header.into_element()
}

/// Accessible row reorder controls (optional grip indicator + Move Up / Move
/// Down buttons) for route rules, fallback targets, and provider ordering.
#[allow(clippy::too_many_arguments)]
pub fn reorder_controls(
    can_move_up: bool,
    can_move_down: bool,
    show_grip: bool,
    theme: NshTheme,
    on_move_up: impl Fn() + 'static,
    on_move_down: impl Fn() + 'static,
) -> AnyElement {
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .flex_shrink_0();
    if show_grip {
        row = row.child(
            view()
                .size(px(20.0))
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    svg(icons::grip_vertical())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );
    }
    row.child(icon_btn(
        icons::arrow_up(),
        24.0,
        12.0,
        theme.fg_secondary,
        !can_move_up,
        theme,
        on_move_up,
    ))
    .child(icon_btn(
        icons::arrow_down(),
        24.0,
        12.0,
        theme.fg_secondary,
        !can_move_down,
        theme,
        on_move_down,
    ))
    .into_element()
}
