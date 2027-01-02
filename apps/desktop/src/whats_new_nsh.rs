//! Native Shell (`nsh` + `vibex-nsh-ui`) centered post-update "What's New"
//! modal dialog for Vibex Desktop (`WhatsNewNshRoot`).
//!
//! Renders bundled, localized, desktop-filtered highlights from
//! `vibex_ui::whats_new` with:
//! - Three-tier opaque tonal surfaces, crisp 1px hairlines, and hero header
//! - Smooth native NSH entrance motion for scrim, modal card, and expanded drawers
//! - Expandable per-item rich details supporting localized Markdown text,
//!   static images (PNG / JPEG / WebP / SVG), and animated images (GIF / WebP)
//! - Integrated click-to-zoom media lightbox (Escape closes lightbox first)
//! - Multi-version grouping and collapsible older releases.

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{
    element::{ImageSrc, overlay},
    prelude::*,
};
use vibex_nsh_ui::{
    NshBridge, NshLocale, NshTheme, NshThemePalette, NshUiAppearance, apply_ui_font, ghost_btn,
    icon_btn, icons, markdown_view, mix_hsla, modal_card_motion_spec, modal_scrim_motion_spec,
    outline_action_btn, page_enter_motion_spec, primary_btn, use_bridge_snapshot, with_alpha,
};
use vibex_ui::{
    DEFAULT_EXPANDED_RELEASES, WhatsNewActionKind, WhatsNewDetailBlock, WhatsNewEntry,
    WhatsNewItem, WhatsNewItemKind, split_expanded_and_folded,
};

pub const WHATS_NEW_DIALOG_MAX_WIDTH: f32 = 580.0;
pub const WHATS_NEW_DIALOG_MIN_WIDTH: f32 = 340.0;

/// Immutable snapshot pushed from the GPUI host into [`WhatsNewNshRoot`].
#[derive(Debug, Clone, PartialEq)]
pub struct WhatsNewNshSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub palette: NshThemePalette,
    pub appearance: NshUiAppearance,
    pub entries: Vec<WhatsNewEntry>,
    pub since_version: Option<String>,
    pub current_version: String,
    pub dialog_width_px: u32,
    pub max_body_height_px: u32,
    pub lightbox_max_width_px: u32,
    pub lightbox_max_height_px: u32,
}

impl Default for WhatsNewNshSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            palette: NshThemePalette::default_for_mode(false),
            appearance: NshUiAppearance::default(),
            entries: Vec::new(),
            since_version: None,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            dialog_width_px: WHATS_NEW_DIALOG_MAX_WIDTH as u32,
            max_body_height_px: 440,
            lightbox_max_width_px: 840,
            lightbox_max_height_px: 520,
        }
    }
}

/// Commands emitted from [`WhatsNewNshRoot`] back to the GPUI workbench host.
#[derive(Debug, Clone)]
pub enum WhatsNewNshCommand {
    Dismiss,
    TriggerAction(WhatsNewActionKind),
    OpenFullReleaseNotes(String),
    OpenUrl(String),
}

pub type WhatsNewNshBridge = NshBridge<Arc<WhatsNewNshSnapshot>, WhatsNewNshCommand>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct LightboxMedia {
    uri: String,
    title: String,
    caption: Option<String>,
    animated: bool,
}

/// Root Native Shell component for the centered desktop What's New dialog.
#[component]
pub fn WhatsNewNshRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot::<Arc<WhatsNewNshSnapshot>, WhatsNewNshCommand>();

    let expanded_all_releases = signal(false);
    let expanded_items: Signal<BTreeSet<String>> = signal(BTreeSet::new());
    let loaded_media: Signal<BTreeSet<String>> = signal(BTreeSet::new());
    let failed_media: Signal<BTreeSet<String>> = signal(BTreeSet::new());
    let lightbox: Signal<Option<LightboxMedia>> = signal(None);

    let scrim_motion = motion().entering(modal_scrim_motion_spec());
    let card_motion = motion().entering(modal_card_motion_spec());

    let b_esc = bridge.clone();
    on_key("Escape", move |_| {
        if lightbox.get_untracked().is_some() {
            lightbox.set(None);
        } else {
            b_esc.send(WhatsNewNshCommand::Dismiss);
        }
    });

    let b_backdrop = bridge.clone();
    let b_card = bridge.clone();

    let card_slot = view()
        .w_full()
        .max_w(px(WHATS_NEW_DIALOG_MAX_WIDTH))
        .bind_motion(&card_motion)
        .on_press(|_: &PressEvent| {})
        .child(dynamic(move || {
            let snap = snapshot.get();
            let theme = NshTheme::from_palette(snap.palette);
            let card = render_whats_new_card(
                &snap,
                theme,
                expanded_all_releases,
                expanded_items,
                loaded_media,
                failed_media,
                lightbox,
                b_card.clone(),
            );
            apply_ui_font(card, &snap.appearance).into_element()
        }));

    let lightbox_layer = dynamic(move || {
        let Some(media) = lightbox.get() else {
            return view().size(px(0.0)).into_element();
        };
        let snap = snapshot.get();
        let theme = NshTheme::from_palette(snap.palette);
        render_media_lightbox(&snap, &media, theme, lightbox)
    });

    view()
        .relative()
        .size_full()
        .child(
            view()
                .size_full()
                .bind_motion(&scrim_motion)
                .bg(move || NshTheme::from_palette(snapshot.get().palette).modal_scrim())
                .flex_col()
                .items_center()
                .justify_center()
                .p(px(16.0))
                .on_press(move |_: &PressEvent| {
                    if lightbox.get_untracked().is_some() {
                        lightbox.set(None);
                    } else {
                        b_backdrop.send(WhatsNewNshCommand::Dismiss);
                    }
                })
                .child(card_slot),
        )
        .child(lightbox_layer)
}

#[allow(clippy::too_many_arguments)]
fn render_whats_new_card(
    snap: &WhatsNewNshSnapshot,
    theme: NshTheme,
    expanded_all_releases: Signal<bool>,
    expanded_items: Signal<BTreeSet<String>>,
    loaded_media: Signal<BTreeSet<String>>,
    failed_media: Signal<BTreeSet<String>>,
    lightbox: Signal<Option<LightboxMedia>>,
    bridge: Arc<WhatsNewNshBridge>,
) -> View {
    let locale = snap.locale;
    let locale_tag = locale.bcp47();
    let latest_version = snap
        .entries
        .first()
        .map(|entry| entry.version.clone())
        .unwrap_or_else(|| snap.current_version.clone());
    let multi_release = snap.entries.len() > 1;
    let subtitle = format_subtitle(snap, locale, multi_release);

    let (expanded_slice, folded_slice) = if expanded_all_releases.get() {
        (snap.entries.as_slice(), &[][..])
    } else {
        split_expanded_and_folded(&snap.entries, DEFAULT_EXPANDED_RELEASES)
    };
    let hidden_count = folded_slice.len();
    let any_expandable = expanded_slice
        .iter()
        .any(|entry| entry.items.iter().any(WhatsNewItem::has_detail));

    // Hero Header
    let header_bg = mix_hsla(
        theme.shell_bg(),
        theme.info,
        if theme.dark { 0.085 } else { 0.048 },
    );
    let icon_tile_border = with_alpha(theme.info, if theme.dark { 0.28 } else { 0.18 });
    let mut version_pill_text = text(format!("v{latest_version}"))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .tabular_nums()
        .text_color(theme.info);
    if let Some(code_font) = snap.appearance.code_font_shared() {
        version_pill_text = version_pill_text.font_family(code_font);
    } else {
        version_pill_text = version_pill_text.font_family(SharedString::from("monospace"));
    }

    let b_close = bridge.clone();
    let header = view()
        .w_full()
        .flex_shrink_0()
        .bg(header_bg)
        .px(px(22.0))
        .pt(px(20.0))
        .pb(px(16.0))
        .border_b_1()
        .border_color(theme.divider_border)
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(14.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(13.0))
                .child(
                    view()
                        .size(px(40.0))
                        .flex_shrink_0()
                        .rounded(px(12.0))
                        .bg(theme.status_pill_bg(theme.info))
                        .border_1()
                        .border_color(icon_tile_border)
                        .items_center()
                        .justify_center()
                        .child(svg(icons::sparkles()).size(px(19.0)).text_color(theme.info)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(locale.tr(
                                        "What's new in Vibex",
                                        "Vibex 更新亮点",
                                        "Vibex 更新亮點",
                                    ))
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .px(px(8.5))
                                        .py(px(2.5))
                                        .rounded_full()
                                        .bg(theme.status_pill_bg(theme.info))
                                        .border_1()
                                        .border_color(icon_tile_border)
                                        .child(version_pill_text),
                                ),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(12.5))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            28.0,
            14.0,
            theme.fg_muted,
            false,
            theme,
            move || b_close.send(WhatsNewNshCommand::Dismiss),
        ));

    // Scrollable Body
    let inner_media_width = (snap.dialog_width_px as f32 - 76.0).clamp(240.0, 504.0);
    let mut body_col = view()
        .w_full()
        .flex_col()
        .px(px(22.0))
        .py(px(16.0))
        .gap(px(10.0));

    for (idx, entry) in expanded_slice.iter().enumerate() {
        if multi_release {
            let group_label = if idx == 0 {
                locale.tr_fmt(
                    "v{ver} · Current",
                    "v{ver} · 当前版本",
                    "v{ver} · 目前版本",
                    &[("ver", entry.version.clone())],
                )
            } else {
                format!("v{}", entry.version)
            };
            let mut label_text = text(group_label)
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted);
            if let Some(code_font) = snap.appearance.code_font_shared() {
                label_text = label_text.font_family(code_font);
            } else {
                label_text = label_text.font_family(SharedString::from("monospace"));
            }
            let mut group_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(label_text)
                .child(view().flex_1().h(px(1.0)).bg(theme.divider_border));
            if idx > 0 {
                group_row = group_row.pt(px(6.0));
            }
            body_col = body_col.child(group_row);
        }

        for item in &entry.items {
            let item_key = format!("{}:{}", entry.version, item.id);
            if item.has_detail() {
                let key_for_memo = item_key.clone();
                let item_expanded = computed(move || expanded_items.get().contains(&key_for_memo));
                let item_owned = item.clone();
                let bridge_item = bridge.clone();
                let locale_tag_owned = locale_tag.to_string();
                body_col = body_col.child(dynamic(move || {
                    let is_expanded = item_expanded.get();
                    render_item_card(
                        &item_key,
                        &item_owned,
                        is_expanded,
                        inner_media_width,
                        locale,
                        &locale_tag_owned,
                        theme,
                        expanded_items,
                        loaded_media,
                        failed_media,
                        lightbox,
                        bridge_item.clone(),
                    )
                    .into_element()
                }));
            } else {
                body_col = body_col.child(render_item_card(
                    &item_key,
                    item,
                    false,
                    inner_media_width,
                    locale,
                    locale_tag,
                    theme,
                    expanded_items,
                    loaded_media,
                    failed_media,
                    lightbox,
                    bridge.clone(),
                ));
            }
        }
    }

    if hidden_count > 0 {
        let expand_label = locale.tr_fmt(
            "Show earlier updates ({count})",
            "展开更早的 {count} 个版本",
            "展開更早的 {count} 個版本",
            &[("count", hidden_count.to_string())],
        );
        body_col = body_col.child(view().w_full().pt(px(2.0)).flex_row().child(ghost_btn(
            expand_label,
            Some(icons::chevron_right()),
            false,
            false,
            28.0,
            theme,
            move || expanded_all_releases.set(true),
        )));
    }

    if any_expandable {
        let any_expanded = computed(move || !expanded_items.get().is_empty());
        body_col = body_col.child(dynamic(move || {
            if any_expanded.get() {
                return view().h(px(0.0)).into_element();
            }
            view()
                .w_full()
                .pt(px(2.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .child(
                    svg(icons::info())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr(
                        "Click highlighted items to expand rich guides and previews",
                        "点击带详情标识的卡片可展开图文与动图演示",
                        "點擊帶詳情標示的卡片可展開圖文與動圖示範",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                )
                .into_element()
        }));
    }

    // Footer
    let b_notes = bridge.clone();
    let version_for_notes = latest_version;
    let b_got_it = bridge;
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .px(px(22.0))
        .py(px(13.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .bg(theme.footer_bg())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(ghost_btn(
            locale.tr("Full release notes", "完整发布说明", "完整發佈說明"),
            Some(icons::external_link()),
            false,
            false,
            30.0,
            theme,
            move || {
                b_notes.send(WhatsNewNshCommand::OpenFullReleaseNotes(
                    version_for_notes.clone(),
                ));
            },
        ))
        .child(primary_btn(
            locale.tr("Got it", "知道了", "知道了"),
            None,
            false,
            32.0,
            theme,
            move || b_got_it.send(WhatsNewNshCommand::Dismiss),
        ));

    view()
        .w_full()
        .flex_col()
        .overflow_hidden()
        .rounded(px(16.0))
        .bg(theme.shell_bg())
        .border_1()
        .border_color(theme.card_border)
        .shadow_lg()
        .child(header)
        .child(
            scroll()
                .w_full()
                .max_h(px(snap.max_body_height_px as f32))
                .child(body_col),
        )
        .child(footer)
}

#[allow(clippy::too_many_arguments)]
fn render_item_card(
    item_key: &str,
    item: &WhatsNewItem,
    is_expanded: bool,
    inner_media_width: f32,
    locale: NshLocale,
    locale_tag: &str,
    theme: NshTheme,
    expanded_items: Signal<BTreeSet<String>>,
    loaded_media: Signal<BTreeSet<String>>,
    failed_media: Signal<BTreeSet<String>>,
    lightbox: Signal<Option<LightboxMedia>>,
    bridge: Arc<WhatsNewNshBridge>,
) -> View {
    let (badge_label, badge_color) = match item.kind {
        WhatsNewItemKind::Highlight => (locale.tr("New", "新功能", "新功能"), theme.info),
        WhatsNewItemKind::Tip => (locale.tr("Tip", "小提示", "小提示"), theme.warning),
        WhatsNewItemKind::Fix => (locale.tr("Fix", "修复", "修復"), theme.success),
        WhatsNewItemKind::Breaking => (locale.tr("Change", "变更", "變更"), theme.danger),
    };

    let has_detail = item.has_detail();
    let title = item.title.resolve(locale_tag).to_string();
    let summary = item.summary.resolve(locale_tag).to_string();

    let base_bg = if is_expanded {
        mix_hsla(
            theme.elevated_card_bg(),
            badge_color,
            if theme.dark { 0.05 } else { 0.028 },
        )
    } else {
        theme.elevated_card_bg()
    };
    let hover_bg = mix_hsla(base_bg, theme.fg, if theme.dark { 0.045 } else { 0.025 });
    let border_color = if is_expanded {
        with_alpha(badge_color, if theme.dark { 0.36 } else { 0.26 })
    } else {
        theme.card_border
    };
    let hover_border = if is_expanded {
        with_alpha(badge_color, if theme.dark { 0.48 } else { 0.36 })
    } else {
        theme.card_hover_border
    };

    let mut top_trailing = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(6.0));

    if let Some(action) = &item.action {
        let label = action.label.resolve(locale_tag).to_string();
        let kind = action.kind.clone();
        let b_action = bridge.clone();
        top_trailing =
            top_trailing.child(view().flex_shrink_0().on_press(|_: &PressEvent| {}).child(
                outline_action_btn(label, None, false, 26.0, theme, move || {
                    b_action.send(WhatsNewNshCommand::TriggerAction(kind.clone()))
                }),
            ));
    }

    if has_detail {
        let chev_bg = if is_expanded {
            theme.status_pill_bg(badge_color)
        } else {
            theme.tile_surface
        };
        let chev_color = if is_expanded {
            badge_color
        } else {
            theme.fg_muted
        };
        top_trailing = top_trailing.child(
            view()
                .size(px(24.0))
                .rounded(px(7.0))
                .bg(chev_bg)
                .border_1()
                .border_color(if is_expanded {
                    with_alpha(badge_color, 0.24)
                } else {
                    theme.tile_border
                })
                .items_center()
                .justify_center()
                .child(
                    svg(if is_expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(13.0))
                    .text_color(chev_color),
                ),
        );
    }

    let mut header_block = view()
        .w_full()
        .px(px(14.0))
        .py(px(13.0))
        .flex_col()
        .gap(px(7.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_shrink_0()
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded(px(6.0))
                                .bg(theme.status_pill_bg(badge_color))
                                .child(
                                    text(badge_label)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(badge_color),
                                ),
                        )
                        .child(
                            text(title.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(top_trailing),
        )
        .child(
            text(summary)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(theme.fg_secondary),
        );

    if let Some(detail) = item.detail.as_ref()
        && !detail.blocks.is_empty()
        && !is_expanded
    {
        let (cue_icon, cue_label) = if detail.has_animated_media() {
            (
                icons::play(),
                locale.tr(
                    "View animated preview",
                    "展开查看动态演示",
                    "展開查看動態示範",
                ),
            )
        } else if detail.has_media() {
            (
                icons::eye(),
                locale.tr("View visual guide", "展开查看图文详情", "展開查看圖文詳情"),
            )
        } else {
            (
                icons::book_open(),
                locale.tr("Read details", "展开查看详情", "展開查看詳情"),
            )
        };
        header_block = header_block.child(
            view()
                .pt(px(2.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    svg(cue_icon)
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(badge_color),
                )
                .child(
                    text(cue_label)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(badge_color),
                ),
        );
    }

    if has_detail {
        let toggle_key = item_key.to_string();
        header_block = header_block
            .cursor_pointer()
            .transition_colors()
            .duration(130.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .on_press(move |_: &PressEvent| {
                toggle_expanded_item(expanded_items, &toggle_key);
            });
    }

    let mut card = view()
        .w_full()
        .flex_col()
        .overflow_hidden()
        .rounded(px(12.0))
        .bg(base_bg)
        .border_1()
        .border_color(border_color)
        .transition_colors()
        .duration(140.0)
        .ease_out();
    if has_detail {
        card = card.hover(move |s| s.border_color(hover_border));
    }
    card = card.child(header_block);

    if is_expanded
        && let Some(detail) = item.detail.as_ref()
        && !detail.blocks.is_empty()
    {
        let reveal_motion = motion().entering(page_enter_motion_spec());
        let mut drawer = view()
            .w_full()
            .flex_col()
            .border_t_1()
            .border_color(theme.divider_border)
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(13.0))
            .gap(px(11.0))
            .bind_motion(&reveal_motion);

        for (block_idx, block) in detail.blocks.iter().enumerate() {
            let block_key = format!("{item_key}:b{block_idx}");
            drawer = drawer.child(render_detail_block(
                &block_key,
                &title,
                block,
                inner_media_width,
                locale,
                locale_tag,
                theme,
                loaded_media,
                failed_media,
                lightbox,
                bridge.clone(),
            ));
        }

        let collapse_key = item_key.to_string();
        drawer = drawer.child(view().w_full().pt(px(2.0)).flex_row().justify_end().child(
            ghost_btn(
                locale.tr("Collapse", "收起详情", "收合詳情"),
                Some(icons::chevron_up()),
                false,
                false,
                26.0,
                theme,
                move || toggle_expanded_item(expanded_items, &collapse_key),
            ),
        ));

        card = card.child(drawer);
    }

    card
}

#[allow(clippy::too_many_arguments)]
fn render_detail_block(
    block_key: &str,
    item_title: &str,
    block: &WhatsNewDetailBlock,
    inner_media_width: f32,
    locale: NshLocale,
    locale_tag: &str,
    theme: NshTheme,
    loaded_media: Signal<BTreeSet<String>>,
    failed_media: Signal<BTreeSet<String>>,
    lightbox: Signal<Option<LightboxMedia>>,
    bridge: Arc<WhatsNewNshBridge>,
) -> AnyElement {
    match block {
        WhatsNewDetailBlock::Text { content } => {
            let body = content.resolve(locale_tag).to_string();
            let b_url = bridge;
            view()
                .w_full()
                .child(markdown_view(body, "", theme, move |url| {
                    b_url.send(WhatsNewNshCommand::OpenUrl(url));
                }))
                .into_element()
        }
        WhatsNewDetailBlock::Image { alt, caption, .. } => {
            let animated = block.is_animated_media();
            let aspect = block.aspect_ratio_value();
            let frame_h = (inner_media_width / aspect).clamp(150.0, 290.0);
            let resolved_uri = block.resolve_media_uri(locale_tag, theme.dark);
            let caption_text = caption
                .as_ref()
                .map(|c| c.resolve(locale_tag).to_string())
                .filter(|c| !c.is_empty());
            let alt_text = alt
                .as_ref()
                .map(|a| a.resolve(locale_tag).to_string())
                .filter(|a| !a.is_empty());

            let media_locale_bucket = if locale_tag.trim().to_ascii_lowercase().starts_with("zh") {
                "zh"
            } else {
                "en"
            };
            let media_key = format!(
                "{block_key}:{media_locale_bucket}:{}",
                if theme.dark { "dark" } else { "light" }
            );
            let is_remote = resolved_uri
                .as_deref()
                .is_some_and(|u| u.starts_with("https://"));
            let err_check_key = media_key.clone();
            let is_failed_memo = computed(move || failed_media.get().contains(&err_check_key));
            let load_check_key = media_key.clone();
            let is_loaded_memo = computed(move || loaded_media.get().contains(&load_check_key));
            let item_title_owned = item_title.to_string();
            let caption_for_stage = caption_text.clone();
            let alt_for_stage = alt_text.clone();

            let stage = dynamic(move || {
                let is_failed = resolved_uri.is_none() || is_failed_memo.get();
                if let Some(uri) = resolved_uri.clone().filter(|_| !is_failed) {
                    let load_key = media_key.clone();
                    let err_key = media_key.clone();
                    let lb_media = LightboxMedia {
                        uri: uri.clone(),
                        title: item_title_owned.clone(),
                        caption: caption_for_stage.clone().or_else(|| alt_for_stage.clone()),
                        animated,
                    };
                    let hover_border = theme.card_hover_border;

                    let mut box_view = view()
                        .relative()
                        .w_full()
                        .h(px(frame_h))
                        .rounded(px(10.0))
                        .overflow_hidden()
                        .bg(theme.field_bg(true))
                        .border_1()
                        .border_color(theme.tile_border)
                        .cursor_pointer()
                        .transition_colors()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.border_color(hover_border))
                        .on_press(move |_: &PressEvent| {
                            lightbox.set(Some(lb_media.clone()));
                        })
                        .child(
                            image(ImageSrc::from(uri))
                                .w_full()
                                .h_full()
                                .object_fit(ResizeMode::Contain)
                                .fade_duration(160.0)
                                .on_load(
                                    move |_: &nsh_core::geometry::Size<
                                        nsh_core::geometry::DevicePixels,
                                    >| {
                                        insert_media_flag(loaded_media, &load_key);
                                    },
                                )
                                .on_error(move |_: &str| {
                                    insert_media_flag(failed_media, &err_key);
                                }),
                        );

                    if is_remote {
                        box_view = box_view.child(dynamic(move || {
                            if is_loaded_memo.get() {
                                return view().size(px(0.0)).into_element();
                            }
                            view()
                                .absolute()
                                .inset_0()
                                .items_center()
                                .justify_center()
                                .child(
                                    text(locale.tr(
                                        "Loading preview",
                                        "正在加载预览",
                                        "正在載入預覽",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted),
                                )
                                .into_element()
                        }));
                    }

                    if animated {
                        box_view = box_view.child(
                            view()
                                .absolute()
                                .top(px(8.0))
                                .left(px(8.0))
                                .px(px(7.5))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(with_alpha(theme.shell_bg(), 0.86))
                                .border_1()
                                .border_color(theme.card_border)
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    svg(icons::play())
                                        .size(px(10.0))
                                        .flex_shrink_0()
                                        .text_color(theme.info),
                                )
                                .child(
                                    text(locale.tr("GIF", "动图", "動圖"))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                ),
                        );
                    }

                    box_view = box_view.child(
                        view()
                            .absolute()
                            .top(px(8.0))
                            .right(px(8.0))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded_full()
                            .bg(with_alpha(theme.shell_bg(), 0.82))
                            .border_1()
                            .border_color(theme.card_border)
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                svg(icons::eye())
                                    .size(px(11.0))
                                    .flex_shrink_0()
                                    .text_color(theme.fg_secondary),
                            )
                            .child(
                                text(locale.tr("Zoom", "放大", "放大"))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary),
                            ),
                    );

                    box_view.into_element()
                } else {
                    let fallback_msg = alt_for_stage.clone().unwrap_or_else(|| {
                        locale
                            .tr(
                                "Preview unavailable offline",
                                "离线状态下暂无法加载预览图",
                                "離線狀態下暫時無法載入預覽圖",
                            )
                            .to_string()
                    });
                    view()
                        .w_full()
                        .min_h(px(76.0))
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(10.0))
                        .bg(theme.field_bg(true))
                        .border_1()
                        .border_color(theme.tile_border)
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::alert_triangle())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(fallback_msg)
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        )
                        .into_element()
                }
            });

            let mut container = view().w_full().flex_col().gap(px(5.0)).child(stage);
            if let Some(cap) = caption_text {
                container = container.child(
                    text(cap)
                        .w_full()
                        .px(px(2.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                );
            }
            container.into_element()
        }
    }
}

fn render_media_lightbox(
    snap: &WhatsNewNshSnapshot,
    media: &LightboxMedia,
    theme: NshTheme,
    lightbox: Signal<Option<LightboxMedia>>,
) -> AnyElement {
    let locale = snap.locale;
    let enter_motion = motion().entering(modal_card_motion_spec());
    let img_height = (snap.lightbox_max_height_px.saturating_sub(112) as f32).clamp(200.0, 520.0);

    let mut header_left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(media.title.clone())
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if media.animated {
        header_left = header_left.child(
            view()
                .flex_shrink_0()
                .px(px(7.0))
                .py(px(2.0))
                .rounded_full()
                .bg(theme.status_pill_bg(theme.info))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(svg(icons::play()).size(px(10.0)).text_color(theme.info))
                .child(
                    text(locale.tr("GIF", "动图", "動圖"))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.info),
                ),
        );
    }

    let mut card = view()
        .w_full()
        .max_w(px(snap.lightbox_max_width_px as f32))
        .rounded(px(16.0))
        .bg(theme.shell_bg())
        .border_1()
        .border_color(theme.card_border)
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .bind_motion(&enter_motion)
        .on_press(|_: &PressEvent| {})
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(18.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(header_left)
                .child(icon_btn(
                    icons::x_mark(),
                    28.0,
                    14.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || lightbox.set(None),
                )),
        )
        .child(
            view().w_full().p(px(14.0)).child(
                view()
                    .w_full()
                    .h(px(img_height))
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .bg(theme.field_bg(true))
                    .border_1()
                    .border_color(theme.tile_border)
                    .items_center()
                    .justify_center()
                    .child(
                        image(ImageSrc::from(media.uri.clone()))
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Contain)
                            .fade_duration(120.0),
                    ),
            ),
        );

    if let Some(caption) = media.caption.as_ref() {
        card = card.child(
            view()
                .w_full()
                .px(px(18.0))
                .pb(px(14.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    text(caption.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    button()
                        .on_press(move || lightbox.set(None))
                        .px(px(10.0))
                        .h(px(26.0))
                        .rounded(px(7.0))
                        .bg(theme.tile_surface)
                        .border_1()
                        .border_color(theme.control_border)
                        .items_center()
                        .justify_center()
                        .child(
                            text(locale.tr("Close", "关闭", "關閉"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        ),
                ),
        );
    }

    let card = apply_ui_font(card, &snap.appearance);
    let scrim_motion = motion().entering(modal_scrim_motion_spec());

    overlay()
        .inset_0()
        .on_cancel(move || lightbox.set(None))
        .bg(theme.modal_scrim())
        .bind_motion(&scrim_motion)
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .on_press(move |_: &PressEvent| lightbox.set(None))
        .child(card)
        .into_element()
}

fn format_subtitle(snap: &WhatsNewNshSnapshot, locale: NshLocale, multi_release: bool) -> String {
    match snap.since_version.as_deref() {
        Some(since) if multi_release => locale.tr_fmt(
            "{count} releases since v{since}",
            "自 v{since} 以来共有 {count} 个版本的主要更新",
            "自 v{since} 以來共有 {count} 個版本的主要更新",
            &[
                ("since", since.to_string()),
                ("count", snap.entries.len().to_string()),
            ],
        ),
        Some(since) => locale.tr_fmt(
            "Highlights since v{since}",
            "自 v{since} 更新以来的主要亮点与提示",
            "自 v{since} 更新以來的主要亮點與提示",
            &[("since", since.to_string())],
        ),
        None => locale
            .tr(
                "Highlights and tips from this release",
                "本次版本的主要新功能亮点与使用提示",
                "本次版本的主要新功能亮點與使用提示",
            )
            .to_string(),
    }
}

fn toggle_expanded_item(expanded: Signal<BTreeSet<String>>, key: &str) {
    let mut next = expanded.get_untracked();
    if !next.remove(key) {
        next.insert(key.to_string());
    }
    expanded.set(next);
}

fn insert_media_flag(set_signal: Signal<BTreeSet<String>>, key: &str) {
    let mut next = set_signal.get_untracked();
    if next.insert(key.to_string()) {
        set_signal.set(next);
    }
}
