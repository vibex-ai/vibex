//! Native post-update What's New bottom sheet and subtle patch banner for
//! Vibex Mobile.
//!
//! Renders pre-filtered `vibex_ui::WhatsNewEntry` items on top of the shared
//! [`super::sheet`] primitives with compact dark/light theming, tablet width
//! centering, multi-version folding, and inline host-version compatibility
//! hints.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_ui::{
    DEFAULT_EXPANDED_RELEASES, WhatsNewActionKind, WhatsNewEntry, WhatsNewItem, WhatsNewItemKind,
    split_expanded_and_folded,
};

use super::{action, sheet};
use crate::{copy, layout, theme};

fn icon(svg_text: &'static str) -> ImageSrc {
    ImageSrc::svg_markup(svg_text)
}

/// Reactive host callbacks and state driving [`whats_new_sheet`].
#[derive(Clone)]
pub struct WhatsNewSheetHost {
    pub open: Signal<bool>,
    pub entries: Signal<Vec<WhatsNewEntry>>,
    pub since_version: Signal<Option<String>>,
    pub connected_host_version: Signal<Option<SharedString>>,
    pub on_close: Rc<dyn Fn()>,
    pub on_action: Rc<dyn Fn(WhatsNewActionKind)>,
    pub on_open_full_notes: Rc<dyn Fn(&str)>,
}

/// Reactive host driving the compact patch-release banner [`whats_new_subtle_banner`].
#[derive(Clone)]
pub struct WhatsNewSubtleBannerHost {
    pub visible: Signal<bool>,
    pub version: Signal<Option<SharedString>>,
    pub on_open: Rc<dyn Fn()>,
    pub on_dismiss: Rc<dyn Fn()>,
}

/// Returns whether `action` has a meaningful destination on the mobile client.
pub fn mobile_supports_action(action: &WhatsNewActionKind) -> bool {
    !matches!(action, WhatsNewActionKind::OpenPlugins)
}

/// Native bottom sheet presenting post-update highlights and tips on phone and tablet.
pub fn whats_new_sheet(host: WhatsNewSheetHost) -> impl IntoElement {
    let open = host.open;
    let expanded_all = signal(false);
    effect(move || {
        if !open.get() {
            expanded_all.set(false);
        }
    });

    let on_close = host.on_close.clone();
    sheet::bottom_sheet(
        move || open.get(),
        move || on_close(),
        dynamic(move || {
            if !open.get() {
                return view().into_element();
            }
            sheet_content(host.clone(), expanded_all).into_element()
        }),
    )
}

fn sheet_content(host: WhatsNewSheetHost, expanded_all: Signal<bool>) -> impl IntoElement {
    let entries = host.entries.get();
    let since_version = host.since_version.get();
    let connected_host = host.connected_host_version.get().map(|s| s.to_string());
    let locale_tag = copy::active_tag();
    let lang = copy::language();

    let latest_version = entries
        .first()
        .map(|entry| entry.version.clone())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let multi_release = entries.len() > 1;

    let subtitle = match since_version.as_deref() {
        Some(since) if multi_release => match lang {
            copy::Language::SimplifiedChinese => {
                format!("自 v{since} 以来共有 {} 个版本的主要更新", entries.len())
            }
            copy::Language::TraditionalChinese => {
                format!("自 v{since} 以來共有 {} 個版本的主要更新", entries.len())
            }
            _ => format!("{} releases since v{since}", entries.len()),
        },
        Some(since) => match lang {
            copy::Language::SimplifiedChinese => format!("自 v{since} 更新以来的主要亮点与提示"),
            copy::Language::TraditionalChinese => format!("自 v{since} 更新以來的主要亮點與提示"),
            _ => format!("Highlights since v{since}"),
        },
        None => copy::text(
            "Highlights and tips from this release",
            "本次版本的主要新功能亮点与使用提示",
            "本次版本的主要新功能亮點與使用提示",
        )
        .to_string(),
    };

    let (expanded_slice, folded_slice) = if expanded_all.get() {
        (entries.as_slice(), &[][..])
    } else {
        split_expanded_and_folded(&entries, DEFAULT_EXPANDED_RELEASES)
    };
    let hidden_count = folded_slice.len();

    let mut cards_col = sheet::sheet_body();
    for (idx, entry) in expanded_slice.iter().enumerate() {
        if multi_release {
            let group_label = if idx == 0 {
                match lang {
                    copy::Language::SimplifiedChinese => format!("v{} · 当前版本", entry.version),
                    copy::Language::TraditionalChinese => format!("v{} · 目前版本", entry.version),
                    _ => format!("v{} · Current", entry.version),
                }
            } else {
                format!("v{}", entry.version)
            };
            cards_col = cards_col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_SM))
                    .pt(px(if idx == 0 { 0.0 } else { theme::SPACING_XS }))
                    .child(
                        text(group_label)
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted),
                    )
                    .child(view().flex_1().h(px(1.0)).bg(theme::border_subtle)),
            );
        }

        for item in &entry.items {
            cards_col = cards_col.child(item_card(
                item,
                locale_tag,
                lang,
                connected_host.as_deref(),
                host.on_action.clone(),
            ));
        }
    }

    if hidden_count > 0 {
        let expand_label = match lang {
            copy::Language::SimplifiedChinese => format!("展开更早的 {hidden_count} 个版本"),
            copy::Language::TraditionalChinese => format!("展開更早的 {hidden_count} 個版本"),
            _ => format!("Show earlier updates ({hidden_count})"),
        };
        cards_col = cards_col.child(
            button()
                .w_full()
                .min_h(px(theme::TOUCH_TARGET))
                .px(px(theme::SPACING_MD))
                .rounded(px(theme::RADIUS_CONTROL))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_XS))
                .active(|style| style.opacity(0.65))
                .on_press(move || expanded_all.set(true))
                .child(
                    svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                        .size(px(theme::ICON_SM))
                        .text_color(theme::text_secondary),
                )
                .child(
                    text(expand_label)
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_secondary),
                ),
        );
    }

    let on_close_header = host.on_close.clone();
    let on_close_footer = host.on_close.clone();
    let on_open_full_notes = host.on_open_full_notes.clone();
    let version_for_notes = latest_version.clone();

    view()
        .w_full()
        .flex_col()
        // Header with version badge & close button
        .child(
            view()
                .w_full()
                .min_h(px(sheet::SHEET_HEADER_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .pl(px(theme::SPACING_XL))
                .pr(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .child(
                    view()
                        .size(px(30.0))
                        .flex_shrink_0()
                        .rounded(px(8.0))
                        .bg(move || theme::accent_blue().opacity(0.16))
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icon(include_str!("../../assets/icons/sparkles.svg")))
                                .size(px(16.0))
                                .text_color(theme::accent_blue),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    text(copy::text("What's New", "Vibex 新功能", "Vibex 新功能"))
                                        .text_size(px(theme::font_heading()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    view()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(move || theme::accent_blue().opacity(0.16))
                                        .child(
                                            text(format!("v{latest_version}"))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::accent_blue),
                                        ),
                                ),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                )
                .child(
                    button()
                        .size(px(32.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .hit_slop(px(6.0))
                        .active(|style| style.opacity(0.6))
                        .accessibility_label(copy::text("Close", "关闭", "關閉"))
                        .on_press(move || on_close_header())
                        .child(
                            svg(icon(include_str!("../../assets/icons/x.svg")))
                                .size(px(14.0))
                                .text_color(theme::text_secondary),
                        ),
                ),
        )
        // Scrollable highlights body
        .child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .max_h(move || {
                    let h = (window().height.0 * 0.54).clamp(200.0, 440.0);
                    Length::from(px(h))
                })
                .child(cards_col),
        )
        // Footer pinned above home indicator
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .flex_col()
                .gap(px(theme::SPACING_XS))
                .border_t_1()
                .border_color(theme::border_subtle)
                .pl_safe_area_plus(px(theme::SPACING_MD))
                .pr_safe_area_plus(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_MD))
                .pb_safe_area_plus(px(theme::SPACING_MD))
                .child(
                    action::solid(copy::text("Got it", "知道了", "知道了"), move || {
                        on_close_footer()
                    })
                    .w_full(),
                )
                .child(
                    button()
                        .w_full()
                        .min_h(px(36.0))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(move || on_open_full_notes(&version_for_notes))
                        .child(
                            text(copy::text(
                                "Full release notes",
                                "查看完整发布说明",
                                "查看完整發佈說明",
                            ))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_secondary),
                        ),
                ),
        )
}

fn item_card(
    item: &WhatsNewItem,
    locale_tag: &str,
    lang: copy::Language,
    connected_host_version: Option<&str>,
    on_action: Rc<dyn Fn(WhatsNewActionKind)>,
) -> impl IntoElement {
    let (badge_label, badge_color): (&'static str, fn() -> Hsla) = match item.kind {
        WhatsNewItemKind::Highlight => (copy::text("New", "新功能", "新功能"), theme::accent_blue),
        WhatsNewItemKind::Tip => (copy::text("Tip", "小提示", "小提示"), theme::accent_yellow),
        WhatsNewItemKind::Fix => (copy::text("Fix", "修复", "修復"), theme::accent_success),
        WhatsNewItemKind::Breaking => (copy::text("Change", "变更", "變更"), theme::accent_red),
    };

    let title = item.title.resolve(locale_tag).to_string();
    let summary = item.summary.resolve(locale_tag).to_string();
    let host_warning = item
        .host_upgrade_required(connected_host_version)
        .map(|required| {
            let host_display = connected_host_version
                .unwrap_or_default()
                .trim()
                .trim_start_matches('v');
            match lang {
                copy::Language::SimplifiedChinese => format!(
                    "当前连接的主机为 v{host_display}，将其同步更新至 v{required} 后即可使用。"
                ),
                copy::Language::TraditionalChinese => format!(
                    "目前連接的主機為 v{host_display}，將其同步更新至 v{required} 後即可使用。"
                ),
                _ => format!(
                    "Connected host is v{host_display}. Update your Desktop or Server to v{required} to use this feature."
                ),
            }
        });

    let action_control = item
        .action
        .as_ref()
        .filter(|act| mobile_supports_action(&act.kind))
        .map(|act| {
            let label = act.label.resolve(locale_tag).to_string();
            let kind = act.kind.clone();
            let cb = on_action.clone();
            action::tonal(label, move || cb(kind.clone()))
                .h(px(36.0))
                .px(px(theme::SPACING_MD))
        });

    let mut card = sheet::sheet_card()
        .p(px(theme::SPACING_MD))
        .flex_col()
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(move || badge_color().opacity(0.16))
                        .child(
                            text(badge_label)
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_color),
                        ),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                ),
        )
        .child(
            text(summary)
                .w_full()
                .text_size(px(theme::font_micro()))
                .text_color(theme::text_secondary),
        );

    if let Some(warning_text) = host_warning {
        card = card.child(
            view()
                .w_full()
                .px(px(theme::SPACING_SM))
                .py(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .border_1()
                .border_color(move || theme::accent_yellow().opacity(0.35))
                .bg(move || theme::accent_yellow().opacity(0.12))
                .flex_row()
                .items_start()
                .gap(px(theme::SPACING_XS))
                .child(
                    svg(icon(include_str!("../../assets/icons/triangle-alert.svg")))
                        .size(px(14.0))
                        .mt(px(2.0))
                        .flex_shrink_0()
                        .text_color(theme::accent_yellow),
                )
                .child(
                    text(warning_text)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::foreground),
                ),
        );
    }

    if let Some(btn) = action_control {
        card = card.child(view().w_full().flex_row().justify_end().child(btn));
    }

    card
}

/// Compact dismissible patch-release banner floating below the top safe area.
pub fn whats_new_subtle_banner(host: WhatsNewSubtleBannerHost) -> impl IntoElement {
    let visible = host.visible;
    when(
        move || visible.get(),
        move || {
            let version = host
                .version
                .get()
                .map(|v| v.to_string())
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
            let label = match copy::language() {
                copy::Language::SimplifiedChinese => format!("已更新到 v{version} · 查看更新内容"),
                copy::Language::TraditionalChinese => format!("已更新到 v{version} · 查看更新內容"),
                _ => format!("Updated to v{version} · See what changed"),
            };
            let on_open = host.on_open.clone();
            let on_dismiss = host.on_dismiss.clone();

            view()
                .absolute()
                .top(move || Length::from(safe_area().top + px(theme::SPACING_SM)))
                .left(move || {
                    let inset =
                        layout::sheet_horizontal_inset(window().width.0).max(theme::SPACING_MD);
                    Length::from(px(inset))
                })
                .right(move || {
                    let inset =
                        layout::sheet_horizontal_inset(window().width.0).max(theme::SPACING_MD);
                    Length::from(px(inset))
                })
                .z_index(18)
                .min_h(px(theme::TOUCH_TARGET))
                .rounded(px(theme::RADIUS_CARD))
                .border_1()
                .border_color(move || theme::accent_blue().opacity(0.45))
                .bg(theme::block_surface)
                .shadow_md()
                .flex_row()
                .items_center()
                .child(
                    button()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(theme::TOUCH_TARGET))
                        .pl(px(theme::SPACING_MD))
                        .pr(px(theme::SPACING_XS))
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .active(|style| style.opacity(0.7))
                        .on_press(move || on_open())
                        .child(
                            svg(icon(include_str!("../../assets/icons/sparkles.svg")))
                                .size(px(theme::ICON_SM))
                                .flex_shrink_0()
                                .text_color(theme::accent_blue),
                        )
                        .child(
                            text(label)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        ),
                )
                .child(
                    button()
                        .size(px(theme::TOUCH_TARGET))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.6))
                        .accessibility_label(copy::text("Dismiss", "关闭", "關閉"))
                        .on_press(move || on_dismiss())
                        .child(
                            svg(icon(include_str!("../../assets/icons/x.svg")))
                                .size(px(14.0))
                                .text_color(theme::text_secondary),
                        ),
                )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::geometry::Size;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;
    use vibex_ui::{
        LocalizedText, WHATS_NEW_SCHEMA_VERSION, WhatsNewPresentation, WhatsNewSurface,
    };

    fn sample_mobile_entry(version: &str, min_host: Option<&str>) -> WhatsNewEntry {
        WhatsNewEntry {
            schema: WHATS_NEW_SCHEMA_VERSION,
            version: version.to_string(),
            presentation: WhatsNewPresentation::Modal,
            items: vec![WhatsNewItem {
                id: format!("mobile-feat-{version}"),
                kind: WhatsNewItemKind::Highlight,
                surfaces: vec![WhatsNewSurface::Mobile],
                title: LocalizedText {
                    en: format!("Voice input {version}"),
                    zh_cn: Some(format!("语音输入 {version}")),
                    zh_tw: None,
                },
                summary: LocalizedText {
                    en: "Dictate directly with Desktop STT fallback.".to_string(),
                    zh_cn: Some("原生语音听写与桌面转写兜底。".to_string()),
                    zh_tw: None,
                },
                detail: None,
                action: None,
                requires_host_min_version: min_host.map(str::to_string),
                skip_if_feature_active: None,
            }],
        }
    }

    #[component]
    fn SheetHarness() -> impl IntoElement {
        copy::set_preference(copy::LanguagePreference::English);
        let open = signal(true);
        let entries = signal(vec![
            sample_mobile_entry("0.2.3", Some("0.2.3")),
            sample_mobile_entry("0.2.2", None),
            sample_mobile_entry("0.2.1", None),
        ]);
        let since_version = signal(Some("0.2.0".to_string()));
        let connected_host = signal(Some(SharedString::from("0.2.1")));
        let host = WhatsNewSheetHost {
            open,
            entries,
            since_version,
            connected_host_version: connected_host,
            on_close: Rc::new(move || open.set(false)),
            on_action: Rc::new(|_| {}),
            on_open_full_notes: Rc::new(|_| {}),
        };
        view().size_full().child(whats_new_sheet(host))
    }

    #[test]
    fn sheet_renders_items_host_mismatch_warning_and_folds_older_versions() {
        let mut cfg = EngineConfig::new(Root::of::<SheetHarness>());
        cfg.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(cfg).unwrap();
        app.wait_for("text:What's New").unwrap();
        app.wait_for("text:Voice input 0.2.3").unwrap();
        app.wait_for("text:Voice input 0.2.2").unwrap();
        app.wait_for("text:Show earlier updates (1)").unwrap();
        app.wait_for("text:Connected host is v0.2.1. Update your Desktop or Server to v0.2.3 to use this feature.")
            .unwrap();

        // Tapping the fold button reveals the third release.
        app.press("text:Show earlier updates (1)").unwrap();
        app.wait_for("text:Voice input 0.2.1").unwrap();
    }

    #[test]
    fn desktop_only_plugins_action_is_hidden_on_mobile() {
        assert!(!mobile_supports_action(&WhatsNewActionKind::OpenPlugins));
        assert!(mobile_supports_action(&WhatsNewActionKind::OpenPairing));
        assert!(mobile_supports_action(&WhatsNewActionKind::OpenBotLink));
        assert!(mobile_supports_action(
            &WhatsNewActionKind::OpenReleaseNotes
        ));
    }
}
