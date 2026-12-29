//! Post-update "What's New" modal dialog and floating subtle sidebar card for
//! Vibex Desktop.
//!
//! Renders bundled, localized, desktop-filtered highlights from
//! `vibex_ui::whats_new` using semantic theme tokens and pinned scrollbars.
//! Lifecycle and watermark wiring live in `app::whats_new_wiring`.

use gpui::{
    AnyElement, Context, FocusHandle, FontWeight, IntoElement, KeyDownEvent, MouseButton,
    ScrollHandle, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollbarAxis,
    v_flex,
};
use vibex_settings_ui::SettingsSection;
use vibex_ui::{
    DEFAULT_EXPANDED_RELEASES, WhatsNewEntry, WhatsNewItem, WhatsNewItemKind, WhatsNewPreviewMode,
    WhatsNewSettingsTarget, split_expanded_and_folded,
};

use crate::app::VibexWorkbench;
use crate::gpui_ext::PinnedScrollbar as _;
use crate::locale;

pub const FORCE_WHATS_NEW_ENV: &str = "VIBEX_FORCE_WHATS_NEW";

const DIALOG_MAX_WIDTH: f32 = 520.0;
const DIALOG_MIN_WIDTH: f32 = 320.0;
const DIALOG_MAX_HEIGHT: f32 = 560.0;
const DIALOG_MIN_HEIGHT: f32 = 280.0;

/// Active What's New modal payload, frozen on open so watermark persistence
/// never clears visible copy mid-dismissal.
#[derive(Debug, Clone)]
pub struct WhatsNewModalSession {
    pub entries: Vec<WhatsNewEntry>,
    pub since_version: Option<String>,
    /// True when opened manually from Settings or via preview/UI driver
    /// (never mutates the persisted read watermark).
    pub preview_or_manual: bool,
}

/// Active floating subtle sidebar card payload for patch releases.
#[derive(Debug, Clone)]
pub struct WhatsNewSubtleSession {
    pub entries: Vec<WhatsNewEntry>,
    pub since_version: Option<String>,
    pub preview: bool,
}

/// Desktop workbench runtime state for post-update What's New surfaces.
pub struct WhatsNewDesktopState {
    pub focus_handle: FocusHandle,
    pub scroll_handle: ScrollHandle,
    pub ui_state_existed_on_disk: bool,
    pub launch_evaluated: bool,
    pub modal: Option<WhatsNewModalSession>,
    pub subtle: Option<WhatsNewSubtleSession>,
    pub expanded_all: bool,
}

impl WhatsNewDesktopState {
    pub fn new(ui_state_existed_on_disk: bool, focus_handle: FocusHandle) -> Self {
        Self {
            focus_handle,
            scroll_handle: ScrollHandle::new(),
            ui_state_existed_on_disk,
            launch_evaluated: false,
            modal: None,
            subtle: None,
            expanded_all: false,
        }
    }

    pub fn is_modal_open(&self) -> bool {
        self.modal.is_some()
    }

    pub fn is_subtle_visible(&self) -> bool {
        self.subtle.is_some() && self.modal.is_none()
    }
}

/// Parses `VIBEX_FORCE_WHATS_NEW` when configured for offline QA/preview.
pub fn configured_preview_mode() -> Option<WhatsNewPreviewMode> {
    let raw = std::env::var(FORCE_WHATS_NEW_ENV).ok()?;
    WhatsNewPreviewMode::parse_env(&raw)
}

/// Maps a shared [`WhatsNewSettingsTarget`] onto Desktop's [`SettingsSection`].
pub const fn map_settings_target(target: WhatsNewSettingsTarget) -> SettingsSection {
    match target {
        WhatsNewSettingsTarget::General => SettingsSection::General,
        WhatsNewSettingsTarget::Appearance => SettingsSection::Appearance,
        WhatsNewSettingsTarget::Workbench => SettingsSection::Workbench,
        WhatsNewSettingsTarget::Session => SettingsSection::Session,
        WhatsNewSettingsTarget::Speech => SettingsSection::Speech,
        WhatsNewSettingsTarget::About => SettingsSection::About,
    }
}

/// Pure overlay-arbitration guard determining whether automatic launch
/// evaluation may proceed.
pub const fn can_auto_present_whats_new(
    startup_loading: bool,
    runtime_ready: bool,
    safe_mode: bool,
    onboarding_open: bool,
    settings_open: bool,
) -> bool {
    !startup_loading && runtime_ready && !safe_mode && !onboarding_open && !settings_open
}

/// Renders the centered post-update What's New dialog overlay when open.
pub fn render_whats_new_overlay(
    workbench: &VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    let session = workbench.whats_new.modal.as_ref()?;
    let resolved_locale = locale::current_locale();
    let locale_tag = resolved_locale.tag();
    let viewport = window.viewport_size();
    let dialog_width = (f32::from(viewport.width) - 32.0).clamp(DIALOG_MIN_WIDTH, DIALOG_MAX_WIDTH);
    let dialog_max_height =
        (f32::from(viewport.height) * 0.72).clamp(DIALOG_MIN_HEIGHT, DIALOG_MAX_HEIGHT);

    let latest_version = session
        .entries
        .first()
        .map(|entry| entry.version.clone())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let multi_release = session.entries.len() > 1;
    let subtitle = match session.since_version.as_deref() {
        Some(since) if multi_release => match resolved_locale {
            locale::ResolvedLocale::ZhCn => {
                format!(
                    "自 v{since} 以来共有 {} 个版本的主要更新",
                    session.entries.len()
                )
            }
            locale::ResolvedLocale::ZhTw => {
                format!(
                    "自 v{since} 以來共有 {} 個版本的主要更新",
                    session.entries.len()
                )
            }
            _ => format!("{} releases since v{since}", session.entries.len()),
        },
        Some(since) => match resolved_locale {
            locale::ResolvedLocale::ZhCn => format!("自 v{since} 更新以来的主要亮点与提示"),
            locale::ResolvedLocale::ZhTw => format!("自 v{since} 更新以來的主要亮點與提示"),
            _ => format!("Highlights since v{since}"),
        },
        None => locale::text(
            "Highlights and tips from this release",
            "本次版本的主要新功能亮点与使用提示",
            "本次版本的主要新功能亮點與使用提示",
        )
        .to_string(),
    };

    let (expanded_slice, folded_slice) = if workbench.whats_new.expanded_all {
        (session.entries.as_slice(), &[][..])
    } else {
        split_expanded_and_folded(&session.entries, DEFAULT_EXPANDED_RELEASES)
    };
    let hidden_count = folded_slice.len();
    let scroll_handle = workbench.whats_new.scroll_handle.clone();

    let mut body = v_flex().w_full().gap_2p5();
    for (idx, entry) in expanded_slice.iter().enumerate() {
        if multi_release {
            let group_label = if idx == 0 {
                match resolved_locale {
                    locale::ResolvedLocale::ZhCn => format!("v{} · 当前版本", entry.version),
                    locale::ResolvedLocale::ZhTw => format!("v{} · 目前版本", entry.version),
                    _ => format!("v{} · Current", entry.version),
                }
            } else {
                format!("v{}", entry.version)
            };
            body = body.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .when(idx > 0, |this| this.pt_1())
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().muted_foreground)
                            .child(group_label),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(cx.theme().border.opacity(0.7))),
            );
        }

        for item in &entry.items {
            body = body.child(render_whats_new_item_card(
                &entry.version,
                item,
                locale_tag,
                cx,
            ));
        }
    }

    if hidden_count > 0 {
        let expand_label = match resolved_locale {
            locale::ResolvedLocale::ZhCn => format!("展开更早的 {hidden_count} 个版本"),
            locale::ResolvedLocale::ZhTw => format!("展開更早的 {hidden_count} 個版本"),
            _ => format!("Show earlier updates ({hidden_count})"),
        };
        body = body.child(
            h_flex().w_full().pt_1().child(
                Button::new("whats-new-expand-earlier")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronRight)
                    .label(expand_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.whats_new.expanded_all = true;
                        cx.notify();
                    })),
            ),
        );
    }

    let version_for_notes = latest_version.clone();
    let card = v_flex()
        .id("whats-new-dialog")
        .track_focus(&workbench.whats_new.focus_handle)
        .w(px(dialog_width))
        .max_h(px(dialog_max_height))
        .overflow_hidden()
        .rounded(px(12.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .text_color(cx.theme().popover_foreground)
        .shadow_xl()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                this.dismiss_whats_new_modal(window, cx);
                cx.stop_propagation();
            }
        }))
        // Header
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .items_start()
                .justify_between()
                .gap_3()
                .px_5()
                .pt_4()
                .pb_3()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex_none()
                                .size(px(34.0))
                                .rounded(px(9.0))
                                .bg(cx.theme().info.opacity(0.14))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::empty()
                                        .path("icons/vibex/sparkles.svg")
                                        .size(px(17.0))
                                        .text_color(cx.theme().info),
                                ),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_base()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(cx.theme().foreground)
                                                .child(locale::text(
                                                    "What's new in Vibex",
                                                    "Vibex 更新亮点",
                                                    "Vibex 更新亮點",
                                                )),
                                        )
                                        .child(
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded_full()
                                                .bg(cx.theme().info.opacity(0.14))
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_color(cx.theme().info)
                                                .child(format!("v{latest_version}")),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(subtitle),
                                ),
                        ),
                )
                .child(
                    Button::new("whats-new-close")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Close)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_whats_new_modal(window, cx);
                        })),
                ),
        )
        // Scrollable Body
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    div()
                        .id("whats-new-dialog-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll_handle)
                        .px_5()
                        .py_3p5()
                        .child(body),
                )
                .pinned_scrollbar(&scroll_handle, ScrollbarAxis::Vertical),
        )
        // Footer
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .px_5()
                .py_3()
                .border_t_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary.opacity(0.25))
                .child(
                    Button::new("whats-new-full-notes")
                        .ghost()
                        .small()
                        .icon(IconName::ExternalLink)
                        .label(locale::text(
                            "Full release notes",
                            "完整发布说明",
                            "完整發佈說明",
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_whats_new_full_release_notes(&version_for_notes, window, cx);
                        })),
                )
                .child(
                    Button::new("whats-new-got-it")
                        .primary()
                        .small()
                        .label(locale::text("Got it", "知道了", "知道了"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_whats_new_modal(window, cx);
                        })),
                ),
        );

    Some(
        div()
            .id("whats-new-overlay-backdrop")
            .absolute()
            .inset_0()
            .bg(cx.theme().overlay)
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.dismiss_whats_new_modal(window, cx);
                }),
            )
            .child(card)
            .into_any_element(),
    )
}

fn render_whats_new_item_card(
    version: &str,
    item: &WhatsNewItem,
    locale_tag: &str,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let (badge_label, badge_color) = match item.kind {
        WhatsNewItemKind::Highlight => (locale::text("New", "新功能", "新功能"), cx.theme().info),
        WhatsNewItemKind::Tip => (locale::text("Tip", "小提示", "小提示"), cx.theme().warning),
        WhatsNewItemKind::Fix => (locale::text("Fix", "修复", "修復"), cx.theme().success),
        WhatsNewItemKind::Breaking => (locale::text("Change", "变更", "變更"), cx.theme().danger),
    };

    let title = item.title.resolve(locale_tag).to_string();
    let summary = item.summary.resolve(locale_tag).to_string();
    let action_btn = item.action.as_ref().map(|action| {
        let label = action.label.resolve(locale_tag).to_string();
        let kind = action.kind.clone();
        let btn_id = format!("whats-new-cta-{version}-{}", item.id);
        Button::new(btn_id)
            .outline()
            .xsmall()
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.trigger_whats_new_action(kind.clone(), window, cx);
            }))
    });

    v_flex()
        .w_full()
        .gap_1p5()
        .px_3()
        .py_2p5()
        .rounded(px(8.0))
        .border_1()
        .border_color(cx.theme().border.opacity(0.65))
        .bg(cx.theme().secondary.opacity(0.32))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(5.0))
                                .bg(badge_color.opacity(0.16))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_color)
                                .child(badge_label),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(title),
                        ),
                )
                .when_some(action_btn, |row, btn| row.child(btn)),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(summary),
        )
        .into_any_element()
}

/// Renders the floating subtle patch-release card pinned at the bottom of the
/// left sidebar, hovering above the sidebar surface without shifting layout.
pub fn render_whats_new_floating_sidebar_card(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    if !workbench.whats_new.is_subtle_visible() {
        return None;
    }
    let session = workbench.whats_new.subtle.as_ref()?;
    let version = session
        .entries
        .first()
        .map(|entry| entry.version.as_str())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    let resolved_locale = locale::current_locale();
    let heading = match resolved_locale {
        locale::ResolvedLocale::ZhCn => format!("已更新到 v{version}"),
        locale::ResolvedLocale::ZhTw => format!("已更新到 v{version}"),
        _ => format!("Updated to v{version}"),
    };
    let subline = locale::text(
        "See what changed",
        "查看这次更新了什么",
        "查看這次更新了什麼",
    );

    Some(
        div()
            .id("whats-new-floating-sidebar-card")
            .absolute()
            .left(px(10.0))
            .right(px(10.0))
            .bottom(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(cx.theme().info.opacity(0.45))
            .bg(cx.theme().popover)
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .id("whats-new-floating-sidebar-open")
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .pr(px(32.0))
                    .rounded(px(9.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().info.opacity(0.10)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_whats_new_from_subtle(window, cx);
                    }))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(cx.theme().info),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(cx.theme().foreground)
                                            .child(heading),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(subline),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        Button::new("whats-new-floating-sidebar-close")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_whats_new_subtle(cx);
                            })),
                    ),
            )
            .into_any_element(),
    )
}

/// Compact floating icon trigger pinned at the bottom-left edge when a subtle
/// patch notice is pending while the left sidebar is collapsed.
pub fn render_whats_new_collapsed_floating_trigger(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    if !workbench.whats_new.is_subtle_visible() {
        return None;
    }
    let session = workbench.whats_new.subtle.as_ref()?;
    let version = session
        .entries
        .first()
        .map(|entry| entry.version.as_str())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    let tooltip = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("已更新到 v{version}"),
        locale::ResolvedLocale::ZhTw => format!("已更新到 v{version}"),
        _ => format!("Updated to v{version}"),
    };

    Some(
        div()
            .id("whats-new-collapsed-floating-trigger")
            .absolute()
            .left(px(12.0))
            .bottom(px(12.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(cx.theme().info.opacity(0.45))
            .bg(cx.theme().popover)
            .shadow_lg()
            .occlude()
            .child(
                Button::new("whats-new-collapsed-open")
                    .ghost()
                    .small()
                    .compact()
                    .size(px(34.0))
                    .px_0()
                    .tooltip(tooltip)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::empty()
                                    .path("icons/vibex/sparkles.svg")
                                    .size(px(16.0))
                                    .text_color(cx.theme().info),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-2.0))
                                    .right(px(-2.0))
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(cx.theme().info),
                            ),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_whats_new_from_subtle(window, cx);
                    })),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_arbitration_blocks_higher_priority_states() {
        assert!(can_auto_present_whats_new(false, true, false, false, false));
        assert!(!can_auto_present_whats_new(true, true, false, false, false));
        assert!(!can_auto_present_whats_new(
            false, false, false, false, false
        ));
        assert!(!can_auto_present_whats_new(false, true, true, false, false));
        assert!(!can_auto_present_whats_new(false, true, false, true, false));
        assert!(!can_auto_present_whats_new(false, true, false, false, true));
    }

    #[test]
    fn settings_target_mapping_is_complete() {
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::General),
            SettingsSection::General
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Appearance),
            SettingsSection::Appearance
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Workbench),
            SettingsSection::Workbench
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Session),
            SettingsSection::Session
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Speech),
            SettingsSection::Speech
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::About),
            SettingsSection::About
        );
    }
}
