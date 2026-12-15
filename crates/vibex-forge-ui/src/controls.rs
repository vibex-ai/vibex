//! Restrained, native-feeling desktop NSH controls and localized label helpers
//! for the Vibex Repo Hub.

use std::sync::Arc;

use nsh_base::{button, text_view};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{ChangeRequestState, CheckRollupState};
use vibex_ui::RepoHubTab;

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubLocale},
    icons,
    theme::{ForgeTheme, contrast_fg, with_alpha},
};

/// Primary decision CTA (use at most once per decision area).
pub fn primary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let text_str = label.into();
    let bg = theme.primary;
    let hover = theme.primary_hover;
    let fg = theme.primary_fg;
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.86));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).text_color(fg));
    }

    btn.child(
        text(text_str)
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
}

/// Quiet secondary action button with hairline border.
pub fn secondary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let text_str = label.into();
    let hover = theme.surface_hover;
    let fg = theme.fg;
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(11.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.84));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.5)).text_color(theme.fg_secondary));
    }

    btn.child(
        text(text_str)
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
}

/// Low-emphasis ghost button for inline utilities.
pub fn ghost_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    active: bool,
    disabled: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let text_str = label.into();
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
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.8));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.0)).text_color(fg));
    }

    btn.child(
        text(text_str)
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate(),
    )
}

/// Destructive button used inside explicit confirmation flows.
pub fn danger_btn(
    label: impl Into<String>,
    disabled: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let text_str = label.into();
    let bg = theme.danger;
    let fg = theme.danger_fg;
    button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.82))
        .child(
            text(text_str)
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
}

/// Compact square icon button for chrome actions (refresh, overflow, close).
#[allow(clippy::too_many_arguments)]
pub fn icon_btn(
    icon: ImageSrc,
    box_px: f32,
    icon_px: f32,
    fg: Hsla,
    active_bg: Option<Hsla>,
    disabled: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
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
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.8));

    if let Some(bg) = active_bg {
        btn = btn.bg(bg);
    }

    btn.child(svg(icon).size(px(icon_px)).text_color(fg))
}

/// Restrained semantic status pill (soft tint, crisp dot, zero harsh borders).
pub fn status_pill(label: impl Into<String>, color: Hsla, dark: bool) -> impl IntoElement {
    let alpha = if dark { 0.16 } else { 0.11 };
    view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .h(px(22.0))
        .px(px(8.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(with_alpha(color, alpha))
        .child(view().size(px(6.5)).rounded_full().bg(color))
        .child(
            text(label.into())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color),
        )
}

/// Neutral low-contrast chip for metadata tags (labels, stack position, linked counts).
pub fn muted_chip(label: impl Into<String>, theme: ForgeTheme) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .h(px(20.0))
        .px(px(7.0))
        .rounded(px(5.0))
        .flex_shrink_0()
        .bg(theme.surface_subtle)
        .child(
            text(label.into())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
}

/// Spring-animated native-style switch for modal options (e.g. delete branch on merge).
pub fn toggle_switch(
    checked: bool,
    theme: ForgeTheme,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    let track_bg = if checked {
        theme.primary
    } else {
        theme.pill_track
    };
    let thumb_bg = if checked {
        contrast_fg(theme.primary)
    } else {
        theme.surface_card
    };
    let thumb_x = if checked { 14.0 } else { 0.0 };

    button()
        .on_press(on_toggle)
        .w(px(34.0))
        .h(px(20.0))
        .p(px(2.5))
        .rounded_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .bg(track_bg)
        .transition_all()
        .duration(160.0)
        .ease_out()
        .child(
            view()
                .size(px(15.0))
                .rounded_full()
                .bg(thumb_bg)
                .shadow_xs()
                .translate_x(px(thumb_x))
                .transition_all()
                .duration(200.0)
                .ease_spring(Spring::default()),
        )
}

/// Single row inside a floating popover menu.
pub fn menu_row(
    label: impl Into<String>,
    icon: ImageSrc,
    selected: bool,
    danger: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let fg = if danger { theme.danger } else { theme.fg };
    let ic_fg = if danger {
        theme.danger
    } else if selected {
        theme.fg
    } else {
        theme.fg_muted
    };
    let hover = if danger {
        with_alpha(theme.danger, if theme.dark { 0.14 } else { 0.09 })
    } else {
        theme.surface_hover
    };

    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .transition_all()
        .duration(100.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .flex_1()
                .child(svg(icon).size(px(14.0)).text_color(ic_fg))
                .child(
                    text(label.into())
                        .text_size(px(12.5))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(fg)
                        .truncate(),
                ),
        );

    if selected {
        row = row.child(svg(icons::check()).size(px(13.5)).text_color(theme.fg));
    }
    row
}

/// Renders Markdown content natively via `nsh_base::text_view` with clickable links.
pub fn markdown_view(
    content: String,
    empty_fallback: &'static str,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> AnyElement {
    if content.trim().is_empty() {
        return text(empty_fallback)
            .text_size(px(13.0))
            .text_color(theme.fg_muted)
            .into_element();
    }

    text_view()
        .w_full()
        .markdown(content)
        .selectable(true)
        .text_size(px(13.5))
        .line_height(px(21.5))
        .text_color(theme.fg)
        .on_link_press(move |ev: &nsh_base::text_view::TextViewLinkPressEvent| {
            bridge.send(ForgeHubCommand::OpenExternalUrl(ev.url.to_string()));
        })
        .into_element()
}

/// Calm, structured empty state centered in a detail or list region.
pub fn empty_state(
    icon: ImageSrc,
    title: impl Into<String>,
    subtitle: impl Into<String>,
    theme: ForgeTheme,
) -> impl IntoElement {
    view()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(32.0))
        .child(
            view()
                .max_w(px(340.0))
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(44.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_subtle)
                        .items_center()
                        .justify_center()
                        .child(svg(icon).size(px(20.0)).text_color(theme.fg_muted)),
                )
                .child(
                    text(title.into())
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(subtitle.into())
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(theme.fg_muted),
                ),
        )
}

pub fn tab_label(tab: RepoHubTab, locale: ForgeHubLocale) -> &'static str {
    match tab {
        RepoHubTab::ChangeRequests => locale.tr("Pull Requests", "拉取请求", "拉取請求"),
        RepoHubTab::Issues => locale.tr("Issues", "议题", "議題"),
        RepoHubTab::CiRuns => locale.tr("CI Runs", "CI 运行", "CI 執行"),
        RepoHubTab::Releases => locale.tr("Releases", "发布版本", "發佈版本"),
        RepoHubTab::Projects => locale.tr("Projects", "项目看板", "專案看板"),
    }
}

pub fn tab_icon(tab: RepoHubTab) -> ImageSrc {
    match tab {
        RepoHubTab::ChangeRequests => icons::git_pull_request(),
        RepoHubTab::Issues => icons::circle_dot(),
        RepoHubTab::CiRuns => icons::play_circle(),
        RepoHubTab::Releases => icons::tag(),
        RepoHubTab::Projects => icons::kanban(),
    }
}

pub fn pr_state_label(state: ChangeRequestState, locale: ForgeHubLocale) -> &'static str {
    match state {
        ChangeRequestState::Open => locale.tr("Open", "进行中", "進行中"),
        ChangeRequestState::Draft => locale.tr("Draft", "草稿", "草稿"),
        ChangeRequestState::Merged => locale.tr("Merged", "已合并", "已合併"),
        ChangeRequestState::Closed => locale.tr("Closed", "已关闭", "已關閉"),
    }
}

pub fn pr_state_color(state: ChangeRequestState, theme: ForgeTheme) -> Hsla {
    match state {
        ChangeRequestState::Open => theme.success,
        ChangeRequestState::Draft => theme.fg_muted,
        ChangeRequestState::Merged => theme.merged,
        ChangeRequestState::Closed => theme.danger,
    }
}

pub fn check_state_label(state: CheckRollupState, locale: ForgeHubLocale) -> &'static str {
    match state {
        CheckRollupState::Passing => locale.tr("Checks Passing", "检查通过", "檢查通過"),
        CheckRollupState::Failing => locale.tr("Checks Failing", "检查失败", "檢查失敗"),
        CheckRollupState::Pending => locale.tr("Checks Running", "检查运行中", "檢查執行中"),
        CheckRollupState::Cancelled => locale.tr("Cancelled", "已取消", "已取消"),
        CheckRollupState::None => locale.tr("No Checks", "无检查项", "無檢查項"),
    }
}

pub fn check_state_color(state: CheckRollupState, theme: ForgeTheme) -> Hsla {
    match state {
        CheckRollupState::Passing => theme.success,
        CheckRollupState::Failing | CheckRollupState::Cancelled => theme.danger,
        CheckRollupState::Pending => theme.warning,
        CheckRollupState::None => theme.fg_muted,
    }
}

pub fn issue_state_label(raw: &str, locale: ForgeHubLocale) -> &'static str {
    if raw.eq_ignore_ascii_case("closed") {
        locale.tr("Closed", "已关闭", "已關閉")
    } else {
        locale.tr("Open", "进行中", "進行中")
    }
}

pub fn review_decision_label(raw: &str, locale: ForgeHubLocale) -> &'static str {
    match raw.to_ascii_uppercase().as_str() {
        "APPROVED" => locale.tr("Approved", "已批准", "已核准"),
        "CHANGES_REQUESTED" => locale.tr("Changes Requested", "请求修改", "請求修改"),
        "REVIEW_REQUIRED" => locale.tr("Review Required", "待评审", "待評審"),
        _ => locale.tr("In Review", "评审中", "評審中"),
    }
}

pub fn format_relative_time(timestamp_ms: i64, now_ms: i64, locale: ForgeHubLocale) -> String {
    if timestamp_ms <= 0 || now_ms <= 0 {
        return String::new();
    }
    let diff_secs = ((now_ms - timestamp_ms).max(0)) / 1000;
    if diff_secs < 60 {
        locale.tr("just now", "刚刚", "剛剛").to_string()
    } else if diff_secs < 3600 {
        let mins = diff_secs / 60;
        locale.tr_fmt(
            "{n}m ago",
            "{n} 分钟前",
            "{n} 分鐘前",
            &[("n", mins.to_string())],
        )
    } else if diff_secs < 86_400 {
        let hrs = diff_secs / 3600;
        locale.tr_fmt(
            "{n}h ago",
            "{n} 小时前",
            "{n} 小時前",
            &[("n", hrs.to_string())],
        )
    } else {
        let days = diff_secs / 86_400;
        locale.tr_fmt(
            "{n}d ago",
            "{n} 天前",
            "{n} 天前",
            &[("n", days.to_string())],
        )
    }
}

pub fn format_duration_ms(start_ms: i64, end_ms: i64) -> Option<String> {
    if start_ms <= 0 || end_ms <= start_ms {
        return None;
    }
    let secs = (end_ms - start_ms) / 1000;
    if secs < 60 {
        Some(format!("{secs}s"))
    } else if secs < 3600 {
        Some(format!("{}m {}s", secs / 60, secs % 60))
    } else {
        Some(format!("{}h {}m", secs / 3600, (secs % 3600) / 60))
    }
}

pub fn format_elapsed_ms(duration_ms: u64) -> String {
    let secs = duration_ms / 1000;
    if secs == 0 {
        "<1s".to_string()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn format_byte_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn pr_state_icon(state: ChangeRequestState) -> ImageSrc {
    match state {
        ChangeRequestState::Open => icons::git_pull_request(),
        ChangeRequestState::Draft => icons::git_pull_request_draft(),
        ChangeRequestState::Merged => icons::git_merge(),
        ChangeRequestState::Closed => icons::git_pull_request_closed(),
    }
}

pub fn issue_state_icon(raw: &str) -> ImageSrc {
    if raw.eq_ignore_ascii_case("closed") {
        icons::check_circle()
    } else {
        icons::circle_dot()
    }
}

pub fn check_state_icon(state: CheckRollupState) -> ImageSrc {
    match state {
        CheckRollupState::Passing => icons::check_circle(),
        CheckRollupState::Failing | CheckRollupState::Cancelled => icons::x_circle(),
        CheckRollupState::Pending => icons::clock(),
        CheckRollupState::None => icons::circle_dot(),
    }
}

fn deterministic_tint(seed: &str, theme: ForgeTheme) -> Hsla {
    let mut hash: u32 = 2166136261;
    for b in seed.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let palette = [
        theme.info,
        theme.success,
        theme.merged,
        theme.warning,
        theme.danger,
    ];
    palette[(hash as usize) % palette.len()]
}

/// Crisp deterministic monogram avatar circle for GitHub authors, reviewers, and assignees.
pub fn user_avatar(login: &str, size_px: f32, theme: ForgeTheme) -> impl IntoElement {
    let initial = login
        .trim_start_matches('@')
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    let tint = deterministic_tint(login, theme);
    let bg = with_alpha(tint, if theme.dark { 0.22 } else { 0.14 });
    let font_px = (size_px * 0.5).clamp(9.0, 12.5);
    view()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded_full()
        .bg(bg)
        .items_center()
        .justify_center()
        .child(
            text(initial)
                .text_size(px(font_px))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tint),
        )
}

/// Calm deterministic tonal pill for GitHub labels (no harsh borders).
pub fn label_chip(label: &str, theme: ForgeTheme) -> impl IntoElement {
    let tint = deterministic_tint(label, theme);
    let bg = with_alpha(tint, if theme.dark { 0.16 } else { 0.11 });
    view()
        .flex_row()
        .items_center()
        .h(px(20.0))
        .px(px(7.5))
        .rounded_full()
        .flex_shrink_0()
        .bg(bg)
        .child(
            text(label.to_string())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tint),
        )
}

/// Quiet section heading inside the right-side Inspector rail.
pub fn inspector_section_title(label: impl Into<String>, theme: ForgeTheme) -> impl IntoElement {
    text(label.into())
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg_muted)
}
