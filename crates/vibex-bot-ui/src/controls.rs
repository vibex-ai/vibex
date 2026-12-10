//! Tactile, motion-rich NSH controls shared across the Bot Space surfaces.

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::ScheduledTaskSchedule;

use crate::{
    bridge::BotSpaceLocale,
    theme::{SpaceTheme, contrast_fg},
};

/// Spring-animated native-style toggle switch.
pub fn toggle_switch(
    checked: bool,
    accent: Hsla,
    theme: SpaceTheme,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    let track_bg = if checked { accent } else { theme.pill_track };
    let thumb_bg = if checked {
        contrast_fg(accent)
    } else {
        theme.surface_elevated
    };
    let thumb_x = if checked { 16.0 } else { 0.0 };

    button()
        .on_press(on_toggle)
        .w(px(38.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .bg(track_bg)
        .border_1()
        .border_color(if checked { accent } else { theme.border })
        .cursor_pointer()
        .transition_all()
        .duration(180.0)
        .ease_out()
        .active(|s| s.scale(0.95))
        .child(
            view()
                .size(px(16.0))
                .rounded_full()
                .bg(thumb_bg)
                .shadow_xs()
                .translate_x(px(thumb_x))
                .transition_all()
                .duration(220.0)
                .ease_spring(Spring::default()),
        )
}

/// Crisp circular/rounded icon button with soft hover lift and active press scale.
pub fn icon_btn(
    icon: ImageSrc,
    box_px: f32,
    icon_px: f32,
    fg: Hsla,
    hover_bg: Hsla,
    fill_bg: Option<Hsla>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let mut btn = button()
        .on_press(on_press)
        .size(px(box_px))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .transition_all()
        .duration(140.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.92).opacity(0.8));

    if let Some(bg) = fill_bg {
        btn = btn.bg(bg);
    }

    btn.child(svg(icon).size(px(icon_px)).text_color(fg))
}

/// Soft elevated pill action button.
pub fn pill_button(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    bg: Hsla,
    hover_bg: Hsla,
    fg: Hsla,
    border: Option<Hsla>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_str = label.into();
    let mut btn = button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(11.0))
        .h(px(28.0))
        .rounded_full()
        .bg(bg)
        .cursor_pointer()
        .transition_all()
        .duration(140.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.96));

    if let Some(b) = border {
        btn = btn.border_1().border_color(b);
    }

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.0)).text_color(fg));
    }

    btn.child(
        text(label_str)
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
}

/// Primary gradient button with soft shadow, tactile press feedback, and theme-safe foreground ink.
pub fn gradient_button(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    from: Hsla,
    to: Hsla,
    fg: Hsla,
    disabled: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_str = label.into();
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(14.0))
        .h(px(32.0))
        .rounded_full()
        .bg_linear_to_br()
        .gradient_from(from)
        .gradient_to(to)
        .shadow_sm()
        .cursor_pointer()
        .transition_all()
        .duration(150.0)
        .ease_out()
        .hover(|s| s.opacity(0.92).shadow_md())
        .active(|s| s.scale(0.96))
        .disabled_style(|s| s.opacity(0.42));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).text_color(fg));
    }

    btn.child(
        text(label_str)
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg),
    )
}

/// Compact pill segmented control (e.g., Details | Library | Computer).
pub fn segmented_tabs(
    items: &[(&'static str, usize)],
    active: usize,
    theme: SpaceTheme,
    on_select: impl Fn(usize) + Clone + 'static,
) -> impl IntoElement {
    let mut track = view()
        .w_full()
        .flex_row()
        .items_center()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded(px(10.0))
        .bg(theme.pill_track)
        .border_1()
        .border_color(theme.border_subtle);

    for &(label, idx) in items {
        let is_active = idx == active;
        let on_sel = on_select.clone();
        let mut tab = button()
            .on_press(move || on_sel(idx))
            .flex_1()
            .h(px(26.0))
            .rounded(px(7.5))
            .items_center()
            .justify_center()
            .cursor_pointer()
            .transition_all()
            .duration(160.0)
            .ease_out()
            .active(|s| s.scale(0.97));

        if is_active {
            tab = tab
                .bg(theme.surface_elevated)
                .shadow_xs()
                .border_1()
                .border_color(theme.border_subtle);
        } else {
            tab = tab.hover(move |s| s.bg(theme.surface_hover));
        }

        tab = tab.child(
            text(label)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if is_active { theme.fg } else { theme.fg_muted }),
        );
        track = track.child(tab);
    }

    track
}

/// Subtle uppercase section eyebrow label.
pub fn section_header(title: &str, theme: SpaceTheme) -> impl IntoElement {
    text(title.to_uppercase())
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg_muted)
}

/// Selectable rounded choice chip (mascot species, reply style, autonomy, schedule preset).
pub fn choice_pill(
    label: impl Into<String>,
    selected: bool,
    accent: Hsla,
    soft_tint: Hsla,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_str = label.into();
    let mut btn = button()
        .on_press(on_press)
        .px(px(10.0))
        .h(px(26.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .border_1()
        .transition_all()
        .duration(140.0)
        .ease_out()
        .active(|s| s.scale(0.95));

    if selected {
        btn = btn.bg(soft_tint).border_color(accent);
    } else {
        btn = btn
            .bg(theme.surface_subtle)
            .border_color(theme.border_subtle)
            .hover(move |s| s.bg(theme.surface_hover));
    }

    btn.child(
        text(label_str)
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected { accent } else { theme.fg_secondary }),
    )
}

/// Small tinted pill badge.
pub fn badge_pill(label: impl Into<String>, bg: Hsla, fg: Hsla) -> impl IntoElement {
    view()
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .items_center()
        .justify_center()
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg),
        )
}

/// Formats epoch milliseconds as local `HH:MM`.
pub fn format_time_hm(ts_ms: i64) -> String {
    if let Some(utc) = chrono::DateTime::from_timestamp_millis(ts_ms) {
        return utc
            .with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string();
    }
    let secs = (ts_ms / 1000).rem_euclid(86_400);
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    format!("{hours:02}:{mins:02}")
}

/// Human-friendly schedule summary for a Bot Routine.
pub fn format_schedule_label(schedule: &ScheduledTaskSchedule, locale: BotSpaceLocale) -> String {
    match schedule {
        ScheduledTaskSchedule::Interval(iv) => {
            if iv.every_seconds % 3600 == 0 {
                let h = iv.every_seconds / 3600;
                if h == 1 {
                    locale.tr("Every hour", "每小时", "每小時").to_string()
                } else {
                    locale.tr_fmt(
                        "Every {hours}h",
                        "每 {hours} 小时",
                        "每 {hours} 小時",
                        &[("hours", h.to_string())],
                    )
                }
            } else {
                let m = (iv.every_seconds / 60).max(1);
                locale.tr_fmt(
                    "Every {minutes}m",
                    "每 {minutes} 分钟",
                    "每 {minutes} 分鐘",
                    &[("minutes", m.to_string())],
                )
            }
        }
        ScheduledTaskSchedule::Daily(d) => {
            let h = d.local_time_minutes / 60;
            let m = d.local_time_minutes % 60;
            locale.tr_fmt(
                "Daily {time}",
                "每天 {time}",
                "每天 {time}",
                &[("time", format!("{h:02}:{m:02}"))],
            )
        }
        ScheduledTaskSchedule::OneShot(_) => {
            locale.tr("One-shot", "单次执行", "單次執行").to_string()
        }
    }
}

/// Compact human-readable byte size.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::format_time_hm;

    #[test]
    fn format_time_hm_uses_local_timezone() {
        let ts_ms = 1_775_802_600_000_i64;
        let expected = chrono::DateTime::from_timestamp_millis(ts_ms)
            .expect("valid timestamp")
            .with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string();
        assert_eq!(format_time_hm(ts_ms), expected);
    }
}
