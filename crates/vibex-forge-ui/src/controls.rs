//! Restrained, native-feeling desktop NSH controls and localized label helpers
//! for the Vibex Repo Hub.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::{Arc, OnceLock, RwLock};

use nsh_base::{button, input, text_view};
use nsh_core::{ResizeMode, element::ImageSrc, prelude::*};
use vibex_core::{ChangeRequestState, CheckRollupState, ForgeKind, ForgeRepoRef};
use vibex_ui::RepoHubTab;

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubLocale, ForgeHubSnapshot},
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

/// Square icon button whose icon rotates smoothly in place while `spinning` is true,
/// keeping its bounding box fixed with zero layout shift or color flash.
#[allow(clippy::too_many_arguments)]
pub fn spinning_icon_btn(
    icon: ImageSrc,
    box_px: f32,
    icon_px: f32,
    fg: Hsla,
    spinning: bool,
    disabled: bool,
    theme: ForgeTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let hover = theme.surface_hover;
    let mut glyph = svg(icon)
        .size(px(icon_px))
        .text_color(fg)
        .transition_opacity()
        .duration(180.0);
    if spinning {
        glyph = glyph.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1100.0));
    }

    button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(box_px))
        .flex_shrink_0()
        .rounded(px(8.0))
        .items_center()
        .justify_center()
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(140.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.8))
        .child(glyph)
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
        RepoHubTab::Issues => "Issues",
        RepoHubTab::ChangeRequests => "PR",
        RepoHubTab::CiRuns => "Actions",
        RepoHubTab::Projects => "Projects",
        RepoHubTab::Branches => "Branches",
        RepoHubTab::Releases => "Releases",
        RepoHubTab::Automation => locale.tr("Automation", "自动化", "自動化"),
    }
}

pub fn tab_short_label(tab: RepoHubTab, locale: ForgeHubLocale) -> &'static str {
    tab_label(tab, locale)
}

pub fn tab_icon(tab: RepoHubTab) -> ImageSrc {
    match tab {
        RepoHubTab::ChangeRequests => icons::git_pull_request(),
        RepoHubTab::Issues => icons::circle_dot(),
        RepoHubTab::CiRuns => icons::play_circle(),
        RepoHubTab::Releases => icons::tag(),
        RepoHubTab::Projects => icons::kanban(),
        RepoHubTab::Branches => icons::git_branch(),
        RepoHubTab::Automation => icons::bot(),
    }
}

pub fn forge_tone_color(tone: vibex_ui::ForgeStatusTone, theme: ForgeTheme) -> Hsla {
    match tone {
        vibex_ui::ForgeStatusTone::Neutral => theme.fg_muted,
        vibex_ui::ForgeStatusTone::Info => theme.info,
        vibex_ui::ForgeStatusTone::Success => theme.success,
        vibex_ui::ForgeStatusTone::Warning => theme.warning,
        vibex_ui::ForgeStatusTone::Danger => theme.danger,
        vibex_ui::ForgeStatusTone::Merged => theme.merged,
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

thread_local! {
    static ACTIVE_AVATAR_HOST: RefCell<Option<(ForgeKind, String)>> = const { RefCell::new(None) };
}

/// Updates the active Forge host used by [`user_avatar`] during a synchronous UI render pass.
pub fn set_active_avatar_host(kind: ForgeKind, host: Option<&str>) {
    let normalized = host
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or("github.com")
        .to_string();
    ACTIVE_AVATAR_HOST.with(|slot| {
        *slot.borrow_mut() = Some((kind, normalized));
    });
}

const MAX_LOADED_AVATAR_URLS: usize = 2048;

struct BoundedAvatarUrlCache {
    urls: HashSet<Arc<str>>,
    order: VecDeque<Arc<str>>,
    capacity: usize,
}

impl BoundedAvatarUrlCache {
    fn new(capacity: usize) -> Self {
        Self {
            urls: HashSet::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    fn contains(&self, url: &str) -> bool {
        self.urls.contains(url)
    }

    fn insert(&mut self, url: &str) -> bool {
        if self.capacity == 0 || self.urls.contains(url) {
            return false;
        }
        while self.urls.len() >= self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.urls.remove(oldest.as_ref());
        }
        let owned: Arc<str> = Arc::from(url);
        self.order.push_back(Arc::clone(&owned));
        self.urls.insert(owned);
        true
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.urls.len()
    }
}

fn loaded_avatar_cache() -> &'static RwLock<BoundedAvatarUrlCache> {
    static CACHE: OnceLock<RwLock<BoundedAvatarUrlCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(BoundedAvatarUrlCache::new(MAX_LOADED_AVATAR_URLS)))
}

fn is_avatar_loaded_in(lock: &RwLock<BoundedAvatarUrlCache>, url: &str) -> bool {
    lock.read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(url)
}

fn mark_avatar_loaded_in(lock: &RwLock<BoundedAvatarUrlCache>, url: &str) {
    if is_avatar_loaded_in(lock, url) {
        return;
    }
    let mut cache = lock
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.insert(url);
}

fn is_avatar_loaded(url: &str) -> bool {
    is_avatar_loaded_in(loaded_avatar_cache(), url)
}

fn mark_avatar_loaded(url: &str) {
    mark_avatar_loaded_in(loaded_avatar_cache(), url);
}

/// Resolves a canonical 80px GitHub/GHES avatar URL for `login` so every avatar
/// size across list, detail, inspector, and comments shares one cached image fetch.
pub fn github_avatar_url(kind: ForgeKind, host: Option<&str>, login: &str) -> Option<String> {
    if kind != ForgeKind::GitHub {
        return None;
    }
    let mut handle = login.trim().trim_start_matches('@');
    if let Some(stripped) = handle.strip_prefix("app/") {
        handle = stripped;
    }
    if let Some(stripped) = handle.strip_suffix("[bot]") {
        handle = stripped;
    }
    if handle.is_empty()
        || handle.contains("..")
        || !handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }
    let raw_host = host
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or("github.com");
    let clean_host = raw_host
        .strip_prefix("https://")
        .or_else(|| raw_host.strip_prefix("http://"))
        .unwrap_or(raw_host)
        .trim_end_matches('/');
    if clean_host.is_empty()
        || !clean_host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
    {
        return None;
    }
    Some(format!("https://{clean_host}/{handle}.png?size=80"))
}

fn render_user_avatar_with_url(
    login: &str,
    avatar_url: Option<String>,
    size_px: f32,
    theme: ForgeTheme,
) -> impl IntoElement {
    let initial = login
        .trim_start_matches('@')
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    let tint = deterministic_tint(login, theme);
    let fallback_bg = with_alpha(tint, if theme.dark { 0.22 } else { 0.14 });
    let font_px = (size_px * 0.5).clamp(9.0, 12.5);

    let already_loaded = avatar_url.as_deref().is_some_and(is_avatar_loaded);
    let loaded = signal(already_loaded);
    let loaded_bg = theme.surface_subtle;

    let mut box_el = view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded_full()
        .overflow_hidden()
        .bg(move || if loaded.get() { loaded_bg } else { fallback_bg })
        .items_center()
        .justify_center()
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .items_center()
                .justify_center()
                .opacity(move || if loaded.get() { 0.0_f32 } else { 1.0_f32 })
                .child(
                    text(initial)
                        .text_size(px(font_px))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tint),
                ),
        );

    if let Some(url) = avatar_url {
        let url_ok = url.clone();
        let mut pic = image(ImageSrc::from(url))
            .absolute()
            .inset(px(0.0))
            .size(px(size_px))
            .rounded_full()
            .object_fit(ResizeMode::Cover)
            .on_load(move |_: &Size<DevicePixels>| {
                mark_avatar_loaded(&url_ok);
                loaded.set(true);
            })
            .on_error(move |_: &str| {
                loaded.set(false);
            });
        if !already_loaded {
            pic = pic.fade_duration(120.0);
        }
        box_el = box_el.child(pic);
    }

    box_el
}

/// Real user avatar circle using the explicit repository's host (ideal for multi-repo lists),
/// falling back cleanly to a deterministic monogram while loading or offline.
pub fn user_avatar_for_repo(
    repo: &ForgeRepoRef,
    login: &str,
    size_px: f32,
    theme: ForgeTheme,
) -> impl IntoElement {
    let url = github_avatar_url(repo.kind, Some(repo.host.as_str()), login);
    render_user_avatar_with_url(login, url, size_px, theme)
}

/// Real user avatar circle for authors, reviewers, and assignees, falling back to a
/// deterministic monogram while loading, offline, or on non-GitHub hosts.
pub fn user_avatar(login: &str, size_px: f32, theme: ForgeTheme) -> impl IntoElement {
    let url = ACTIVE_AVATAR_HOST.with(|slot| match slot.borrow().as_ref() {
        Some((kind, host)) => github_avatar_url(*kind, Some(host.as_str()), login),
        None => github_avatar_url(ForgeKind::GitHub, None, login),
    });
    render_user_avatar_with_url(login, url, size_px, theme)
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

/// Splits comma/semicolon/newline-separated label or assignee input into trimmed,
/// case-insensitively deduplicated tokens.
pub fn parse_comma_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split([',', ';', '\n']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Collects known repository labels from currently loaded issues and active detail views,
/// excluding labels already attached to the target entity.
pub fn collect_repo_label_suggestions(snap: &ForgeHubSnapshot, existing: &[String]) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    let mut push_if_new = |label: &str| {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = trimmed.to_ascii_lowercase();
        if existing.iter().any(|e| e.eq_ignore_ascii_case(trimmed)) {
            return;
        }
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    };

    for issue in &snap.issues {
        for lbl in &issue.labels {
            push_if_new(lbl);
        }
    }
    if let Some(pr) = snap.selected_pr_detail.as_ref() {
        for lbl in &pr.labels {
            push_if_new(lbl);
        }
    }
    if let Some(issue) = snap.selected_issue_detail.as_ref() {
        for lbl in &issue.summary.labels {
            push_if_new(lbl);
        }
    }
    out.sort_by_key(|a| a.to_ascii_lowercase());
    out.truncate(8);
    out
}

/// Deterministic tonal label pill with a compact 1-click remove (`×`) button.
pub fn removable_label_chip(
    label: &str,
    disabled: bool,
    theme: ForgeTheme,
    on_remove: impl Fn() + 'static,
) -> impl IntoElement {
    let tint = deterministic_tint(label, theme);
    let bg = with_alpha(tint, if theme.dark { 0.16 } else { 0.11 });
    let hover_bg = with_alpha(tint, if theme.dark { 0.28 } else { 0.20 });

    view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .h(px(22.0))
        .pl(px(8.0))
        .pr(px(3.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(bg)
        .child(
            text(label.to_string())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tint),
        )
        .child(
            button()
                .disabled(disabled)
                .on_press(on_remove)
                .size(px(16.0))
                .rounded_full()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .opacity(if disabled { 0.45 } else { 0.8 })
                .hover(move |s| s.bg(hover_bg).opacity(1.0))
                .child(svg(icons::x_mark()).size(px(9.5)).text_color(tint)),
        )
}

/// Assignee row inside the right inspector with avatar, `@login`, and 1-click unassign (`×`).
pub fn removable_assignee_row(
    login: &str,
    disabled: bool,
    theme: ForgeTheme,
    on_remove: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .min_w(px(0.0))
                .flex_1()
                .child(user_avatar(login, 20.0, theme))
                .child(
                    text(format!("@{login}"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            20.0,
            10.5,
            theme.fg_muted,
            None,
            disabled,
            theme,
            on_remove,
        ))
}

/// Inline Markdown title + body editor shared between PR Overview and Issue Detail cards.
pub fn inline_entity_description_editor(
    title_draft: Signal<String>,
    body_draft: Signal<String>,
    busy: bool,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    on_cancel: impl Fn() + 'static,
    on_save: impl Fn(String, String) + 'static,
) -> View {
    let on_save = Arc::new(on_save);
    let save_btn_slot = dynamic(move || {
        let can_save = !busy && !title_draft.get().trim().is_empty();
        let on_save = on_save.clone();
        primary_btn(
            locale.tr("Save", "保存修改", "儲存變更"),
            Some(icons::check()),
            !can_save,
            theme,
            move || {
                let next_title = title_draft.get_untracked().trim().to_string();
                if !next_title.is_empty() {
                    let next_body = body_draft.get_untracked();
                    on_save(next_title, next_body);
                }
            },
        )
        .into_element()
    });

    view()
        .w_full()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Title", "标题", "標題"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .value(move || title_draft.get())
                                .placeholder(locale.tr("Enter title", "输入标题", "輸入標題"))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| title_draft.set(v.to_string())),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr(
                        "Description (Markdown)",
                        "正文（支持 Markdown）",
                        "正文（支援 Markdown）",
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .multiline(true)
                                .min_h(px(140.0))
                                .value(move || body_draft.get())
                                .placeholder(locale.tr(
                                    "Write description in Markdown",
                                    "输入正文内容（支持 Markdown）",
                                    "輸入正文內容（支援 Markdown）",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| body_draft.set(v.to_string())),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(ghost_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    busy,
                    theme,
                    on_cancel,
                ))
                .child(save_btn_slot),
        )
}

/// Reusable right-inspector Assignees management section (1-click Assign me, remove, inline add + quick picks).
#[allow(clippy::too_many_arguments)]
pub fn inspector_assignees_editor(
    assignees: &[String],
    active_login: Option<&str>,
    suggested_logins: &[String],
    adding_open: Signal<bool>,
    input_draft: Signal<String>,
    busy: bool,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    top_divider: bool,
    on_add: impl Fn(Vec<String>) + Clone + 'static,
    on_remove: impl Fn(String) + Clone + 'static,
) -> View {
    let mut header_actions = view().flex_row().items_center().gap(px(4.0));

    if let Some(me) = active_login.map(str::trim).filter(|s| !s.is_empty())
        && !assignees.iter().any(|a| a.eq_ignore_ascii_case(me))
    {
        let me_owned = me.to_string();
        let add_me = on_add.clone();
        let hover = theme.surface_hover;
        header_actions = header_actions.child(
            button()
                .disabled(busy)
                .on_press(move || add_me(vec![me_owned.clone()]))
                .h(px(20.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .opacity(if busy { 0.45 } else { 1.0 })
                .hover(move |s| s.bg(hover))
                .child(
                    text(locale.tr("Assign me", "指派给我", "指派給我"))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.info),
                ),
        );
    }

    header_actions = header_actions.child(icon_btn(
        if adding_open.get() {
            icons::x_mark()
        } else {
            icons::plus()
        },
        20.0,
        11.0,
        theme.fg_muted,
        if adding_open.get() {
            Some(theme.surface_active)
        } else {
            None
        },
        busy,
        theme,
        move || {
            let next = !adding_open.get_untracked();
            adding_open.set(next);
            if !next {
                input_draft.set(String::new());
            }
        },
    ));

    let mut block = view().w_full().flex_col().gap(px(8.0));
    if top_divider {
        block = block
            .pt(px(10.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle);
    }
    block = block.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(inspector_section_title(
                locale.tr("Assignees", "指派给", "指派給"),
                theme,
            ))
            .child(header_actions),
    );

    if assignees.is_empty() {
        block = block.child(
            text(locale.tr("No assignees", "未指派", "未指派"))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );
    } else {
        for login in assignees {
            let login_owned = login.clone();
            let rm = on_remove.clone();
            block = block.child(removable_assignee_row(login, busy, theme, move || {
                rm(login_owned.clone())
            }));
        }
    }

    if adding_open.get() {
        let add_submit = on_add.clone();
        let add_btn_slot = dynamic(move || {
            let can_add = !busy && !parse_comma_tokens(&input_draft.get()).is_empty();
            let add_submit = add_submit.clone();
            secondary_btn(
                locale.tr("Add", "添加", "新增"),
                None,
                !can_add,
                theme,
                move || {
                    let tokens = parse_comma_tokens(&input_draft.get_untracked());
                    if !tokens.is_empty() {
                        input_draft.set(String::new());
                        adding_open.set(false);
                        add_submit(tokens);
                    }
                },
            )
            .into_element()
        });

        let mut add_box = view().w_full().pt(px(2.0)).flex_col().gap(px(6.0)).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .value(move || input_draft.get())
                                .placeholder(locale.tr(
                                    "GitHub login",
                                    "输入 GitHub 用户名",
                                    "輸入 GitHub 使用者名稱",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| input_draft.set(v.to_string())),
                        ),
                )
                .child(add_btn_slot),
        );

        let quick_picks: Vec<String> = suggested_logins
            .iter()
            .filter(|login| !assignees.iter().any(|a| a.eq_ignore_ascii_case(login)))
            .take(5)
            .cloned()
            .collect();
        if !quick_picks.is_empty() {
            let mut picks_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
            for login in quick_picks {
                let add_pick = on_add.clone();
                let hover = theme.surface_hover;
                let login_for_click = login.clone();
                picks_row = picks_row.child(
                    button()
                        .disabled(busy)
                        .on_press(move || {
                            adding_open.set(false);
                            add_pick(vec![login_for_click.clone()]);
                        })
                        .h(px(22.0))
                        .px(px(7.0))
                        .rounded_full()
                        .bg(theme.surface_card)
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .hover(move |s| s.bg(hover))
                        .child(user_avatar(&login, 14.0, theme))
                        .child(
                            text(format!("@{login}"))
                                .text_size(px(10.5))
                                .text_color(theme.fg_secondary),
                        ),
                );
            }
            add_box = add_box.child(picks_row);
        }

        block = block.child(add_box);
    }

    block
}

/// Reusable right-inspector Labels management section (removable chips, inline add, repo label suggestions).
#[allow(clippy::too_many_arguments)]
pub fn inspector_labels_editor(
    labels: &[String],
    suggested_labels: &[String],
    adding_open: Signal<bool>,
    input_draft: Signal<String>,
    busy: bool,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    on_add: impl Fn(Vec<String>) + Clone + 'static,
    on_remove: impl Fn(String) + Clone + 'static,
) -> View {
    let mut block = view()
        .w_full()
        .pt(px(10.0))
        .border_t(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(inspector_section_title(
                    locale.tr("Labels", "标签", "標籤"),
                    theme,
                ))
                .child(icon_btn(
                    if adding_open.get() {
                        icons::x_mark()
                    } else {
                        icons::plus()
                    },
                    20.0,
                    11.0,
                    theme.fg_muted,
                    if adding_open.get() {
                        Some(theme.surface_active)
                    } else {
                        None
                    },
                    busy,
                    theme,
                    move || {
                        let next = !adding_open.get_untracked();
                        adding_open.set(next);
                        if !next {
                            input_draft.set(String::new());
                        }
                    },
                )),
        );

    if labels.is_empty() {
        block = block.child(
            text(locale.tr("No labels", "无标签", "無標籤"))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );
    } else {
        let mut wrap = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for lbl in labels {
            let lbl_owned = lbl.clone();
            let rm = on_remove.clone();
            wrap = wrap.child(removable_label_chip(lbl, busy, theme, move || {
                rm(lbl_owned.clone())
            }));
        }
        block = block.child(wrap);
    }

    if adding_open.get() {
        let add_submit = on_add.clone();
        let add_btn_slot = dynamic(move || {
            let can_add = !busy && !parse_comma_tokens(&input_draft.get()).is_empty();
            let add_submit = add_submit.clone();
            secondary_btn(
                locale.tr("Add", "添加", "新增"),
                None,
                !can_add,
                theme,
                move || {
                    let tokens = parse_comma_tokens(&input_draft.get_untracked());
                    if !tokens.is_empty() {
                        input_draft.set(String::new());
                        adding_open.set(false);
                        add_submit(tokens);
                    }
                },
            )
            .into_element()
        });

        let mut add_box = view().w_full().pt(px(2.0)).flex_col().gap(px(6.0)).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .value(move || input_draft.get())
                                .placeholder(locale.tr(
                                    "Add labels (comma separated)",
                                    "输入标签（逗号分隔）",
                                    "輸入標籤（逗號分隔）",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| input_draft.set(v.to_string())),
                        ),
                )
                .child(add_btn_slot),
        );

        if !suggested_labels.is_empty() {
            let mut picks_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
            for lbl in suggested_labels {
                let add_pick = on_add.clone();
                let tint = deterministic_tint(lbl, theme);
                let bg = with_alpha(tint, if theme.dark { 0.12 } else { 0.08 });
                let hover_bg = with_alpha(tint, if theme.dark { 0.22 } else { 0.15 });
                let lbl_for_click = lbl.clone();
                picks_row = picks_row.child(
                    button()
                        .disabled(busy)
                        .on_press(move || {
                            adding_open.set(false);
                            add_pick(vec![lbl_for_click.clone()]);
                        })
                        .h(px(21.0))
                        .px(px(7.0))
                        .rounded_full()
                        .bg(bg)
                        .hover(move |s| s.bg(hover_bg))
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(svg(icons::plus()).size(px(9.5)).text_color(tint))
                        .child(
                            text(lbl.clone())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tint),
                        ),
                );
            }
            add_box = add_box.child(picks_row);
        }

        block = block.child(add_box);
    }

    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_comma_tokens_splits_trims_and_deduplicates_case_insensitively() {
        let tokens = parse_comma_tokens(" bug, Enhancement ; BUG \n docs,  ");
        assert_eq!(tokens, vec!["bug", "Enhancement", "docs"]);
    }

    #[test]
    fn repo_hub_tab_labels_keep_standard_terms_and_localize_automation() {
        let cases = [
            (ForgeHubLocale::En, "Automation"),
            (ForgeHubLocale::ZhCn, "自动化"),
            (ForgeHubLocale::ZhTw, "自動化"),
            (ForgeHubLocale::Ja, "自動化"),
            (ForgeHubLocale::Fr, "Automatisation"),
        ];
        for (locale, expected_automation) in cases {
            assert_eq!(tab_label(RepoHubTab::Issues, locale), "Issues");
            assert_eq!(tab_label(RepoHubTab::ChangeRequests, locale), "PR");
            assert_eq!(tab_label(RepoHubTab::CiRuns, locale), "Actions");
            assert_eq!(tab_label(RepoHubTab::Projects, locale), "Projects");
            assert_eq!(tab_label(RepoHubTab::Branches, locale), "Branches");
            assert_eq!(tab_label(RepoHubTab::Releases, locale), "Releases");
            assert_eq!(
                tab_label(RepoHubTab::Automation, locale),
                expected_automation
            );
            assert_eq!(tab_short_label(RepoHubTab::Issues, locale), "Issues");
            assert_eq!(tab_short_label(RepoHubTab::ChangeRequests, locale), "PR");
            assert_eq!(tab_short_label(RepoHubTab::CiRuns, locale), "Actions");
            assert_eq!(tab_short_label(RepoHubTab::Projects, locale), "Projects");
            assert_eq!(tab_short_label(RepoHubTab::Branches, locale), "Branches");
            assert_eq!(tab_short_label(RepoHubTab::Releases, locale), "Releases");
            assert_eq!(
                tab_short_label(RepoHubTab::Automation, locale),
                expected_automation
            );
        }
    }

    #[test]
    fn collect_repo_label_suggestions_excludes_existing_and_deduplicates() {
        let snap = ForgeHubSnapshot {
            issues: vec![vibex_core::ForgeIssueSummary {
                repo: vibex_core::ForgeRepoRef {
                    kind: vibex_core::ForgeKind::GitHub,
                    host: "github.com".to_string(),
                    owner: "org".to_string(),
                    name: "repo".to_string(),
                    remote_name: "origin".to_string(),
                },
                number: 1,
                title: "t".to_string(),
                state: "open".to_string(),
                author_login: "alice".to_string(),
                labels: vec!["bug".to_string(), "P1".to_string(), "docs".to_string()],
                assignees: vec![],
                comment_count: 0,
                updated_at_ms: 0,
                html_url: String::new(),
                linked_session_ids: vec![],
                linked_bot_item_ids: vec![],
                linked_pr_numbers: vec![],
            }]
            .into(),
            ..Default::default()
        };
        let suggestions = collect_repo_label_suggestions(&snap, &["BUG".to_string()]);
        assert_eq!(suggestions, vec!["docs".to_string(), "P1".to_string()]);
    }

    #[test]
    fn github_avatar_url_normalizes_handles_bots_and_hosts() {
        assert_eq!(
            github_avatar_url(ForgeKind::GitHub, None, "@parikshitSJoshi").as_deref(),
            Some("https://github.com/parikshitSJoshi.png?size=80")
        );
        assert_eq!(
            github_avatar_url(
                ForgeKind::GitHub,
                Some("ghe.corp.internal"),
                "dependabot[bot]"
            )
            .as_deref(),
            Some("https://ghe.corp.internal/dependabot.png?size=80")
        );
        assert_eq!(
            github_avatar_url(ForgeKind::GitHub, None, "app/renovate[bot]").as_deref(),
            Some("https://github.com/renovate.png?size=80")
        );
        assert_eq!(
            github_avatar_url(ForgeKind::GitLab, Some("gitlab.com"), "alice"),
            None
        );
        assert_eq!(
            github_avatar_url(ForgeKind::GitHub, None, "../bad/path"),
            None
        );
    }

    #[test]
    fn loaded_avatar_cache_evicts_only_oldest_fifo_across_2048_boundary() {
        let lock = RwLock::new(BoundedAvatarUrlCache::new(MAX_LOADED_AVATAR_URLS));
        assert_eq!(MAX_LOADED_AVATAR_URLS, 2048);

        for i in 0..MAX_LOADED_AVATAR_URLS {
            let url = format!("https://github.com/user-{i}.png?size=80");
            mark_avatar_loaded_in(&lock, &url);
            assert!(is_avatar_loaded_in(&lock, &url));
        }
        assert_eq!(lock.read().unwrap().len(), MAX_LOADED_AVATAR_URLS);

        // Inserting the 2,049th unique URL evicts only user-0; all 2,047 recent URLs stay cached.
        let overflow_url = "https://github.com/user-2048.png?size=80";
        mark_avatar_loaded_in(&lock, overflow_url);
        assert_eq!(lock.read().unwrap().len(), MAX_LOADED_AVATAR_URLS);
        assert!(!is_avatar_loaded_in(
            &lock,
            "https://github.com/user-0.png?size=80"
        ));
        assert!(is_avatar_loaded_in(&lock, overflow_url));
        for i in 1..MAX_LOADED_AVATAR_URLS {
            let url = format!("https://github.com/user-{i}.png?size=80");
            assert!(
                is_avatar_loaded_in(&lock, &url),
                "recent avatar URL {url} must not be evicted"
            );
        }

        // Inserting 10 more unique URLs evicts strictly user-1..=user-10 in FIFO order.
        for i in 2049..2059 {
            let url = format!("https://github.com/user-{i}.png?size=80");
            mark_avatar_loaded_in(&lock, &url);
        }
        assert_eq!(lock.read().unwrap().len(), MAX_LOADED_AVATAR_URLS);
        for i in 0..=10 {
            let evicted = format!("https://github.com/user-{i}.png?size=80");
            assert!(
                !is_avatar_loaded_in(&lock, &evicted),
                "oldest avatar URL {evicted} should have been evicted"
            );
        }
        for i in 11..2059 {
            let retained = format!("https://github.com/user-{i}.png?size=80");
            assert!(
                is_avatar_loaded_in(&lock, &retained),
                "newer avatar URL {retained} should remain cached"
            );
        }
    }

    #[test]
    fn mark_avatar_loaded_is_idempotent_and_uses_read_lock_fast_path() {
        let lock = RwLock::new(BoundedAvatarUrlCache::new(4));
        for i in 0..4 {
            mark_avatar_loaded_in(&lock, &format!("https://github.com/u{i}.png?size=80"));
        }
        assert_eq!(lock.read().unwrap().len(), 4);

        // Re-marking an already cached URL while a concurrent reader holds the read lock
        // proves mark_avatar_loaded_in returns via the read-lock fast path without blocking
        // on a write lock or evicting existing entries.
        let existing = "https://github.com/u2.png?size=80";
        let _reader_guard = lock.read().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                mark_avatar_loaded_in(&lock, existing);
            });
        });
        drop(_reader_guard);

        assert_eq!(lock.read().unwrap().len(), 4);
        assert_eq!(lock.read().unwrap().order.len(), 4);
        for i in 0..4 {
            assert!(is_avatar_loaded_in(
                &lock,
                &format!("https://github.com/u{i}.png?size=80")
            ));
        }

        // Also exercise global wrappers.
        let global_url = "https://github.com/vibex-avatar-cache-smoke.png?size=80";
        mark_avatar_loaded(global_url);
        mark_avatar_loaded(global_url);
        assert!(is_avatar_loaded(global_url));
    }

    #[test]
    fn loaded_avatar_cache_recovers_from_poisoned_rwlock() {
        let lock = Arc::new(RwLock::new(BoundedAvatarUrlCache::new(4)));
        mark_avatar_loaded_in(&lock, "https://github.com/before-panic.png?size=80");

        let lock_for_panic = Arc::clone(&lock);
        let join = std::thread::spawn(move || {
            let mut guard = lock_for_panic.write().unwrap();
            guard.insert("https://github.com/during-panic.png?size=80");
            panic!("intentional poison");
        })
        .join();
        assert!(join.is_err());
        assert!(lock.is_poisoned());

        assert!(is_avatar_loaded_in(
            &lock,
            "https://github.com/before-panic.png?size=80"
        ));
        assert!(is_avatar_loaded_in(
            &lock,
            "https://github.com/during-panic.png?size=80"
        ));
        mark_avatar_loaded_in(&lock, "https://github.com/after-panic.png?size=80");
        assert!(is_avatar_loaded_in(
            &lock,
            "https://github.com/after-panic.png?size=80"
        ));
    }
}
