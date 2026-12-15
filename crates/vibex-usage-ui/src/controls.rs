//! Reusable NSH primitives, filter dropdown popovers, active filter chips,
//! segmented controls, banners, and loading skeletons for the Usage Statistics
//! dashboard.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{AgentUsageFilterOption, AgentUsageStatisticsRequest};

use crate::{
    bridge::{UsageBridge, UsageCommand, UsageFilterKind, UsageLocale},
    format::{
        USAGE_CHART_HEIGHT, USAGE_LOADING_TABLE_ROWS, USAGE_SESSION_FILTER_MENU_WIDTH,
        USAGE_SUMMARY_METRIC_COUNT, USAGE_SUMMARY_TILE_HEIGHT, bounded_usage_session_filter_label,
        summary_columns,
    },
    icons,
    theme::{UsageTheme, mix_hsla, with_alpha},
};

/// Shared borderless grouped card chrome: solid tonal plate, 12px radius, zero outline.
pub fn usage_card(theme: UsageTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_card)
}

/// Compact borderless semantic status pill (soft tint, tabular numerals).
pub fn status_badge(label: impl Into<String>, color: Hsla) -> View {
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(2.5))
        .rounded_full()
        .bg(with_alpha(color, 0.14))
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(color),
        )
}

/// Borderless elevated tooltip card passed to `.tooltip(...)`.
pub fn usage_tooltip(message: impl Into<String>, theme: UsageTheme) -> View {
    view()
        .max_w(px(320.0))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_elevated)
        .shadow_md()
        .child(
            text(message.into())
                .text_size(px(11.0))
                .text_color(theme.fg),
        )
}

/// One segment entry for [`segmented_control`].
pub struct SegmentItem {
    pub label: String,
    pub icon: Option<ImageSrc>,
}

/// Borderless segmented control: recessed tonal track with a raised solid pill.
///
/// Pass `on_card = true` when the control sits inside a `surface_card` plate so
/// the track recesses cleanly against the card; pass `on_card = false` directly
/// on `canvas_bg`.
pub fn segmented_control(
    items: Vec<SegmentItem>,
    active_index: usize,
    on_card: bool,
    height_px: f32,
    theme: UsageTheme,
    on_select: impl Fn(usize) + 'static,
) -> View {
    let on_select = Arc::new(on_select);
    let inner_h = (height_px - 4.0).max(18.0);

    let mut track = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(height_px))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(theme.segmented_track(on_card));

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_index;
        let on_select = on_select.clone();
        let bg = if selected {
            theme.surface_tile
        } else {
            rgba(0x00000000).into()
        };
        let hover_bg = if selected {
            theme.surface_tile
        } else {
            theme.surface_hover
        };
        let fg = if selected { theme.fg } else { theme.fg_muted };

        let mut seg = button()
            .on_press(move || on_select(idx))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(inner_h))
            .px(px(9.0))
            .rounded(px(6.0))
            .flex_shrink_0()
            .bg(bg)
            .transition_all()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .active(|s| s.opacity(0.86));

        if selected {
            seg = seg.shadow_sm();
        }

        if let Some(ic) = item.icon {
            seg = seg.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }

        seg = seg.child(
            text(item.label)
                .text_size(px(11.5))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .truncate(),
        );

        track = track.child(seg);
    }

    track
}

/// Borderless solid secondary button for toolbar and section utilities.
///
/// Pass `elevated = true` when the button sits inside a `surface_card` plate so
/// it steps cleanly to `surface_tile`; pass `elevated = false` on canvas ground
/// or inside a `surface_tile` sub-card so it uses `surface_card`.
#[allow(clippy::too_many_arguments)]
pub fn secondary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    elevated: bool,
    height_px: f32,
    theme: UsageTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let base_bg = if elevated {
        theme.surface_tile
    } else {
        theme.surface_card
    };
    let hover = mix_hsla(base_bg, theme.fg, if theme.dark { 0.08 } else { 0.055 });
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(base_bg)
        .opacity(if disabled { 0.48 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.84));

    if let Some(ic) = icon {
        btn = btn.child(
            svg(ic)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        );
    }

    btn.child(
        text(label.into())
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    )
}

/// Low-emphasis ghost button for inline toggles (expand/collapse, legend chips).
pub fn ghost_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    active: bool,
    disabled: bool,
    height_px: f32,
    theme: UsageTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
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
        .h(px(height_px))
        .px(px(8.0))
        .rounded(px(6.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.82));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }

    btn.child(
        text(label.into())
            .text_size(px(11.5))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate(),
    )
}

pub fn filter_icon(kind: UsageFilterKind) -> ImageSrc {
    match kind {
        UsageFilterKind::Agent => icons::bot(),
        UsageFilterKind::Project => icons::folder(),
        UsageFilterKind::ModelSource => icons::database(),
        UsageFilterKind::Model => icons::sparkles(),
        UsageFilterKind::Session => icons::message_square(),
    }
}

pub fn filter_dimension_label(kind: UsageFilterKind, locale: UsageLocale) -> &'static str {
    match kind {
        UsageFilterKind::Agent => locale.tr("Agent", "Agent", "Agent"),
        UsageFilterKind::ModelSource => locale.tr("Model source", "模型来源", "模型來源"),
        UsageFilterKind::Model => locale.tr("Model", "模型", "模型"),
        UsageFilterKind::Project => locale.tr("Project", "项目", "專案"),
        UsageFilterKind::Session => locale.tr("Session", "会话", "會話"),
    }
}

pub fn filter_all_label(kind: UsageFilterKind, locale: UsageLocale) -> &'static str {
    match kind {
        UsageFilterKind::Agent => locale.tr("All agents", "全部 Agent", "全部 Agent"),
        UsageFilterKind::ModelSource => {
            locale.tr("All model sources", "全部模型来源", "全部模型來源")
        }
        UsageFilterKind::Model => locale.tr("All models", "全部模型", "全部模型"),
        UsageFilterKind::Project => locale.tr("All projects", "全部项目", "全部專案"),
        UsageFilterKind::Session => locale.tr("All sessions", "全部会话", "全部會話"),
    }
}

/// Cross-filter borderless tonal dropdown trigger button (shows icon, active
/// selection or dimension name, and chevron).
pub fn filter_trigger_btn(
    kind: UsageFilterKind,
    label: String,
    is_filtered: bool,
    is_open: bool,
    theme: UsageTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let bg = if is_open {
        mix_hsla(
            theme.surface_card,
            theme.fg,
            if theme.dark { 0.11 } else { 0.08 },
        )
    } else if is_filtered {
        with_alpha(theme.primary, if theme.dark { 0.17 } else { 0.12 })
    } else {
        theme.surface_card
    };
    let fg = if is_filtered || is_open {
        theme.fg
    } else {
        theme.fg_secondary
    };
    let icon_fg = if is_filtered {
        theme.primary
    } else if is_open {
        theme.fg
    } else {
        theme.fg_secondary
    };
    let hover_bg = if is_filtered {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.18 })
    } else {
        mix_hsla(
            theme.surface_card,
            theme.fg,
            if theme.dark { 0.08 } else { 0.055 },
        )
    };

    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .max_w(px(210.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.opacity(0.84))
        .child(
            svg(filter_icon(kind))
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(icon_fg),
        )
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(if is_filtered {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .truncate(),
        )
        .child(
            svg(if is_open {
                icons::chevron_up()
            } else {
                icons::chevron_down()
            })
            .size(px(12.0))
            .flex_shrink_0()
            .text_color(theme.fg_secondary),
        )
}

/// Anchored borderless multi-select dropdown popover for a cross-filter dimension.
///
/// Automatically provides an instant client-side search box when `options.len() >= 8`
/// and bounds long session titles while preserving the full title in `.tooltip(...)`.
#[allow(clippy::too_many_arguments)]
pub fn filter_dropdown_popover(
    kind: UsageFilterKind,
    options: &[AgentUsageFilterOption],
    selected: &[String],
    search_signal: Signal<String>,
    locale: UsageLocale,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
    on_close: impl Fn() + 'static,
) -> View {
    let menu_width = if kind == UsageFilterKind::Session {
        USAGE_SESSION_FILTER_MENU_WIDTH
    } else {
        260.0
    };
    let show_search = options.len() >= 8;
    let query_raw = search_signal.get();
    let query_lower = query_raw.trim().to_ascii_lowercase();

    let filtered_options: Vec<&AgentUsageFilterOption> = options
        .iter()
        .filter(|opt| {
            query_lower.is_empty()
                || opt.label.to_ascii_lowercase().contains(&query_lower)
                || opt.id.to_ascii_lowercase().contains(&query_lower)
        })
        .collect();

    let on_close = Arc::new(on_close);
    let mut popover = view()
        .flex_col()
        .w(px(menu_width))
        .max_w(px(menu_width))
        .rounded(px(12.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .p(px(6.0))
        .gap(px(4.0));

    if show_search {
        let search_sig = search_signal;
        let has_q = !query_raw.is_empty();
        let search_bar = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .bg(theme.surface_card)
            .child(
                svg(icons::search())
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_secondary),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    input()
                        .w_full()
                        .value(query_raw)
                        .placeholder(locale.tr("Filter options…", "搜索选项…", "搜尋選項…"))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.fg)
                        .text_size(px(11.5))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| {
                            search_sig.set(val.to_string());
                        }),
                ),
            )
            .child(if has_q {
                let clear_sig = search_signal;
                button()
                    .on_press(move || clear_sig.set(String::new()))
                    .size(px(18.0))
                    .rounded(px(4.0))
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        svg(icons::x_mark())
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_secondary),
                    )
                    .into_element()
            } else {
                view().w(px(0.0)).into_element()
            });
        popover = popover.child(search_bar);
    }

    // "All <dimension>" clear item
    let is_all = selected.is_empty();
    let b_clear = bridge.clone();
    let close_after_clear = on_close.clone();
    let all_row = button()
        .on_press(move || {
            b_clear.send(UsageCommand::ClearFilter(kind));
            close_after_clear();
        })
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .h(px(28.0))
        .px(px(8.0))
        .mb(px(2.0))
        .rounded(px(7.0))
        .bg(if is_all {
            with_alpha(theme.primary, if theme.dark { 0.16 } else { 0.10 })
        } else {
            theme.surface_subtle
        })
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            text(filter_all_label(kind, locale))
                .text_size(px(12.0))
                .font_weight(if is_all {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(theme.fg)
                .truncate(),
        )
        .child(if is_all {
            svg(icons::check())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.primary)
                .into_element()
        } else {
            view().size(px(14.0)).flex_shrink_0().into_element()
        });
    popover = popover.child(all_row);

    // Scrollable options list
    let mut list = view().flex_col().w_full().gap(px(2.0));
    if filtered_options.is_empty() {
        list = list.child(
            view()
                .w_full()
                .py(px(14.0))
                .items_center()
                .justify_center()
                .child(
                    text(locale.tr("No matching options", "无匹配选项", "無符合選項"))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        );
    } else {
        for option in filtered_options {
            let checked = selected.contains(&option.id);
            let id = option.id.clone();
            let b_toggle = bridge.clone();
            let full_label = option.label.clone();
            let display_label = if kind == UsageFilterKind::Session {
                bounded_usage_session_filter_label(&full_label)
            } else {
                full_label.clone()
            };

            let row = button()
                .on_press(move || {
                    b_toggle.send(UsageCommand::ToggleFilter {
                        kind,
                        id: id.clone(),
                    });
                })
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(if checked {
                    with_alpha(theme.primary, if theme.dark { 0.16 } else { 0.10 })
                } else {
                    rgba(0x00000000).into()
                })
                .hover(move |s| s.bg(theme.surface_hover))
                .tooltip(usage_tooltip(full_label, theme))
                .child(
                    text(display_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(if checked {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(if checked {
                    svg(icons::check())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.primary)
                        .into_element()
                } else {
                    view().size(px(14.0)).flex_shrink_0().into_element()
                });
            list = list.child(row);
        }
    }

    popover = popover.child(scroll().w_full().max_h(px(264.0)).child(list));

    // Footer pill strip if multi-selection is active
    if !selected.is_empty() {
        let count_text = match locale {
            UsageLocale::ZhCn => format!("已选 {} 项", selected.len()),
            UsageLocale::ZhTw => format!("已選 {} 項", selected.len()),
            _ => format!("{} selected", selected.len()),
        };
        let close_done = on_close;
        popover = popover.child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .mt(px(2.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .bg(theme.surface_card)
                .child(
                    text(count_text)
                        .text_size(px(10.5))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                )
                .child(
                    button()
                        .on_press(move || close_done())
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(locale.tr("Done", "完成", "完成"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.primary),
                        ),
                ),
        );
    }

    popover
}

/// Active filter chips strip shown when at least one cross-filter is applied,
/// enabling instant one-click removal of individual values or clearing all.
pub fn active_filter_chips_bar(
    request: &AgentUsageStatisticsRequest,
    options: &vibex_core::AgentUsageFilterOptions,
    locale: UsageLocale,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
) -> Option<View> {
    let mut chips: Vec<(UsageFilterKind, String, String)> = Vec::new();

    let resolve = |opts: &[AgentUsageFilterOption], id: &str| -> String {
        opts.iter()
            .find(|o| o.id == id)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| id.to_string())
    };

    for id in &request.agent_ids {
        let s = id.as_str().to_string();
        let label = resolve(&options.agents, &s);
        chips.push((UsageFilterKind::Agent, s, label));
    }
    for id in &request.auth_source_ids {
        let label = resolve(&options.auth_sources, id);
        chips.push((UsageFilterKind::ModelSource, id.clone(), label));
    }
    for id in &request.model_ids {
        let label = resolve(&options.models, id);
        chips.push((UsageFilterKind::Model, id.clone(), label));
    }
    for id in &request.project_ids {
        let s = id.as_str().to_string();
        let label = resolve(&options.projects, &s);
        chips.push((UsageFilterKind::Project, s, label));
    }
    for id in &request.session_ids {
        let s = id.as_str().to_string();
        let label = resolve(&options.sessions, &s);
        chips.push((UsageFilterKind::Session, s, label));
    }

    if chips.is_empty() {
        return None;
    }

    let mut row = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .w_full()
        .gap(px(6.0));

    for (kind, id, label) in chips {
        let b = bridge.clone();
        let full_tip = format!("{}: {label}", filter_dimension_label(kind, locale));
        let display = if kind == UsageFilterKind::Session {
            bounded_usage_session_filter_label(&label)
        } else {
            label
        };

        let chip = button()
            .on_press(move || {
                b.send(UsageCommand::ToggleFilter {
                    kind,
                    id: id.clone(),
                });
            })
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .h(px(24.0))
            .max_w(px(260.0))
            .px(px(8.0))
            .rounded_full()
            .bg(with_alpha(
                theme.primary,
                if theme.dark { 0.16 } else { 0.11 },
            ))
            .transition_all()
            .duration(110.0)
            .ease_out()
            .hover(move |s| {
                s.bg(with_alpha(
                    theme.primary,
                    if theme.dark { 0.24 } else { 0.17 },
                ))
            })
            .tooltip(usage_tooltip(full_tip, theme))
            .child(
                svg(filter_icon(kind))
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(theme.primary),
            )
            .child(
                text(display)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(
                svg(icons::x_mark())
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_secondary),
            );

        row = row.child(chip);
    }

    let b_clear_all = bridge;
    row = row.child(ghost_btn(
        locale.tr("Reset filters", "重置筛选", "重設篩選"),
        Some(icons::filter_x()),
        false,
        false,
        24.0,
        theme,
        move || b_clear_all.send(UsageCommand::ClearAllFilters),
    ));

    Some(row)
}

/// Error status banner. Intentionally never displays a transient banner during
/// retained-data background refresh.
pub fn status_banner(
    error: Option<&(String, String)>,
    has_statistics: bool,
    locale: UsageLocale,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
) -> Option<View> {
    let (code, message) = error?;
    let unsupported = code == "agent_usage_statistics_unavailable";
    let title = if unsupported {
        locale.tr(
            "Usage statistics unavailable",
            "用量统计不可用",
            "用量統計不可用",
        )
    } else if has_statistics {
        locale.tr(
            "Refresh failed; showing previous data",
            "刷新失败，正在显示上次数据",
            "重新整理失敗，正在顯示上次資料",
        )
    } else {
        locale.tr(
            "Usage statistics could not be loaded",
            "无法加载用量统计",
            "無法載入用量統計",
        )
    };

    let full = format!("{title}: {message}");
    Some(
        view()
            .flex_row()
            .w_full()
            .min_h(px(38.0))
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(10.0))
            .bg(with_alpha(
                theme.warning,
                if theme.dark { 0.14 } else { 0.12 },
            ))
            .child(
                svg(icons::alert_triangle())
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(theme.warning),
            )
            .child(
                text(full.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(theme.fg)
                    .truncate()
                    .tooltip(usage_tooltip(full, theme)),
            )
            .child(
                button()
                    .on_press(move || bridge.send(UsageCommand::DismissError))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        svg(icons::x_mark())
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_secondary),
                    ),
            ),
    )
}

pub fn centered_message(message: &'static str, height: f32, theme: UsageTheme) -> View {
    view()
        .w_full()
        .h(px(height))
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(text(message).text_size(px(12.5)).text_color(theme.fg_muted))
}

pub fn empty_usage_state(locale: UsageLocale, theme: UsageTheme) -> View {
    view()
        .flex_col()
        .w_full()
        .h(px(200.0))
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(
            view()
                .size(px(44.0))
                .rounded(px(12.0))
                .bg(theme.surface_card)
                .items_center()
                .justify_center()
                .child(
                    svg(icons::inbox())
                        .size(px(20.0))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(
            text(locale.tr(
                "Usage is recorded from the time this feature is enabled",
                "用量从启用此功能后开始记录",
                "用量從啟用此功能後開始記錄",
            ))
            .text_size(px(12.5))
            .text_color(theme.fg_muted),
        )
}

pub fn skeleton_bar(height: f32, width_pct: f32, theme: UsageTheme) -> View {
    view()
        .h(px(height))
        .w(relative(width_pct.clamp(0.05, 1.0)))
        .rounded(px(6.0))
        .bg(theme.surface_subtle)
}

/// First-load skeleton matching the ready layout's slot heights so arrival of
/// data never causes vertical reflow.
pub fn loading_skeleton_dashboard(viewport_width: f32, theme: UsageTheme) -> View {
    let cols = summary_columns(viewport_width);
    let mut tile_rows = view().flex_col().w_full().gap(px(12.0));
    let mut idx = 0;
    while idx < USAGE_SUMMARY_METRIC_COUNT {
        let mut row = view().flex_row().w_full().gap(px(12.0));
        for _ in 0..cols {
            if idx < USAGE_SUMMARY_METRIC_COUNT {
                row = row.child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(USAGE_SUMMARY_TILE_HEIGHT))
                        .rounded(px(12.0))
                        .bg(theme.surface_card),
                );
                idx += 1;
            }
        }
        tile_rows = tile_rows.child(row);
    }

    let mut table_rows = view().flex_col().w_full();
    for row_ix in 0..USAGE_LOADING_TABLE_ROWS {
        let row_bg = if row_ix % 2 == 1 {
            theme.table_zebra_bg()
        } else {
            rgba(0x00000000).into()
        };
        table_rows = table_rows.child(
            view()
                .flex_row()
                .w_full()
                .h(px(40.0))
                .items_center()
                .px(px(12.0))
                .bg(row_bg)
                .child(skeleton_bar(12.0, 0.42, theme)),
        );
    }

    view()
        .flex_col()
        .w_full()
        .gap(px(16.0))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(skeleton_bar(28.0, 0.24, theme))
                .child(skeleton_bar(28.0, 0.46, theme)),
        )
        .child(tile_rows)
        .child(
            usage_card(theme)
                .gap(px(12.0))
                .px(px(16.0))
                .py(px(14.0))
                .child(skeleton_bar(22.0, 0.34, theme))
                .child(skeleton_bar(USAGE_CHART_HEIGHT, 1.0, theme)),
        )
        .child(
            usage_card(theme)
                .overflow_hidden()
                .child(
                    view()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .px(px(12.0))
                        .py(px(8.0))
                        .child(skeleton_bar(26.0, 0.38, theme)),
                )
                .child(table_rows),
        )
}
