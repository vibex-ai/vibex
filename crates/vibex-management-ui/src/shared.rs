//! Shared Config Center visual primitives: unified 1120px workbench geometry,
//! compact section headers and filter docks, Vibex precision workbench cards
//! (full-width title + clamped body + aligned metadata/action footer rail),
//! framed detail identity plates, agent logo clusters, enablement matrices,
//! skeletons, validation banners, and native import views.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{ResourceAgentMatrixSourceKind, ResourceDiscoveryStatus};
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, agent_capsule, callout_banner, centered_stage,
    clamp_card_summary, empty_state, ghost_btn, icons, muted_pill, secondary_btn, section_card,
    skeleton_bar, status_badge, tonal_card, tonal_tooltip, with_alpha, workbench_breadcrumb_bar,
    workbench_card,
};

use crate::{bridge::AgentTargetInfo, i18n};

/// Unified centered single-canvas stage width shared across all five Config
/// Center sections (`1120px` outer minus `2 × 28px` padding = `1064px` inner
/// column, yielding 3 balanced `344px` cards with `16px` gaps on desktop).
pub const WORKBENCH_STAGE_MAX_WIDTH: f32 = 1120.0;

/// Unified detail & routing stage width for Providers & Gateway (matches
/// `WORKBENCH_STAGE_MAX_WIDTH` so all five sections share identical optical
/// rails and zero width jump).
pub const PROVIDERS_STAGE_MAX_WIDTH: f32 = 1120.0;

/// Centered reading-width stage for editors, imports, and detail sub-pages.
pub const DETAIL_STAGE_MAX_WIDTH: f32 = 1120.0;

/// Centered editorial writing canvas width for Prompts.
pub const PROMPT_WRITING_STAGE_MAX_WIDTH: f32 = 900.0;

/// Horizontal breathing room inside centered stages.
pub const STAGE_HORIZONTAL_PADDING: f32 = 28.0;

/// Breakpoint above which multi-panel detail layouts sit side-by-side.
pub const DETAIL_TWO_COL_MIN_WIDTH: f32 = 820.0;

/// Full-height centered workbench stage (`flex_1`, `min_h(0)`) for writing and
/// scrolling workbenches whose inner editor fills the remaining viewport.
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

/// Compact one-row section header shared by all five Config Center overviews:
/// `20px` SemiBold title + inline muted summary on the left, actions on the right.
pub fn workbench_section_header(
    title: impl Into<String>,
    summary: Option<String>,
    actions: Vec<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .flex_wrap()
        .items_baseline()
        .gap(px(10.0))
        .child(
            text(title.into())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(sub) = summary.filter(|s| !s.trim().is_empty()) {
        left = left.child(
            text(sub)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(12.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    for act in actions {
        right = right.child(act);
    }

    let row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left)
        .child(right);
    vibex_nsh_ui::bind_card_grid_reveal_slot(row, 0).into_element()
}

/// Wraps an arbitrary full-width block (section heading, hero card, empty
/// state, or detail stage) in the ambient page entrance wave at `slot`.
pub fn reveal_block(child: impl IntoElement, slot: usize) -> AnyElement {
    vibex_nsh_ui::bind_card_grid_reveal_slot(view().w_full().child(child), slot).into_element()
}

/// Subtle `1px × 16px` vertical separator inside unified horizontal toolbar docks.
pub fn toolbar_divider(theme: NshTheme) -> AnyElement {
    view()
        .w(px(1.0))
        .h(px(16.0))
        .mx(px(2.0))
        .bg(theme.divider_border)
        .flex_shrink_0()
        .into_element()
}

/// Unified single-row filter & search dock shared by all five section overviews.
pub fn workbench_toolbar_dock(left_controls: AnyElement, search_control: AnyElement) -> AnyElement {
    let row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .child(left_controls),
        )
        .child(search_control);
    vibex_nsh_ui::bind_card_grid_reveal_slot(row, 1).into_element()
}

/// Frameless fixed-size leading mark slot (`box_px × box_px`). Renders a
/// runtime-fetched data-URI image directly without an outer border box,
/// falling back cleanly to a generous bare monochrome SVG glyph.
pub fn resource_mark_slot(
    icon_data_uri: Option<&str>,
    fallback_icon: ImageSrc,
    box_px: f32,
    theme: NshTheme,
) -> View {
    let radius = (box_px * 0.22).clamp(6.0, 11.0);
    let inner_px = (box_px * 0.88).clamp(24.0, 44.0);
    let glyph_px = (box_px * 0.68).clamp(22.0, 34.0);

    let mut slot = view()
        .size(px(box_px))
        .rounded(px(radius))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .overflow_hidden();

    if let Some(uri) = icon_data_uri.filter(|s| !s.is_empty()) {
        if let Some(mono_svg) = icons::decode_monochrome_svg_data_uri(uri) {
            slot = slot.child(
                svg(ImageSrc::svg_markup(&mono_svg))
                    .size(px(glyph_px))
                    .text_color(theme.fg),
            );
        } else {
            slot = slot.child(
                image(ImageSrc::from(uri.to_string()))
                    .size(px(inner_px))
                    .rounded(px(radius)),
            );
        }
    } else {
        slot = slot.child(
            svg(fallback_icon)
                .size(px(glyph_px))
                .text_color(theme.fg_secondary),
        );
    }
    slot
}

/// Maximum number of Agent brand logos shown inline inside overview card
/// footers before collapsing the remainder into `{n}+`.
pub const CARD_AGENT_CLUSTER_MAX_VISIBLE: usize = 8;

/// Compact single-line row of enabled Agent brand marks shown on Provider,
/// Route Group, MCP, and Skill cards.
pub fn agent_logo_cluster(
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    theme: NshTheme,
) -> AnyElement {
    let ordered = ordered_fact_agents(enabled_agent_ids, agents);
    if ordered.is_empty() {
        return view().size(px(0.0)).into_element();
    }

    let agent_map: BTreeMap<&str, &AgentTargetInfo> =
        agents.iter().map(|a| (a.id.as_str(), a)).collect();

    let visible_count = ordered.len().min(CARD_AGENT_CLUSTER_MAX_VISIBLE);
    let visible = &ordered[..visible_count];
    let overflow = &ordered[visible_count..];

    let mut row = view().flex_row().items_center().gap(px(4.5)).min_w(px(0.0));

    for id in visible {
        let identity = agent_map
            .get(*id)
            .map(|a| a.brand_identity.as_str())
            .unwrap_or(*id);
        let label = agent_map
            .get(*id)
            .map(|a| a.display_name.as_str())
            .unwrap_or(*id);
        let logo = icons::agent_brand_logo(identity, false, 14.5, theme.fg, theme.fg_muted);
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .tooltip(tonal_tooltip(label, theme))
                .child(logo),
        );
    }

    if !overflow.is_empty() {
        let extra = overflow.len();
        let overflow_names: Vec<&str> = overflow
            .iter()
            .map(|id| {
                agent_map
                    .get(*id)
                    .map(|a| a.display_name.as_str())
                    .unwrap_or(*id)
            })
            .collect();
        row = row.child(
            view()
                .flex_shrink_0()
                .pl(px(1.5))
                .tooltip(tonal_tooltip(overflow_names.join(", "), theme))
                .child(
                    text(format!("{extra}+"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }

    row.into_element()
}

/// Precision hairline sidebar card row retained for compact secondary lists.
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
        theme.card_hover_bg
    } else {
        theme.card_surface
    };
    let hover_bg = theme.card_hover_bg;
    let border = if selected {
        theme.card_hover_border
    } else {
        theme.card_border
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
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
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

    button()
        .on_press(on_press)
        .w_full()
        .px(px(11.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(base_bg)
        .border_1()
        .border_color(border)
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(resource_mark_slot(icon_uri, fallback_icon, 36.0, theme))
        .child(text_col)
        .into_element()
}

/// Full-width tonal action button helper reserved for compact utility slots.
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
        .px(px(8.0))
        .rounded(px(6.0))
        .flex_shrink_0()
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            svg(icons::check())
                .size(px(12.5))
                .flex_shrink_0()
                .text_color(theme.success),
        )
        .child(
            text(label.into())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .into_element()
}

/// Soft semantic green `✓ Installed` capsule button for detail/pill contexts.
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
        .rounded(px(6.0))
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

/// Original Vibex precision workbench card shared across all five Config
/// Center sections (Agents, Providers, Route Groups, MCP, Skills, Prompts).
///
/// Anatomy:
/// - **Top row**: `36px` concentric icon tile + full-width title stack
///   (`min_w(0)` + `flex_shrink(1.0)` + `overflow_hidden()`) + optional compact
///   utility icon (`top_trailing`, e.g. favorite star or batch checkbox).
/// - **Middle**: clean 2-line description or endpoint/agent preview.
/// - **Bottom rail**: clean spacing pinning structured metadata on the left and
///   the isolated interactive action (`Toggle`, `Install`, `✓`) on the right so
///   every column aligns horizontally.
#[allow(clippy::too_many_arguments)]
pub fn catalog_card_frame(
    icon_tile: AnyElement,
    title: String,
    title_badge: Option<AnyElement>,
    subtitle: Option<String>,
    top_trailing: Option<AnyElement>,
    body_element: impl Into<Option<AnyElement>>,
    footer_meta: AnyElement,
    trailing_action: AnyElement,
    theme: NshTheme,
    on_open: impl Fn() + 'static,
) -> AnyElement {
    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(title)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(badge) = title_badge {
        title_row = title_row.child(view().flex_shrink_0().child(badge));
    }

    let mut identity_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(2.0))
        .child(title_row);

    if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
        identity_col = identity_col.child(
            text(sub)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let head_group = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(view().flex_shrink_0().child(icon_tile))
        .child(identity_col);

    let mut top_row = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(head_group);

    if let Some(util) = top_trailing {
        top_row = top_row.child(
            view()
                .flex_shrink_0()
                .on_press(|_: &PressEvent| {})
                .child(util),
        );
    }

    let mut top_content = view()
        .w_full()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(10.0))
        .child(top_row);

    if let Some(body) = body_element.into() {
        let body_block = view()
            .w_full()
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_col()
            .items_start()
            .child(body);
        top_content = top_content.child(body_block);
    }

    let footer_meta_block = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .child(footer_meta);

    let footer_rail = view()
        .w_full()
        .min_w(px(0.0))
        .pt(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(footer_meta_block)
        .child(
            view()
                .flex_shrink_0()
                .on_press(|_: &PressEvent| {})
                .child(trailing_action),
        );

    workbench_card(theme)
        .p(px(17.0))
        .gap(px(12.0))
        .justify_between()
        .overflow_hidden()
        .cursor_pointer()
        .on_press(on_open)
        .child(top_content)
        .child(footer_rail)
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

/// Compact footer metadata text for [`catalog_card_frame`].
pub fn card_footer_meta_text(
    label: impl Into<String>,
    monospace: bool,
    accent: Option<Hsla>,
    theme: NshTheme,
) -> AnyElement {
    let mut t = text(label.into())
        .w_full()
        .min_w(px(0.0))
        .text_size(px(11.5))
        .tabular_nums()
        .text_color(accent.unwrap_or(theme.fg_muted))
        .truncate();
    if monospace {
        t = t.font_family(SharedString::from("monospace"));
    }
    t.into_element()
}

/// One key-value specification inside a framed [`detail_identity_plate`].
pub struct DetailSpecItem {
    pub label: String,
    pub value: AnyElement,
}

impl DetailSpecItem {
    pub fn text(
        label: impl Into<String>,
        value: impl Into<String>,
        monospace: bool,
        theme: NshTheme,
    ) -> Self {
        let val_str = value.into();
        let show_tip = val_str.chars().count() >= 22;
        let tip_text = val_str.clone();
        let mut t = text(val_str)
            .w_full()
            .min_w(px(0.0))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(theme.fg)
            .truncate();
        if monospace {
            t = t.font_family(SharedString::from("monospace"));
        }
        let el: AnyElement = if show_tip {
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .tooltip(tonal_tooltip(tip_text, theme))
                .child(t)
                .into_element()
        } else {
            t.into_element()
        };
        Self {
            label: label.into(),
            value: el,
        }
    }

    pub fn custom(label: impl Into<String>, value: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            value: value.into_element(),
        }
    }
}

/// Unified framed identity banner plate rendered at the top of detail views
/// directly below [`workbench_breadcrumb_bar`].
#[allow(clippy::too_many_arguments)]
pub fn detail_identity_plate(
    icon_tile: AnyElement,
    title: String,
    title_badge: Option<AnyElement>,
    meta_line: Option<String>,
    summary: Option<String>,
    specs: Vec<DetailSpecItem>,
    theme: NshTheme,
) -> AnyElement {
    detail_identity_plate_with_extras(
        icon_tile,
        title,
        title_badge,
        meta_line,
        summary,
        specs,
        Vec::new(),
        None,
        theme,
    )
}

/// Framed identity banner plate with optional top-right action controls and an
/// inline footer section separated by a hairline divider.
#[allow(clippy::too_many_arguments)]
pub fn detail_identity_plate_with_extras(
    icon_tile: AnyElement,
    title: String,
    title_badge: Option<AnyElement>,
    meta_line: Option<String>,
    summary: Option<String>,
    specs: Vec<DetailSpecItem>,
    header_actions: Vec<AnyElement>,
    footer_extra: Option<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .child(
            text(title)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(19.0))
                .line_height(px(26.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );
    if let Some(badge) = title_badge {
        title_row = title_row.child(view().flex_shrink_0().pt(px(3.0)).child(badge));
    }

    let mut text_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(4.0))
        .child(title_row);

    if let Some(meta) = meta_line.filter(|s| !s.trim().is_empty()) {
        text_col = text_col.child(
            text(meta)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    if let Some(desc) = summary.filter(|s| !s.trim().is_empty()) {
        text_col = text_col.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .max_w(px(720.0))
                .overflow_hidden()
                .pt(px(3.0))
                .child(
                    text(desc)
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .line_height(px(20.0))
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    let identity_group = view()
        .flex_1()
        .min_w(px(260.0))
        .overflow_hidden()
        .flex_row()
        .items_start()
        .gap(px(14.0))
        .child(view().flex_shrink_0().child(icon_tile))
        .child(text_col);

    let mut top = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .items_start()
        .justify_between()
        .gap_x(px(16.0))
        .gap_y(px(12.0))
        .child(identity_group);

    if !header_actions.is_empty() {
        top = top.child(
            view()
                .flex_shrink_0()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .children(header_actions),
        );
    }

    let mut plate = tonal_card(theme).p(px(18.0)).gap(px(14.0)).child(top);

    if !specs.is_empty() {
        let mut spec_row = view()
            .w_full()
            .pt(px(12.0))
            .border_t_1()
            .border_color(theme.divider_border)
            .flex_row()
            .flex_wrap()
            .items_start()
            .gap_x(px(28.0))
            .gap_y(px(10.0));

        for spec in specs {
            spec_row = spec_row.child(
                view()
                    .min_w(px(110.0))
                    .max_w(px(260.0))
                    .overflow_hidden()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        text(spec.label)
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(
                        view()
                            .w_full()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(spec.value),
                    ),
            );
        }

        plate = plate.child(spec_row);
    }

    if let Some(extra) = footer_extra {
        plate = plate.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .pt(px(12.0))
                .border_t_1()
                .border_color(theme.divider_border)
                .child(extra),
        );
    }

    plate.into_element()
}

/// Maximum number of Agent brand logos shown inline inside a detail spec row
/// before collapsing remaining enabled Agents into a `{n}+` indicator.
pub const DETAIL_FACT_AGENTS_MAX_VISIBLE: usize = 8;

/// Deduplicate and sort enabled Agent IDs in canonical catalog order,
/// appending any unrecognized IDs deterministically at the end.
pub fn ordered_fact_agents<'a>(
    enabled_agent_ids: &'a [String],
    agents: &'a [AgentTargetInfo],
) -> Vec<&'a str> {
    let mut enabled_set: BTreeSet<&'a str> = BTreeSet::new();
    for id in enabled_agent_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            enabled_set.insert(trimmed);
        }
    }
    let mut ordered: Vec<&'a str> = Vec::with_capacity(enabled_set.len());
    for agent in agents {
        if enabled_set.remove(agent.id.as_str()) {
            ordered.push(agent.id.as_str());
        }
    }
    for remaining in enabled_set {
        ordered.push(remaining);
    }
    ordered
}

/// Compact inline row of up to 8 enabled Agent brand logos + `{n}+` overflow
/// counter for detail spec items.
pub fn facts_agents_summary(
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let ordered = ordered_fact_agents(enabled_agent_ids, agents);

    if ordered.is_empty() {
        return text(locale.tr("None", "未启用", "未啟用"))
            .w_full()
            .min_w(px(0.0))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_muted)
            .truncate()
            .into_element();
    }

    let agent_map: BTreeMap<&str, &AgentTargetInfo> =
        agents.iter().map(|a| (a.id.as_str(), a)).collect();

    let visible_count = ordered.len().min(DETAIL_FACT_AGENTS_MAX_VISIBLE);
    let visible = &ordered[..visible_count];
    let overflow = &ordered[visible_count..];

    let mut marks = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0();
    for id in visible {
        let identity = agent_map
            .get(*id)
            .map(|a| a.brand_identity.as_str())
            .unwrap_or(*id);
        let display_name = agent_map
            .get(*id)
            .map(|a| a.display_name.as_str())
            .unwrap_or(*id);
        marks = marks.child(
            view()
                .flex_row()
                .items_center()
                .justify_center()
                .tooltip(tonal_tooltip(display_name, theme))
                .child(icons::agent_brand_logo(
                    identity,
                    false,
                    15.0,
                    theme.fg,
                    theme.fg_muted,
                )),
        );
    }

    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_h(px(18.0))
        .min_w(px(0.0))
        .child(marks);

    if !overflow.is_empty() {
        let extra = overflow.len();
        let overflow_names: Vec<&str> = overflow
            .iter()
            .map(|id| {
                agent_map
                    .get(*id)
                    .map(|a| a.display_name.as_str())
                    .unwrap_or(*id)
            })
            .collect();
        let overflow_tip = locale.tr_fmt(
            "{n} more: {names}",
            "另有 {n} 个：{names}",
            "另有 {n} 個：{names}",
            &[
                ("n", extra.to_string()),
                ("names", overflow_names.join(", ")),
            ],
        );
        row = row.child(
            view()
                .flex_shrink_0()
                .tooltip(tonal_tooltip(overflow_tip, theme))
                .child(
                    text(format!("{extra}+"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }

    row.into_element()
}

/// Equal-height tonal skeleton placeholders shown while a list loads.
pub fn resource_sidebar_skeleton(count: usize, theme: NshTheme) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(8.0));
    for _ in 0..count {
        col = col.child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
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
                        .child(skeleton_bar(Some(140.0), 12.0, theme))
                        .child(skeleton_bar(Some(96.0), 10.0, theme)),
                ),
        );
    }
    col.into_element()
}

/// Geometry-matched precision card skeletons for all five section grids.
pub fn catalog_card_skeleton(theme: NshTheme) -> AnyElement {
    workbench_card(theme)
        .p(px(17.0))
        .gap(px(12.0))
        .child(
            view()
                .w_full()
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
                        .child(skeleton_bar(Some(148.0), 13.0, theme))
                        .child(skeleton_bar(Some(88.0), 10.0, theme)),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(skeleton_bar(None, 11.0, theme))
                .child(skeleton_bar(Some(180.0), 11.0, theme)),
        )
        .child(
            view()
                .w_full()
                .pt(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(skeleton_bar(Some(100.0), 10.0, theme))
                .child(skeleton_bar(Some(52.0), 22.0, theme)),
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

    let bar = workbench_breadcrumb_bar(
        section_label,
        title,
        None,
        vec![secondary_btn(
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
        )],
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        on_back,
    );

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

            let path_tip = row.source_path.clone();
            let mut info = view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(3.0))
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(row.display_name)
                                .flex_shrink(1.0)
                                .min_w(px(0.0))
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
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .tooltip(tonal_tooltip(path_tip, theme))
                        .child(
                            text(row.source_path)
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                );

            if let Some(detail) = row.detail.filter(|s| !s.trim().is_empty()) {
                info = info.child(
                    text(detail)
                        .w_full()
                        .min_w(px(0.0))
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
        .child(bar)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .smooth_wheel(true)
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    view()
                        .w_full()
                        .pt(px(20.0))
                        .pb(px(32.0))
                        .flex_col()
                        .gap(px(14.0))
                        .child(
                            text(subtitle)
                                .text_size(px(12.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(body_content),
                )),
        )
        .into_element()
}
