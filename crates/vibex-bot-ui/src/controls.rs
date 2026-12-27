//! Tactile, motion-rich NSH controls shared across the Bot Space surfaces.

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{BotRecord, ScheduledTaskSchedule};
use vibex_ui::bot_avatar::{
    PresetAvatarSpec, gallery_preset_for_avatar, gallery_presets, is_generic_bot_description,
    preset_bot_bio_for_locale,
};

use crate::{
    bridge::BotSpaceLocale,
    theme::{SpaceTheme, contrast_fg},
};

fn locale_tag(locale: BotSpaceLocale) -> &'static str {
    match locale {
        BotSpaceLocale::ZhCn => "zh-CN",
        BotSpaceLocale::ZhTw => "zh-TW",
        _ => "en",
    }
}

/// Returns the tailored localized bio for a curated preset Bot avatar.
pub fn preset_bot_bio(preset: &PresetAvatarSpec, locale: BotSpaceLocale) -> &'static str {
    preset_bot_bio_for_locale(preset, locale_tag(locale))
}

/// Resolves the user-facing bio for a Bot.
///
/// - Custom user-written descriptions and template descriptions are preserved verbatim.
/// - Blank or legacy `"Persistent engineering Bot"` descriptions automatically resolve
///   to the matching preset silhouette's tailored bio in `locale` (or a sample-name
///   match / Orb fallback for non-silhouette avatars).
/// - If a Bot was created via a non-localized API with an English preset bio verbatim,
///   localize it to `locale` so Chinese/English users both see natural copy.
pub fn resolved_bot_description(bot: &BotRecord, locale: BotSpaceLocale) -> String {
    let trimmed = bot.description.trim();
    if !is_generic_bot_description(trimmed) {
        if let Some(matched_preset) = gallery_presets()
            .into_iter()
            .find(|p| trimmed == p.bio_en || trimmed == p.bio_zh_cn || trimmed == p.bio_zh_tw)
        {
            return preset_bot_bio(&matched_preset, locale).to_string();
        }
        return trimmed.to_string();
    }

    let name_trimmed = bot.name.trim();
    let preset = gallery_preset_for_avatar(&bot.avatar)
        .or_else(|| {
            gallery_presets().into_iter().find(|p| {
                p.sample_names_zh.contains(&name_trimmed)
                    || p.sample_names_en
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(name_trimmed))
            })
        })
        .or_else(|| gallery_presets().into_iter().next())
        .expect("gallery_presets must be non-empty");
    preset_bot_bio(&preset, locale).to_string()
}

/// Resolves a remote peer Bot's user-facing description into localized copy
/// instead of leaking generic English fallback text (`Persistent engineering Bot`).
pub fn resolved_peer_bot_description(
    description: &str,
    name: &str,
    avatar: &vibex_core::BotAvatar,
    locale: BotSpaceLocale,
) -> String {
    let trimmed = description.trim();
    if !is_generic_bot_description(trimmed) {
        if let Some(matched_preset) = gallery_presets()
            .into_iter()
            .find(|p| trimmed == p.bio_en || trimmed == p.bio_zh_cn || trimmed == p.bio_zh_tw)
        {
            return preset_bot_bio(&matched_preset, locale).to_string();
        }
        return trimmed.to_string();
    }
    let name_trimmed = name.trim();
    if let Some(preset) = gallery_preset_for_avatar(avatar).or_else(|| {
        gallery_presets().into_iter().find(|p| {
            p.sample_names_zh.contains(&name_trimmed)
                || p.sample_names_en
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name_trimmed))
        })
    }) {
        return preset_bot_bio(&preset, locale).to_string();
    }
    locale.tr("Remote Bot", "远程 Bot", "遠端 Bot").to_string()
}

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
        .p(px(3.0))
        .rounded_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .bg(track_bg)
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

/// Soft borderless solid-fill pill action button.
pub fn pill_button(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    bg: Hsla,
    hover_bg: Hsla,
    fg: Hsla,
    _border: Option<Hsla>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_str = label.into();
    let mut btn = button()
        .on_press(on_press)
        .max_w_full()
        .min_w(px(0.0))
        .flex_shrink_0()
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

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.0)).flex_shrink_0().text_color(fg));
    }

    btn.child(
        text(label_str)
            .min_w(px(0.0))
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

/// Compact borderless solid-fill segmented control (e.g., Details | Library | Computer)
/// with a spring-animated sliding thumb behind the tab labels.
pub fn segmented_tabs(
    items: &[(&'static str, usize)],
    active: usize,
    theme: SpaceTheme,
    on_select: impl Fn(usize) + Clone + 'static,
) -> impl IntoElement {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use nsh_core::{
        animation::{KeyframeTiming, MotionChannel, MotionSpec},
        geometry::Points,
    };

    type PendingBotSlide = (u64, usize, f32, f32, Instant);
    type SegmentRects = Rc<RefCell<Vec<Option<(f32, f32)>>>>;

    const SLIDE_WINDOW: Duration = Duration::from_millis(500);

    thread_local! {
        static LAST_BOT_SEGMENT_SLIDE: RefCell<Option<PendingBotSlide>> =
            const { RefCell::new(None) };
    }

    let mut key_hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &(label, idx) in items {
        for byte in label.as_bytes() {
            key_hash ^= u64::from(*byte);
            key_hash = key_hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        key_hash ^= idx as u64;
        key_hash = key_hash.wrapping_mul(0x0000_0100_0000_01b3);
    }

    let active_pos = items.iter().position(|&(_, idx)| idx == active);
    let entering = LAST_BOT_SEGMENT_SLIDE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let &(recorded_key, to_idx, delta_x, scale_x, at) = guard.as_ref()?;
        if at.elapsed() > SLIDE_WINDOW {
            *guard = None;
            return None;
        }
        if recorded_key == key_hash && to_idx == active {
            *guard = None;
            return Some((delta_x, scale_x));
        }
        None
    });

    let active_ref = element_ref();
    let rects: SegmentRects = Rc::new(RefCell::new(vec![None; items.len()]));

    let mut track = view()
        .role(AccessibilityRole::Tablist)
        .relative()
        .w_full()
        .flex_row()
        .items_center()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded(px(10.0))
        .bg(theme.pill_track);

    if active_pos.is_some() {
        let mut indicator = view()
            .absolute()
            .top(px(3.0))
            .h(px(26.0))
            .rounded(px(7.5))
            .bg(theme.surface_elevated)
            .shadow_xs()
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .follow(Some(active_ref));

        if let Some((delta_x, scale_x)) = entering
            && !reduce_motion()
        {
            let mut spec = MotionSpec::new(KeyframeTiming::new(280.0))
                .spring(Spring::new(280.0).damping_ratio(0.85))
                .values(MotionChannel::TranslateX, [delta_x, 0.0]);
            if (scale_x - 1.0).abs() > 0.005 {
                spec = spec.values(MotionChannel::ScaleX, [scale_x, 1.0]);
            }
            let slide_motion = motion().entering(spec);
            indicator = indicator.bind_motion(&slide_motion);
        }
        track = track.child(indicator);
    }

    for (pos, &(label, idx)) in items.iter().enumerate() {
        let is_active = idx == active;
        let on_sel = on_select.clone();
        let rects_layout = rects.clone();
        let rects_press = rects.clone();

        let mut tab = button()
            .role(AccessibilityRole::Tab)
            .selected(is_active)
            .on_layout(move |bounds: &Bounds<Points>| {
                if let Some(slot) = rects_layout.borrow_mut().get_mut(pos) {
                    *slot = Some((bounds.origin.x.0, bounds.size.width.0));
                }
            })
            .on_press(move || {
                if let Some(old_pos) = active_pos
                    && old_pos != pos
                {
                    let rects = rects_press.borrow();
                    if let (Some(Some((ox, ow))), Some(Some((nx, nw)))) =
                        (rects.get(old_pos), rects.get(pos))
                        && *ow > 0.5
                        && *nw > 0.5
                    {
                        let delta_x = (ox + ow * 0.5) - (nx + nw * 0.5);
                        let scale_x = (ow / nw).clamp(0.25, 4.0);
                        if delta_x.abs() > 0.5 || (scale_x - 1.0).abs() > 0.005 {
                            LAST_BOT_SEGMENT_SLIDE.with(|slot| {
                                *slot.borrow_mut() =
                                    Some((key_hash, idx, delta_x, scale_x, Instant::now()));
                            });
                        }
                    }
                }
                on_sel(idx);
            })
            .flex_1()
            .h(px(26.0))
            .rounded(px(7.5))
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(rgba(0x00000000));

        if is_active {
            tab = tab.element_ref(&active_ref);
        } else {
            tab = tab
                .transition_colors()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .active(|s| s.scale(0.97));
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

/// Selectable borderless rounded choice chip (reply style, autonomy, schedule preset).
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
        .transition_all()
        .duration(140.0)
        .ease_out()
        .active(|s| s.scale(0.95));

    if selected {
        btn = btn.bg(soft_tint);
    } else {
        btn = btn
            .bg(theme.surface_subtle)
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

/// Formats a compact sidebar relative timestamp (`now` / `2m` / `3h` /
/// `Yesterday` / `3d` / `MM/DD`) relative to `now_ms`.
pub fn format_short_relative_time(ts_ms: i64, now_ms: i64, locale: BotSpaceLocale) -> String {
    use chrono::Datelike as _;

    if ts_ms <= 0 {
        return String::new();
    }
    let diff_secs = (now_ms - ts_ms) / 1000;
    if diff_secs < 60 {
        return locale.tr("now", "刚刚", "剛剛").to_string();
    }
    if diff_secs < 3600 {
        return format!("{}m", diff_secs / 60);
    }
    if diff_secs < 24 * 3600 {
        return format!("{}h", diff_secs / 3600);
    }
    if let (Some(dt), Some(now_dt)) = (
        chrono::DateTime::from_timestamp_millis(ts_ms).map(|u| u.with_timezone(&chrono::Local)),
        chrono::DateTime::from_timestamp_millis(now_ms).map(|u| u.with_timezone(&chrono::Local)),
    ) {
        let dt_date = dt.date_naive();
        let now_date = now_dt.date_naive();
        if now_date.pred_opt() == Some(dt_date) {
            return locale.tr("Yesterday", "昨天", "昨天").to_string();
        }
        let days = diff_secs / 86_400;
        if days < 30 {
            return format!("{days}d");
        }
        if dt_date.year() == now_date.year() {
            return dt.format("%m/%d").to_string();
        }
        return dt.format("%Y/%m").to_string();
    }
    if diff_secs < 48 * 3600 {
        return locale.tr("Yesterday", "昨天", "昨天").to_string();
    }
    format!("{}d", diff_secs / 86_400)
}

/// Formats a historical session timestamp relative to `now_ms` in local time.
pub fn format_session_timestamp(ts_ms: i64, now_ms: i64, locale: BotSpaceLocale) -> String {
    use chrono::Datelike as _;

    let (Some(dt), Some(now_dt)) = (
        chrono::DateTime::from_timestamp_millis(ts_ms).map(|u| u.with_timezone(&chrono::Local)),
        chrono::DateTime::from_timestamp_millis(now_ms).map(|u| u.with_timezone(&chrono::Local)),
    ) else {
        return format_time_hm(ts_ms);
    };

    let dt_date = dt.date_naive();
    let now_date = now_dt.date_naive();
    if dt_date == now_date {
        return dt.format("%H:%M").to_string();
    }
    if now_date.pred_opt() == Some(dt_date) {
        return locale.tr_fmt(
            "Yesterday {time}",
            "昨天 {time}",
            "昨天 {time}",
            &[("time", dt.format("%H:%M").to_string())],
        );
    }
    if dt_date.year() == now_date.year() {
        return dt.format("%m-%d %H:%M").to_string();
    }
    dt.format("%Y-%m-%d").to_string()
}

/// Formats a session message count concisely for the active locale.
pub fn format_message_count(count: usize, locale: BotSpaceLocale) -> String {
    match count {
        0 => locale.tr("No messages", "暂无消息", "暫無訊息").to_string(),
        1 => locale.tr("1 message", "1 条消息", "1 則訊息").to_string(),
        n => locale.tr_fmt(
            "{count} messages",
            "{count} 条消息",
            "{count} 則訊息",
            &[("count", n.to_string())],
        ),
    }
}

pub fn is_default_bot_home_title(title: &str, bot_name: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let bot_trimmed = bot_name.trim();
    if !bot_trimmed.is_empty() {
        let expected_home = format!("{bot_trimmed} Home");
        let expected_topic = format!("{bot_trimmed} Topic");
        if trimmed.eq_ignore_ascii_case(&expected_home)
            || trimmed.eq_ignore_ascii_case(&expected_topic)
        {
            return true;
        }
    }
    trimmed.eq_ignore_ascii_case("home") || trimmed.eq_ignore_ascii_case("topic")
}

/// Resolves a concise single-line display title for a Bot direct topic in the
/// sidebar tree and chat top bar.
pub fn direct_topic_display_title(
    summary: &vibex_core::BotHomeSessionSummary,
    bot_name: &str,
    locale: BotSpaceLocale,
) -> String {
    let trimmed_title = summary.title.trim();
    if !is_default_bot_home_title(trimmed_title, bot_name)
        && !vibex_core::is_internal_provenance_envelope_text(trimmed_title)
    {
        return trimmed_title.to_string();
    }
    if summary.is_home {
        return locale.tr("Main", "主话题", "主話題").to_string();
    }
    if let Some(preview) = summary
        .preview
        .as_deref()
        .and_then(vibex_core::sanitize_bot_preview_text)
    {
        return preview;
    }
    locale.tr("New session", "新会话", "新會話").to_string()
}

/// Resolves `(primary_label, optional_secondary_preview)` for a Bot home session row.
pub fn home_session_display_label(
    summary: &vibex_core::BotHomeSessionSummary,
    bot_name: &str,
    locale: BotSpaceLocale,
) -> (String, Option<String>) {
    let trimmed_title = summary.title.trim();
    let custom_title = (!is_default_bot_home_title(trimmed_title, bot_name)
        && !vibex_core::is_internal_provenance_envelope_text(trimmed_title))
    .then_some(trimmed_title);
    let preview = summary
        .preview
        .as_deref()
        .and_then(vibex_core::sanitize_bot_preview_text);

    match (custom_title, preview) {
        (Some(title), Some(prev)) if title != prev => (title.to_string(), Some(prev)),
        (Some(title), _) => (title.to_string(), None),
        (None, Some(prev)) => (prev, None),
        (None, None) => {
            let fallback = if summary.message_count == 0 {
                locale.tr("Empty chat", "空白会话", "空白會話")
            } else {
                locale.tr("Previous chat", "历史会话", "歷史會話")
            };
            (fallback.to_string(), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use vibex_core::{AgentSessionState, BotHomeSessionSummary, BotId, VibexSessionId};

    use super::{
        direct_topic_display_title, format_message_count, format_session_timestamp,
        format_short_relative_time, format_time_hm, home_session_display_label,
    };
    use crate::bridge::BotSpaceLocale;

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

    #[test]
    fn format_session_timestamp_handles_same_day_yesterday_and_older() {
        let now_ms = 1_775_802_600_000_i64;
        let same_day = now_ms - 10 * 60 * 1000;
        let same_day_str = format_session_timestamp(same_day, now_ms, BotSpaceLocale::En);
        assert_eq!(same_day_str, format_time_hm(same_day));

        let yesterday = now_ms - 24 * 60 * 60 * 1000;
        let yesterday_en = format_session_timestamp(yesterday, now_ms, BotSpaceLocale::En);
        assert!(yesterday_en.starts_with("Yesterday "));
        let yesterday_zh = format_session_timestamp(yesterday, now_ms, BotSpaceLocale::ZhCn);
        assert!(yesterday_zh.starts_with("昨天 "));

        let older_year = now_ms - 400 * 24 * 60 * 60 * 1000;
        let older_str = format_session_timestamp(older_year, now_ms, BotSpaceLocale::En);
        assert_eq!(older_str.len(), 10);
        assert_eq!(&older_str[4..5], "-");
    }

    #[test]
    fn format_short_relative_time_formats_compact_buckets() {
        let now_ms = 1_775_820_000_000_i64;
        assert_eq!(
            format_short_relative_time(0, now_ms, BotSpaceLocale::En),
            ""
        );
        assert_eq!(
            format_short_relative_time(now_ms - 15_000, now_ms, BotSpaceLocale::En),
            "now"
        );
        assert_eq!(
            format_short_relative_time(now_ms - 15_000, now_ms, BotSpaceLocale::ZhCn),
            "刚刚"
        );
        assert_eq!(
            format_short_relative_time(now_ms - 5 * 60 * 1000, now_ms, BotSpaceLocale::En),
            "5m"
        );
        assert_eq!(
            format_short_relative_time(now_ms - 3 * 3600 * 1000, now_ms, BotSpaceLocale::ZhCn),
            "3h"
        );
        assert_eq!(
            format_short_relative_time(now_ms - 25 * 3600 * 1000, now_ms, BotSpaceLocale::En),
            "Yesterday"
        );
        assert_eq!(
            format_short_relative_time(now_ms - 25 * 3600 * 1000, now_ms, BotSpaceLocale::ZhCn),
            "昨天"
        );
        assert_eq!(
            format_short_relative_time(now_ms - 4 * 86_400 * 1000, now_ms, BotSpaceLocale::En),
            "4d"
        );
    }

    #[test]
    fn format_message_count_localizes_zero_one_and_many() {
        assert_eq!(format_message_count(0, BotSpaceLocale::En), "No messages");
        assert_eq!(format_message_count(1, BotSpaceLocale::En), "1 message");
        assert_eq!(format_message_count(42, BotSpaceLocale::En), "42 messages");
        assert_eq!(format_message_count(0, BotSpaceLocale::ZhCn), "暂无消息");
        assert_eq!(format_message_count(1, BotSpaceLocale::ZhCn), "1 条消息");
        assert_eq!(format_message_count(12, BotSpaceLocale::ZhTw), "12 則訊息");
    }

    #[test]
    fn home_session_display_label_prefers_custom_title_and_preview_with_fallback() {
        let mut summary = BotHomeSessionSummary {
            bot_id: BotId::new(),
            session_id: VibexSessionId::new(),
            is_home: false,
            title: "Nova Home".to_string(),
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 5,
            preview: Some("Help me debug SQLite WAL locking".to_string()),
            created_at_ms: 1000,
            updated_at_ms: 2000,
            archived_at_ms: None,
            pending_context_reset_at_ms: None,
        };
        // Generic "{bot_name} Home" title is hidden in favor of message preview.
        assert_eq!(
            home_session_display_label(&summary, "Nova", BotSpaceLocale::En),
            ("Help me debug SQLite WAL locking".to_string(), None)
        );

        // Custom title is primary and preview becomes secondary snippet.
        summary.title = "WAL Investigation".to_string();
        assert_eq!(
            home_session_display_label(&summary, "Nova", BotSpaceLocale::En),
            (
                "WAL Investigation".to_string(),
                Some("Help me debug SQLite WAL locking".to_string())
            )
        );

        // Empty session with default title falls back to localized empty label.
        summary.title = "Nova Home".to_string();
        summary.preview = None;
        summary.message_count = 0;
        assert_eq!(
            home_session_display_label(&summary, "Nova", BotSpaceLocale::ZhCn),
            ("空白会话".to_string(), None)
        );

        // Topic display title localizes default Main vs sub-topic names cleanly.
        summary.is_home = true;
        assert_eq!(
            direct_topic_display_title(&summary, "Nova", BotSpaceLocale::ZhCn),
            "主话题"
        );
        summary.is_home = false;
        summary.title = "Nova Topic".to_string();
        assert_eq!(
            direct_topic_display_title(&summary, "Nova", BotSpaceLocale::En),
            "New session"
        );
        assert_eq!(
            direct_topic_display_title(&summary, "Nova", BotSpaceLocale::ZhCn),
            "新会话"
        );

        // Internal system provenance envelopes and [[QUIET]] must never leak
        // as topic titles or secondary previews.
        summary.title =
            "[From GitHub:vibex-ai/vibex (stillmoon) · github_steward_event · authority=info_only]"
                .to_string();
        summary.preview = Some("[[QUIET]]".to_string());
        summary.message_count = 0;
        assert_eq!(
            direct_topic_display_title(&summary, "Nova", BotSpaceLocale::En),
            "New session"
        );
        assert_eq!(
            home_session_display_label(&summary, "Nova", BotSpaceLocale::En),
            ("Empty chat".to_string(), None)
        );
    }
}
