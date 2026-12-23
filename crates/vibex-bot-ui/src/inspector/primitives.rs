//! Shared classic Contact-Sheet card primitives, contact action tiles, and
//! helper formatters for the Bot Right Inspector.

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    bridge::BotSpaceLocale,
    theme::{SpaceTheme, with_alpha},
};

/// Signature classic Vibex single-layer warm card container used across
/// `Details`, `Library`, `Computer`, `ItemDetail`, and `Room` inspector tabs.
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

/// Subtle uppercase/muted eyebrow heading above grouped cards when helpful.
pub(crate) fn inspector_group_eyebrow(label: &str, theme: SpaceTheme) -> impl IntoElement {
    view().w_full().pt(px(2.0)).px(px(2.0)).child(
        text(label.to_string())
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
    )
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
    val: String,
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
