//! Shared classic Contact-Sheet card primitives (`card_box`, `contact_action_tile`,
//! warm card-styled `inset_group`), collapsible card headers, breadcrumb
//! navigation, and helper formatters for the Bot Right Inspector.

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    bridge::BotSpaceLocale,
    controls::{icon_btn, section_header, toggle_switch},
    icons,
    theme::{SpaceTheme, with_alpha},
};

/// Signature classic Vibex single-layer warm card container used across
/// `Activity`, `Library`, `Access`, `ItemDetail`, and `Room` inspector tabs.
pub(crate) fn card_box(theme: SpaceTheme) -> View {
    view()
        .w_full()
        .min_w(px(0.0))
        .p(px(13.0))
        .rounded(px(14.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .gap(px(9.0))
}

/// Classic Apple-Contacts / Telegram-Companion rounded quick action tile
/// rendered in a 4-column row beneath the Bot identity header.
#[allow(clippy::too_many_arguments)]
pub(crate) fn contact_action_tile(
    icon: ImageSrc,
    label: &str,
    fg: Hsla,
    bg_override: Option<Hsla>,
    badge_dot: Option<Hsla>,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let rest_bg = bg_override.unwrap_or(theme.surface_subtle);
    let hover_bg = if bg_override.is_some() {
        with_alpha(fg, 0.20)
    } else {
        theme.surface_hover
    };
    let label_fg = if bg_override.is_some() {
        fg
    } else {
        theme.fg_secondary
    };
    let mut tile = button()
        .on_press(on_press)
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .py(px(8.0))
        .px(px(6.0))
        .rounded(px(12.0))
        .bg(rest_bg)
        .border_1()
        .border_color(if bg_override.is_some() {
            with_alpha(fg, 0.26)
        } else {
            theme.border_subtle
        })
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.95))
        .child(svg(icon).size(px(15.0)).text_color(fg))
        .child(
            text(label.to_string())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(label_fg)
                .truncate(),
        );

    if let Some(dot) = badge_dot {
        tile = tile.child(
            view()
                .absolute()
                .top(px(6.0))
                .right(px(8.0))
                .size(px(6.0))
                .rounded_full()
                .bg(dot),
        );
    }

    tile
}

/// Collapsible section header used inside classic warm `card_box` containers
/// across Work-mode tabs (`Activity`, `Library`, `Access`).
pub(crate) fn card_section_header(
    title: &str,
    summary: Option<String>,
    expanded: bool,
    on_toggle: impl Fn() + 'static,
    trailing: Option<AnyElement>,
    theme: SpaceTheme,
) -> View {
    let mut left_btn = button()
        .on_press(on_toggle)
        .flex_1()
        .min_w(px(0.0))
        .h(px(24.0))
        .px(px(3.0))
        .rounded(px(6.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .child(section_header(title, theme));

    if let Some(summary_text) = summary.filter(|s| !s.trim().is_empty()) {
        left_btn = left_btn.child(
            text(summary_text)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    left_btn = left_btn.child(
        svg(if expanded {
            icons::chevron_down()
        } else {
            icons::chevron_right()
        })
        .size(px(11.0))
        .flex_shrink_0()
        .text_color(theme.fg_muted),
    );

    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(left_btn);

    if let Some(action) = trailing {
        row = row.child(view().flex_shrink_0().child(action));
    }

    row
}

/// Non-collapsible header for always-open `card_box` regions.
pub(crate) fn card_section_static_header(
    title: &str,
    summary: Option<String>,
    trailing: Option<AnyElement>,
    theme: SpaceTheme,
) -> View {
    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(22.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(section_header(title, theme));

    if let Some(summary_text) = summary.filter(|s| !s.trim().is_empty()) {
        left = left.child(
            text(summary_text)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(left);

    if let Some(action) = trailing {
        row = row.child(view().flex_shrink_0().child(action));
    }

    row
}

/// Single-layer warm `card_box`-styled inset group for Settings screens.
/// Matches the exact `14px` radius & `theme.surface_card` depth of classic cards.
pub(crate) fn inset_group(
    title: Option<&str>,
    foot: Option<&str>,
    rows_body: View,
    theme: SpaceTheme,
) -> View {
    let mut wrapper = view().w_full().min_w(px(0.0)).gap(px(6.0));
    if let Some(t) = title {
        wrapper = wrapper.child(
            view().w_full().px(px(6.0)).child(
                text(t.to_string())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            ),
        );
    }

    wrapper = wrapper.child(
        rows_body
            .w_full()
            .min_w(px(0.0))
            .rounded(px(14.0))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.border_subtle)
            .overflow_hidden(),
    );

    if let Some(f) = foot {
        wrapper = wrapper.child(
            view().w_full().px(px(6.0)).child(
                text(f.to_string())
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
            ),
        );
    }

    wrapper
}

/// 1px hairline divider inside an [`inset_group`], aligned to the row's text spine.
pub(crate) fn inset_divider(has_leading_icon: bool, theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .pl(px(if has_leading_icon { 36.0 } else { 12.0 }))
        .child(view().w_full().h(px(1.0)).bg(theme.border_subtle))
}

/// Single clickable navigation row inside an [`inset_group`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn inset_nav_row(
    icon: Option<ImageSrc>,
    title: &str,
    detail: Option<&str>,
    value: Option<String>,
    accent_dot: Option<Hsla>,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let mut row = button()
        .on_press(on_press)
        .w_full()
        .min_w(px(0.0))
        .min_h(px(40.0))
        .px(px(13.0))
        .py(px(8.5))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.opacity(0.88));

    if let Some(ic) = icon {
        row = row.child(
            view()
                .w(px(15.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(svg(ic).size(px(14.5)).text_color(theme.fg_muted)),
        );
    }

    let mut label_col = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                text(title.to_string())
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(when(
                move || accent_dot.is_some(),
                move || {
                    view()
                        .size(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(accent_dot.unwrap_or(theme.warning))
                },
            )),
    );
    if let Some(sub) = detail {
        label_col = label_col.child(
            text(sub.to_string())
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    row = row.child(label_col);

    if let Some(val) = value.filter(|v| !v.trim().is_empty()) {
        row = row.child(
            text(val)
                .max_w(px(124.0))
                .flex_shrink(1.0)
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    row.child(
        svg(icons::chevron_right())
            .size(px(13.0))
            .flex_shrink_0()
            .text_color(theme.fg_muted),
    )
}

/// Settings row with an inline toggle switch on the trailing edge and an optional
/// drill-in action when pressing the text area.
#[allow(clippy::too_many_arguments)]
pub(crate) fn inset_toggle_row(
    icon: Option<ImageSrc>,
    title: &str,
    detail: Option<&str>,
    value: Option<String>,
    checked: bool,
    accent: Hsla,
    theme: SpaceTheme,
    on_open: Option<Box<dyn Fn()>>,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    let mut left_inner = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0));

    if let Some(ic) = icon {
        left_inner = left_inner.child(
            view()
                .w(px(15.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(svg(ic).size(px(14.5)).text_color(theme.fg_muted)),
        );
    }

    let mut label_col = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
        text(title.to_string())
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    );
    if let Some(sub) = detail {
        label_col = label_col.child(
            text(sub.to_string())
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }
    left_inner = left_inner.child(label_col);

    if let Some(val) = value.filter(|v| !v.trim().is_empty()) {
        left_inner = left_inner.child(
            text(val)
                .max_w(px(92.0))
                .flex_shrink(1.0)
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let left_slot = if let Some(open_fn) = on_open {
        button()
            .on_press(open_fn)
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(40.0))
            .pl(px(13.0))
            .pr(px(6.0))
            .py(px(8.5))
            .flex_row()
            .items_center()
            .cursor_pointer()
            .transition_colors()
            .duration(120.0)
            .hover(move |s| s.bg(theme.surface_hover))
            .child(left_inner)
            .into_element()
    } else {
        view()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(40.0))
            .pl(px(13.0))
            .pr(px(6.0))
            .py(px(8.5))
            .flex_row()
            .items_center()
            .child(left_inner)
            .into_element()
    };

    view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .pr(px(13.0))
        .child(left_slot)
        .child(toggle_switch(checked, accent, theme, on_toggle))
}

/// Single action row (no chevron, e.g. Export or Copy Path) inside an [`inset_group`].
pub(crate) fn inset_action_row(
    icon: ImageSrc,
    title: &str,
    fg: Hsla,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .min_w(px(0.0))
        .min_h(px(40.0))
        .px(px(13.0))
        .py(px(8.5))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.opacity(0.88))
        .child(
            view()
                .w(px(15.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(svg(icon).size(px(14.5)).text_color(fg)),
        )
        .child(
            text(title.to_string())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
}

/// Top 46px sticky breadcrumb navigation bar for Settings root & drill-down subpages.
/// Reserves `pr(40px)` on the trailing edge to align cleanly with the persistent
/// inspector close button mounted by `lib.rs` at `top: 10px, right: 10px`.
pub(crate) fn breadcrumb_bar(
    bot_name: &str,
    settings_label: &str,
    subpage_title: Option<&str>,
    theme: SpaceTheme,
    on_back: impl Fn() + 'static,
    on_exit_to_work: impl Fn() + 'static,
    on_to_settings_root: impl Fn() + 'static,
) -> impl IntoElement {
    let mut nav = view()
        .w_full()
        .h(px(46.0))
        .flex_shrink_0()
        .pl(px(8.0))
        .pr(px(40.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .bg(theme.inspector_bg)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(icon_btn(
            icons::chevron_left(),
            26.0,
            14.5,
            theme.fg_secondary,
            theme.surface_hover,
            None,
            on_back,
        ))
        .child(
            button()
                .on_press(on_exit_to_work)
                .max_w(px(96.0))
                .px(px(5.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(bot_name.to_string())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .child(
            text("/")
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );

    if let Some(sub_title) = subpage_title {
        nav = nav
            .child(
                button()
                    .on_press(on_to_settings_root)
                    .flex_shrink_0()
                    .px(px(5.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(settings_label.to_string())
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(
                text("/")
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
            )
            .child(
                text(sub_title.to_string())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
            );
    } else {
        nav = nav.child(
            text(settings_label.to_string())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    }

    nav
}

/// Full-width subtle expand/collapse button used at the bottom of capped lists.
pub(crate) fn expand_list_toggle_btn(
    label: String,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .h(px(28.0))
        .rounded(px(9.0))
        .items_center()
        .justify_center()
        .bg(theme.surface_subtle)
        .cursor_pointer()
        .transition_colors()
        .duration(120.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

pub(crate) fn humanize_memory_journal_action(
    action: &str,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
) -> (&'static str, Hsla, Hsla) {
    match action.trim().to_ascii_lowercase().as_str() {
        "save" | "append" | "write" | "add" => (
            locale.tr("Saved", "已记住", "已記住"),
            with_alpha(theme.success, 0.13),
            theme.success,
        ),
        "forget" | "delete" | "remove" => (
            locale.tr("Forgotten", "已遗忘", "已遺忘"),
            with_alpha(theme.danger, 0.12),
            theme.danger,
        ),
        "readd_guard_divert" | "archive" | "divert" => (
            locale.tr("Archived", "已归档跳过", "已封存略過"),
            theme.surface_card,
            theme.fg_muted,
        ),
        "tidy" | "compact" | "dream" | "consolidate" => (
            locale.tr("Consolidated", "已整理", "已整理"),
            with_alpha(theme.primary, 0.13),
            theme.primary,
        ),
        "undo" => (
            locale.tr("Undone", "已撤销", "已復原"),
            theme.surface_card,
            theme.fg_muted,
        ),
        _ => (
            locale.tr("Updated", "已更新", "已更新"),
            theme.surface_card,
            theme.fg_secondary,
        ),
    }
}

pub(crate) fn clean_journal_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .unwrap_or(trimmed);
    stripped.trim().to_string()
}

pub(crate) fn shorten_display_path(path: &str) -> String {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("/home/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return format!("~/{tail}");
    }
    if let Some(rest) = trimmed.strip_prefix("/Users/")
        && let Some((_, tail)) = rest.split_once('/')
    {
        return format!("~/{tail}");
    }
    trimmed.to_string()
}

pub(crate) fn info_row(label: &str, value: String, theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(label.to_string())
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        )
        .child(
            text(value)
                .flex_shrink(1.0)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
}

pub fn styled_input(
    val: impl IntoReactive<String>,
    placeholder: &str,
    accent: Hsla,
    theme: SpaceTheme,
    multiline: bool,
    on_change: impl Fn(String) + 'static,
) -> impl IntoElement {
    let mut box_v = view()
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(theme.input_bg)
        .border_1()
        .border_color(theme.border);
    if multiline {
        box_v = box_v.min_h(px(68.0));
    }
    box_v.child(
        input()
            .w_full()
            .multiline(multiline)
            .value(val)
            .placeholder(placeholder)
            .placeholder_color(theme.fg_muted)
            .caret_color(accent)
            .text_size(px(12.5))
            .text_color(theme.fg)
            .on_change(move |s: &str| on_change(s.to_string())),
    )
}
