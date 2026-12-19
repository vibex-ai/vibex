//! Shared Config Center visual primitives: identity icon tiles, strict
//! zero-overlap 2-row catalog cards, calm grouped management rows, detail hero
//! headers, asymmetric 2-column detail layouts, inspector side cards, agent
//! enablement matrices, skeletons, validation callouts, and native import views.

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{ResourceAgentMatrixSourceKind, ResourceDiscoveryStatus};
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, agent_capsule, callout_banner, centered_stage,
    clamp_card_summary, empty_state, ghost_btn, icons, mix_hsla, muted_pill, quiet_back_btn,
    secondary_btn, section_card, skeleton_bar, status_badge, tonal_tooltip, with_alpha,
    workbench_card,
};

use crate::{bridge::AgentTargetInfo, i18n};

/// Centered single-canvas stage width shared across Agents, MCP, and Skills
/// grids and detail views (`1024px` outer minus `2 × 32px` padding = `960px`
/// inner column, yielding 3 crisp `312px` cards on desktop).
pub const WORKBENCH_STAGE_MAX_WIDTH: f32 = 1024.0;

/// Centered detail & routing stage width for Providers & Gateway.
pub const PROVIDERS_STAGE_MAX_WIDTH: f32 = 1080.0;

/// Centered reading-width stage for editors, imports, and detail sub-pages
/// (matches `WORKBENCH_STAGE_MAX_WIDTH` so list → detail transitions never jump).
pub const DETAIL_STAGE_MAX_WIDTH: f32 = 1024.0;

/// Centered editorial writing canvas width for Prompts.
pub const PROMPT_WRITING_STAGE_MAX_WIDTH: f32 = 860.0;

/// Horizontal breathing room inside centered stages.
pub const STAGE_HORIZONTAL_PADDING: f32 = 32.0;

/// Breakpoint above which detail views render an asymmetric 2-column body.
pub const DETAIL_TWO_COL_MIN_WIDTH: f32 = 820.0;

/// Full-height centered workbench stage (`flex_1`, `min_h(0)`) for split views
/// whose inner editor or list fills the remaining viewport height.
pub fn centered_full_height_stage(
    max_width_px: f32,
    horizontal_padding_px: f32,
    child: impl IntoElement,
) -> View {
    view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_row()
        .items_stretch()
        .justify_center()
        .child(
            view()
                .w_full()
                .max_w(px(max_width_px))
                .h_full()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .px(px(horizontal_padding_px))
                .flex_col()
                .child(child),
        )
}

/// Fixed-size Tier 2 leading mark slot (`box_px × box_px`) with crisp 1px
/// inner hairline. Renders a runtime-fetched data-URI image when available,
/// falling back cleanly to a crisp monochrome SVG glyph.
pub fn resource_mark_slot(
    icon_data_uri: Option<&str>,
    fallback_icon: ImageSrc,
    box_px: f32,
    theme: NshTheme,
) -> View {
    let radius = (box_px * 0.27).clamp(7.0, 15.0);
    let inner_px = (box_px * 0.72).clamp(18.0, 38.0);
    let glyph_px = (box_px * 0.48).clamp(15.0, 26.0);

    let mut slot = view()
        .size(px(box_px))
        .rounded(px(radius))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .overflow_hidden();

    if let Some(uri) = icon_data_uri.filter(|s| !s.is_empty()) {
        slot = slot.child(
            image(ImageSrc::from(uri.to_string()))
                .size(px(inner_px))
                .rounded(px((radius - 3.0).max(5.0))),
        );
    } else {
        slot = slot.child(
            svg(fallback_icon)
                .size(px(glyph_px))
                .text_color(theme.fg_secondary),
        );
    }
    slot
}

/// Expressive identity tile for catalog items (MCP servers & Skills).
///
/// Renders the item's fetched icon when available; otherwise derives a calm,
/// theme-aware tinted surface from `seed` with a crisp monogram or fallback
/// glyph so dense catalogs stay immediately scannable instead of uniform gray.
pub fn catalog_identity_tile(
    seed: &str,
    display_name: &str,
    icon_data_uri: Option<&str>,
    fallback_icon: ImageSrc,
    box_px: f32,
    theme: NshTheme,
) -> View {
    if icon_data_uri.is_some_and(|s| !s.is_empty()) {
        return resource_mark_slot(icon_data_uri, fallback_icon, box_px, theme);
    }

    let radius = (box_px * 0.27).clamp(8.0, 15.0);
    let accent = deterministic_tile_accent(seed, theme);
    let bg = mix_hsla(
        theme.card_surface,
        accent,
        if theme.dark { 0.20 } else { 0.12 },
    );
    let border = with_alpha(accent, if theme.dark { 0.28 } else { 0.22 });
    let fg = if theme.dark {
        mix_hsla(accent, theme.fg, 0.35)
    } else {
        accent
    };

    let inner: AnyElement = if let Some(monogram) = extract_tile_monogram(display_name) {
        let font_px = (box_px * 0.38).clamp(13.0, 22.0);
        text(monogram)
            .text_size(px(font_px))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .into_element()
    } else {
        let glyph_px = (box_px * 0.48).clamp(16.0, 26.0);
        svg(fallback_icon)
            .size(px(glyph_px))
            .text_color(fg)
            .into_element()
    };

    view()
        .size(px(box_px))
        .rounded(px(radius))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(inner)
}

fn deterministic_tile_accent(seed: &str, theme: NshTheme) -> Hsla {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    theme.chart_color((hash as usize) % 6)
}

fn extract_tile_monogram(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_start_matches('@')
        .split(['/', ':'])
        .next_back()
        .unwrap_or(raw)
        .trim();

    let mut words = cleaned
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());

    let first = words.next()?;
    let c1 = first.chars().next()?;
    if !c1.is_ascii_alphabetic() {
        return None;
    }

    if let Some(second) = words.next()
        && let Some(c2) = second.chars().next()
        && c2.is_ascii_alphabetic()
    {
        return Some(format!(
            "{}{}",
            c1.to_ascii_uppercase(),
            c2.to_ascii_uppercase()
        ));
    }

    Some(c1.to_ascii_uppercase().to_string())
}

/// Quiet non-box `✓ Installed` indicator for catalog cards so grids stay calm
/// when many entries are already installed.
pub fn quiet_installed_indicator(
    label: impl Into<String>,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.surface_hover;
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .h(px(26.0))
        .px(px(7.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            svg(icons::check())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.success),
        )
        .child(
            text(label.into())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .into_element()
}

/// Soft semantic green `✓ Installed` capsule button kept for detail/pill contexts.
pub fn installed_capsule_btn(
    label: impl Into<String>,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = with_alpha(theme.success, if theme.dark { 0.14 } else { 0.10 });
    let hover_bg = with_alpha(theme.success, if theme.dark { 0.22 } else { 0.16 });
    let border = with_alpha(theme.success, if theme.dark { 0.30 } else { 0.24 });

    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .h(px(height_px))
        .px(px(9.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(bg)
        .border_1()
        .border_color(border)
        .transition_colors()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(
            svg(icons::check())
                .size(px(11.5))
                .flex_shrink_0()
                .text_color(theme.success),
        )
        .child(
            text(label.into())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.success)
                .truncate(),
        )
        .into_element()
}

/// Strict 2-row, zero-overlap card frame shared by Agents, MCP Discover, and
/// Skills Discover.
///
/// Layout invariants:
/// - Leading `40px` icon tile + flex-shrinking identity stack (`min_w(0)` +
///   `overflow_hidden()`) so long titles NEVER collide with badges or actions.
/// - Trailing action control sits as an independent sibling (`flex_shrink_0`)
///   so action clicks never bubble into card navigation.
/// - Body renders a clean 2-line clamped description with zero internal
///   dividers or noisy footer strips.
#[allow(clippy::too_many_arguments)]
pub fn catalog_card_frame(
    icon_tile: AnyElement,
    title: String,
    title_badge: Option<AnyElement>,
    subtitle: String,
    trailing_action: AnyElement,
    body_element: AnyElement,
    theme: NshTheme,
    on_open: impl Fn() + 'static,
) -> AnyElement {
    let on_open = Arc::new(on_open);
    let on_open_head = on_open.clone();
    let on_open_body = on_open;

    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            text(title.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(badge) = title_badge {
        title_row = title_row.child(view().flex_shrink_0().child(badge));
    }

    let identity_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(2.0))
        .child(title_row)
        .child(
            text(subtitle)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    let head_trigger = button()
        .on_press(move || on_open_head())
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .bg(rgba(0x00000000))
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(view().flex_shrink_0().child(icon_tile))
        .child(identity_col);

    let header_row = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(head_trigger)
        .child(view().flex_shrink_0().child(trailing_action));

    let body_trigger = button()
        .on_press(move || on_open_body())
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .bg(rgba(0x00000000))
        .flex_col()
        .items_start()
        .child(body_element);

    workbench_card(theme)
        .p(px(15.0))
        .gap(px(10.0))
        .overflow_hidden()
        .child(header_row)
        .child(body_trigger)
        .into_element()
}

/// Standard 2-line clamped description element for [`catalog_card_frame`].
pub fn card_summary_text(summary: &str, muted: bool, theme: NshTheme) -> AnyElement {
    let clamped = clamp_card_summary(summary, 96);
    view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(38.0))
        .overflow_hidden()
        .child(
            text(clamped)
                .w_full()
                .text_size(px(12.5))
                .line_height(px(19.0))
                .number_of_lines(2u32)
                .text_overflow(nsh_core::EllipsizeMode::Tail)
                .text_color(if muted {
                    theme.fg_muted
                } else {
                    theme.fg_secondary
                }),
        )
        .into_element()
}

/// Calm single-column management row rendered inside `grouped_list_card` for
/// Installed MCP servers and Installed Skills.
#[allow(clippy::too_many_arguments)]
pub fn installed_list_row(
    icon_tile: AnyElement,
    title: String,
    subtitle: String,
    trailing_meta: Option<AnyElement>,
    status_el: AnyElement,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.card_hover_bg;

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .flex_shrink_0();
    if let Some(meta) = trailing_meta {
        right = right.child(meta);
    }
    right = right.child(status_el).child(
        svg(icons::chevron_right())
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(theme.fg_muted),
    );

    button()
        .on_press(on_press)
        .w_full()
        .min_h(px(62.0))
        .px(px(16.0))
        .py(px(11.0))
        .bg(rgba(0x00000000))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(view().flex_shrink_0().child(icon_tile))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            text(title)
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(right)
        .into_element()
}

/// Open-canvas detail hero header (`56px` icon tile + `22px` title + meta line
/// + readable `580px`-capped summary + right action cluster).
#[allow(clippy::too_many_arguments)]
pub fn detail_hero_header(
    icon_tile: AnyElement,
    title: String,
    title_badge: Option<AnyElement>,
    meta_line: Option<String>,
    summary: Option<String>,
    actions: Vec<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            text(title)
                .text_size(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );
    if let Some(badge) = title_badge {
        title_row = title_row.child(badge);
    }

    let mut text_col = view()
        .flex_1()
        .min_w(px(220.0))
        .flex_col()
        .gap(px(4.0))
        .child(title_row);

    if let Some(meta) = meta_line.filter(|s| !s.trim().is_empty()) {
        text_col = text_col.child(
            text(meta)
                .text_size(px(12.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    if let Some(desc) = summary.filter(|s| !s.trim().is_empty()) {
        text_col = text_col.child(
            view().max_w(px(580.0)).pt(px(3.0)).child(
                text(desc)
                    .text_size(px(13.5))
                    .line_height(px(20.5))
                    .text_color(theme.fg_secondary),
            ),
        );
    }

    let mut actions_row = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .pt(px(2.0))
        .flex_shrink_0();
    for act in actions {
        actions_row = actions_row.child(act);
    }

    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_start()
        .justify_between()
        .gap(px(16.0))
        .child(
            view()
                .flex_1()
                .min_w(px(260.0))
                .flex_row()
                .items_start()
                .gap(px(16.0))
                .child(view().flex_shrink_0().child(icon_tile))
                .child(text_col),
        )
        .child(actions_row)
        .into_element()
}

/// Asymmetric 2-column detail body pairing a `1fr` primary reading and
/// configuration column with a `292px` right inspector sidebar on wide
/// viewports, stacking cleanly into one column on narrower windows.
pub fn asymmetric_detail_columns(
    available_width_px: f32,
    main: AnyElement,
    sidebar: AnyElement,
) -> AnyElement {
    if available_width_px >= DETAIL_TWO_COL_MIN_WIDTH {
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(28.0))
            .child(view().flex_1().min_w(px(0.0)).flex_col().child(main))
            .child(
                view()
                    .w(px(292.0))
                    .flex_shrink_0()
                    .flex_col()
                    .gap(px(14.0))
                    .child(sidebar),
            )
            .into_element()
    } else {
        view()
            .w_full()
            .flex_col()
            .gap(px(20.0))
            .child(main)
            .child(sidebar)
            .into_element()
    }
}

/// Right-hand inspector box card (`Before you install`, `Publisher`, `Runtime`).
pub fn inspector_card(title: &str, rows: Vec<AnyElement>, theme: NshTheme) -> AnyElement {
    let mut body = view().w_full().flex_col();
    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            body = body.child(view().w_full().h(px(1.0)).bg(theme.divider_border));
        }
        body = body.child(row);
    }

    view()
        .w_full()
        .p(px(15.0))
        .rounded(px(13.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_col()
        .gap(px(10.0))
        .child(
            text(title.to_string())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(body)
        .into_element()
}

/// One structured note row inside an [`inspector_card`] (icon + title + detail).
pub fn inspector_note_row(
    icon: ImageSrc,
    icon_color: Hsla,
    title: impl Into<String>,
    detail: impl Into<String>,
    theme: NshTheme,
) -> AnyElement {
    view()
        .w_full()
        .py(px(9.0))
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(
            view().pt(px(2.0)).flex_shrink_0().child(
                svg(icon)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(icon_color),
            ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(title.into())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    text(detail.into())
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .text_color(theme.fg_muted),
                ),
        )
        .into_element()
}

/// Compact inline stack of Agent brand marks + summary label for detail
/// `facts_strip` cells.
pub fn facts_agents_summary(
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let added_agents: Vec<&AgentTargetInfo> = agents.iter().filter(|a| a.added).collect();
    let display_ids: Vec<&str> = if enabled_agent_ids.is_empty() {
        Vec::new()
    } else {
        enabled_agent_ids.iter().map(String::as_str).collect()
    };

    let all_added_enabled = !added_agents.is_empty()
        && added_agents
            .iter()
            .all(|a| display_ids.contains(&a.id.as_str()));

    let label = if display_ids.is_empty() {
        locale
            .tr("No agents", "未分配 Agent", "未分配 Agent")
            .to_string()
    } else if all_added_enabled {
        locale
            .tr("All added agents", "所有已添加 Agent", "所有已新增 Agent")
            .to_string()
    } else {
        locale.tr_fmt(
            "{n} agents",
            "{n} 个 Agent",
            "{n} 個 Agent",
            &[("n", display_ids.len().to_string())],
        )
    };

    let agent_map: BTreeMap<&str, &AgentTargetInfo> =
        agents.iter().map(|a| (a.id.as_str(), a)).collect();

    let mut row = view().flex_row().items_center().gap(px(6.0)).min_w(px(0.0));

    if !display_ids.is_empty() {
        let mut marks = view()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .flex_shrink_0();
        for id in display_ids.iter().take(4) {
            let identity = agent_map
                .get(*id)
                .map(|a| a.brand_identity.as_str())
                .unwrap_or(*id);
            marks = marks.child(icons::agent_brand_logo(
                identity,
                false,
                14.0,
                theme.fg,
                theme.fg_muted,
            ));
        }
        row = row.child(marks);
    }

    row.child(
        text(label)
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    )
    .into_element()
}

/// Compact row of enabled Agent brand marks shown on MCP / Skills sidebar items.
pub fn agent_logo_cluster(
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    theme: NshTheme,
) -> AnyElement {
    if enabled_agent_ids.is_empty() {
        return view().size(px(0.0)).into_element();
    }

    let max_visible = 5usize;
    let mut row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(4.0))
        .pt(px(2.0));

    let agent_map: BTreeMap<&str, &AgentTargetInfo> =
        agents.iter().map(|a| (a.id.as_str(), a)).collect();

    for id in enabled_agent_ids.iter().take(max_visible) {
        let identity = agent_map
            .get(id.as_str())
            .map(|a| a.brand_identity.as_str())
            .unwrap_or(id.as_str());
        let label = agent_map
            .get(id.as_str())
            .map(|a| a.display_name.as_str())
            .unwrap_or(id.as_str());
        let logo = icons::agent_brand_logo(identity, false, 12.0, theme.fg, theme.fg_muted);
        row = row.child(
            view()
                .size(px(20.0))
                .rounded(px(6.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .flex_row()
                .items_center()
                .justify_center()
                .tooltip(tonal_tooltip(label, theme))
                .child(logo),
        );
    }

    if enabled_agent_ids.len() > max_visible {
        let extra = enabled_agent_ids.len() - max_visible;
        row = row.child(
            view()
                .h(px(20.0))
                .px(px(5.0))
                .rounded(px(6.0))
                .bg(theme.tile_surface)
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    text(format!("+{extra}"))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }

    row.into_element()
}

/// Quiet borderless sidebar list row for Prompts and single-sidebar workspaces.
#[allow(clippy::too_many_arguments)]
pub fn resource_sidebar_row(
    title: String,
    subtitle: String,
    icon_uri: Option<&str>,
    fallback_icon: ImageSrc,
    enabled: bool,
    selected: bool,
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base_bg: Hsla = if selected {
        theme.surface_active
    } else {
        rgba(0x00000000).into()
    };
    let hover_bg = if selected {
        theme.surface_active
    } else {
        theme.surface_hover
    };
    let dot_color = if enabled {
        theme.success
    } else {
        theme.fg_muted
    };

    let mut text_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(2.0))
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(title)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    view()
                        .size(px(6.5))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(dot_color),
                ),
        )
        .child(
            text(subtitle)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if !enabled_agent_ids.is_empty() {
        text_col = text_col.child(agent_logo_cluster(enabled_agent_ids, agents, theme));
    }

    let leading: AnyElement = if icon_uri.is_some() {
        resource_mark_slot(icon_uri, fallback_icon, 30.0, theme).into_element()
    } else {
        view()
            .pt(px(2.0))
            .flex_shrink_0()
            .child(
                svg(fallback_icon)
                    .size(px(15.0))
                    .flex_shrink_0()
                    .text_color(if selected { theme.fg } else { theme.fg_muted }),
            )
            .into_element()
    };

    button()
        .on_press(on_press)
        .w_full()
        .px(px(10.0))
        .py(px(9.0))
        .rounded(px(9.0))
        .bg(base_bg)
        .flex_row()
        .items_start()
        .gap(px(9.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(leading)
        .child(text_col)
        .into_element()
}

/// Equal-height tonal skeleton placeholders shown while a resource list loads.
pub fn resource_sidebar_skeleton(count: usize, theme: NshTheme) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(6.0));
    for _ in 0..count {
        col = col.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(9.0))
                .bg(theme.card_surface)
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(skeleton_bar(Some(32.0), 32.0, theme))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(skeleton_bar(Some(120.0), 12.0, theme))
                        .child(skeleton_bar(Some(84.0), 10.0, theme)),
                ),
        );
    }
    col.into_element()
}

/// Geometry-matched catalog card skeletons for Agents, MCP, and Skills grids.
pub fn catalog_card_skeleton(theme: NshTheme) -> AnyElement {
    workbench_card(theme)
        .p(px(15.0))
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(11.0))
                .child(skeleton_bar(Some(40.0), 40.0, theme))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(skeleton_bar(Some(132.0), 13.0, theme))
                        .child(skeleton_bar(Some(84.0), 10.0, theme)),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(skeleton_bar(None, 11.0, theme))
                .child(skeleton_bar(Some(170.0), 11.0, theme)),
        )
        .into_element()
}

/// Semantic validation result banner shown on MCP / Skill detail pages.
pub fn validation_result_banner(
    message: &str,
    failed: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let tone = if failed { theme.danger } else { theme.success };
    let icon = if failed {
        icons::alert_triangle()
    } else {
        icons::check_circle()
    };
    let prefix = if failed {
        locale.tr("Validation failed", "验证未通过", "驗證未通過")
    } else {
        locale.tr("Validation passed", "验证通过", "驗證通過")
    };
    callout_banner(icon, format!("{prefix}: {message}"), tone, None, theme)
}

/// Entry descriptor for one Agent in an enablement matrix card.
#[derive(Clone, Debug)]
pub struct MatrixAgentRow {
    pub agent_id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub enabled: bool,
    pub source_kind: Option<ResourceAgentMatrixSourceKind>,
}

/// Clean Agent Enablement Matrix card with `Enable all` / `Disable all` bulk
/// actions and wrapping interactive `agent_capsule` toggles.
#[allow(clippy::too_many_arguments)]
pub fn agent_enablement_matrix_card(
    rows: Vec<MatrixAgentRow>,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    on_toggle_agent: impl Fn(String, bool) + 'static,
    on_toggle_all: impl Fn(bool) + 'static,
) -> AnyElement {
    let on_toggle_agent = Arc::new(on_toggle_agent);
    let on_toggle_all = Arc::new(on_toggle_all);
    let all_enabled = !rows.is_empty() && rows.iter().all(|r| r.enabled);
    let any_enabled = rows.iter().any(|r| r.enabled);

    let on_enable_all = on_toggle_all.clone();
    let on_disable_all = on_toggle_all;

    let actions = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(ghost_btn(
            locale.tr("Enable all", "全部启用", "全部啟用"),
            None,
            false,
            disabled || all_enabled || rows.is_empty(),
            26.0,
            theme,
            move || on_enable_all(true),
        ))
        .child(ghost_btn(
            locale.tr("Disable all", "全部停用", "全部停用"),
            None,
            false,
            disabled || !any_enabled,
            26.0,
            theme,
            move || on_disable_all(false),
        ))
        .into_element();

    let body = if rows.is_empty() {
        view()
            .p(px(10.0))
            .child(
                text(locale.tr(
                    "No agents added yet. Add an agent in the Agents section first.",
                    "尚未添加任何 Agent，请先在 Agents 分区中添加。",
                    "尚未新增任何 Agent，請先在 Agents 分區中新增。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element()
    } else {
        let mut grid = view()
            .w_full()
            .p(px(8.0))
            .flex_row()
            .flex_wrap()
            .gap(px(8.0));
        for row in rows {
            let cb = on_toggle_agent.clone();
            let id = row.agent_id.clone();
            let next = !row.enabled;
            let source_hint = row.source_kind.map(|src| {
                format!(
                    "{} · {}",
                    if row.enabled {
                        locale.tr("Enabled", "已启用", "已啟用")
                    } else {
                        locale.tr("Disabled", "已停用", "已停用")
                    },
                    i18n::matrix_source_label(src, locale)
                )
            });

            let capsule = agent_capsule(
                &row.brand_identity,
                row.display_name,
                row.enabled,
                disabled,
                None,
                theme,
                move || cb(id.clone(), next),
                None,
            );
            let wrapped = if let Some(tip) = source_hint {
                view()
                    .tooltip(tonal_tooltip(tip, theme))
                    .child(capsule)
                    .into_element()
            } else {
                capsule
            };
            grid = grid.child(wrapped);
        }
        grid.into_element()
    };

    section_card(
        Some(locale.tr("Agent enablement", "Agent 启用范围", "Agent 啟用範圍")),
        Some(locale.tr(
            "Choose which added agents can access this resource.",
            "选择哪些已添加的 Agent 可以使用该资源。",
            "選擇哪些已新增的 Agent 可以使用該資源。",
        )),
        Some(actions),
        vec![body],
        theme,
    )
    .into_element()
}

/// Normalized candidate row for the shared Native Import view (MCP or Skills).
#[derive(Clone, Debug)]
pub struct ImportCandidateRow {
    pub discovery_id: String,
    pub display_name: String,
    pub source_agent: String,
    pub source_path: String,
    pub status: ResourceDiscoveryStatus,
    pub detail: Option<String>,
    pub can_import: bool,
}

/// Shared centered Native Import workbench for discovering and importing
/// locally configured MCP servers or Skills from installed Agents.
#[allow(clippy::too_many_arguments)]
pub fn native_import_view(
    section_label: &'static str,
    title: &'static str,
    subtitle: &'static str,
    discovering: bool,
    busy_import: bool,
    rows: Vec<ImportCandidateRow>,
    locale: NshLocale,
    theme: NshTheme,
    on_back: impl Fn() + 'static,
    on_detect: impl Fn() + 'static,
    on_import: impl Fn(String) + 'static,
) -> AnyElement {
    let on_import = Arc::new(on_import);

    let header = view()
        .w_full()
        .flex_shrink_0()
        .pt(px(24.0))
        .pb(px(16.0))
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(quiet_back_btn(section_label, theme, on_back))
                        .child(secondary_btn(
                            if discovering {
                                locale.tr("Detecting", "检测中", "偵測中")
                            } else {
                                locale.tr("Detect again", "重新检测", "重新偵測")
                            },
                            Some(icons::refresh()),
                            discovering,
                            false,
                            28.0,
                            theme,
                            on_detect,
                        )),
                )
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(title)
                                .text_size(px(22.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(12.5))
                                .text_color(theme.fg_muted),
                        ),
                ),
        ));

    let body_content: AnyElement = if discovering {
        view()
            .w_full()
            .py(px(8.0))
            .flex_col()
            .gap(px(10.0))
            .child(resource_sidebar_skeleton(4, theme))
            .into_element()
    } else if rows.is_empty() {
        view()
            .w_full()
            .py(px(12.0))
            .child(empty_state(
                icons::download(),
                locale.tr("No import candidates", "未发现可导入项", "未發現可匯入項"),
                Some(
                    locale
                        .tr(
                            "Scan local agent configs again after configuring items in external agents.",
                            "在本地其他 Agent 中新增配置后，可点击右上角重新检测。",
                            "在本地其他 Agent 中新增設定後，可點擊右上角重新偵測。",
                        )
                        .to_string(),
                ),
                None,
                theme,
            ))
            .into_element()
    } else {
        let mut list_rows: Vec<AnyElement> = Vec::with_capacity(rows.len());

        for row in rows {
            let tone = match row.status {
                ResourceDiscoveryStatus::Importable => theme.success,
                ResourceDiscoveryStatus::AlreadyImported => theme.info,
                ResourceDiscoveryStatus::Unsupported => theme.warning,
                ResourceDiscoveryStatus::Error => theme.danger,
            };
            let cb = on_import.clone();
            let discovery_id = row.discovery_id.clone();

            let mut info = view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(3.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            text(row.display_name)
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(muted_pill(row.source_agent, false, theme))
                        .child(status_badge(
                            i18n::discovery_status_label(row.status, locale),
                            tone,
                        )),
                )
                .child(
                    text(row.source_path)
                        .w_full()
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );

            if let Some(detail) = row.detail.filter(|s| !s.trim().is_empty()) {
                info = info.child(
                    text(detail)
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary),
                );
            }

            let action_btn = if row.can_import {
                accent_cta_btn(
                    locale.tr("Import", "导入", "匯入"),
                    None,
                    busy_import,
                    28.0,
                    theme,
                    move || cb(discovery_id.clone()),
                )
            } else {
                secondary_btn(
                    locale.tr("Imported", "已导入", "已匯入"),
                    None,
                    true,
                    false,
                    28.0,
                    theme,
                    || {},
                )
            };

            list_rows.push(
                view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(13.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(14.0))
                    .child(info)
                    .child(action_btn)
                    .into_element(),
            );
        }

        vibex_nsh_ui::grouped_list_card(list_rows, 16.0, theme)
            .mb(px(32.0))
            .into_element()
    };

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    body_content,
                )),
        )
        .into_element()
}
