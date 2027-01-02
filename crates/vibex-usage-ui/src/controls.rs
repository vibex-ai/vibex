//! Reusable NSH primitives, filter dropdown popovers, active filter chips,
//! segmented controls, banners, and loading skeletons for the Usage Statistics
//! dashboard.

use std::{cell::Cell, sync::Arc};

use chrono::{Datelike as _, Duration, NaiveDate};
use nsh_base::{button, input};
use nsh_core::{
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    element::ImageSrc,
    geometry::{Point, Points},
    prelude::*,
};
use vibex_core::{AgentUsageFilterOption, AgentUsageStatisticsRequest};

use crate::{
    bridge::{UsageBridge, UsageCommand, UsageFilterKind, UsageLocale, UsageSnapshot},
    format::{
        USAGE_CHART_HEIGHT, USAGE_LOADING_TABLE_ROWS, USAGE_SESSION_FILTER_MENU_WIDTH,
        USAGE_SUMMARY_METRIC_COUNT, USAGE_SUMMARY_TILE_HEIGHT, bounded_usage_session_filter_label,
        calendar_month_cells, calendar_weekday_headers, format_calendar_month_title,
        format_custom_range_summary, format_iso_date, month_first_day, parse_iso_date,
        previous_month_range, resolve_today_date, shift_calendar_month, summary_columns,
        usage_filter_trigger_label,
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
    let count = items.len();
    let fingerprint =
        vibex_nsh_ui::segment_labels_fingerprint(items.iter().map(|item| item.label.as_str()));
    let slide = vibex_nsh_ui::SegmentedSlideState::new(
        format!("usage:seg:{fingerprint}"),
        count,
        active_index,
    );
    let active_idx = slide.active_idx();
    let active_ref = slide.active_ref();

    let mut track = view()
        .role(AccessibilityRole::Tablist)
        .relative()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(height_px))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(theme.segmented_track(on_card));

    if let Some(indicator) = slide.indicator(2.0, inner_h, 6.0, theme.surface_tile) {
        track = track.child(indicator.shadow_sm());
    }

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_idx;
        let on_select = on_select.clone();
        let record_press = slide.press_recorder(idx);
        let fg = if selected { theme.fg } else { theme.fg_muted };

        let mut seg = button()
            .role(AccessibilityRole::Tab)
            .selected(selected)
            .on_layout(slide.layout_recorder(idx))
            .on_press(move || {
                record_press();
                on_select(idx);
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(inner_h))
            .px(px(9.0))
            .rounded(px(6.0))
            .flex_shrink_0()
            .bg(rgba(0x00000000));

        if selected {
            seg = seg.element_ref(&active_ref);
        } else {
            let hover_bg = theme.surface_hover;
            seg = seg
                .transition_colors()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.opacity(0.86));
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

pub(crate) fn filter_options_for_kind(
    snap: &UsageSnapshot,
    kind: UsageFilterKind,
) -> &[AgentUsageFilterOption] {
    let Some(opts) = snap.statistics.as_ref().map(|s| &s.filter_options) else {
        return &[];
    };
    match kind {
        UsageFilterKind::Agent => &opts.agents,
        UsageFilterKind::ModelSource => &opts.auth_sources,
        UsageFilterKind::Model => &opts.models,
        UsageFilterKind::Project => &opts.projects,
        UsageFilterKind::Session => &opts.sessions,
    }
}

pub(crate) fn selected_filter_ids(
    request: &AgentUsageStatisticsRequest,
    kind: UsageFilterKind,
) -> Vec<String> {
    match kind {
        UsageFilterKind::Agent => request
            .agent_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect(),
        UsageFilterKind::ModelSource => request.auth_source_ids.clone(),
        UsageFilterKind::Model => request.model_ids.clone(),
        UsageFilterKind::Project => request
            .project_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect(),
        UsageFilterKind::Session => request
            .session_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect(),
    }
}

fn filter_is_selected(request: &AgentUsageStatisticsRequest, kind: UsageFilterKind) -> bool {
    match kind {
        UsageFilterKind::Agent => !request.agent_ids.is_empty(),
        UsageFilterKind::ModelSource => !request.auth_source_ids.is_empty(),
        UsageFilterKind::Model => !request.model_ids.is_empty(),
        UsageFilterKind::Project => !request.project_ids.is_empty(),
        UsageFilterKind::Session => !request.session_ids.is_empty(),
    }
}

/// Cross-filter borderless tonal dropdown trigger button (shows icon, active
/// selection or dimension name, and chevron).
///
/// Stays mounted across snapshot and popover state changes so `anchor_ref`
/// remains stable for the root-layer `overlay()` popover.
pub fn filter_trigger_btn(
    anchor_ref: &ElementRef,
    kind: UsageFilterKind,
    snapshot: Signal<Arc<UsageSnapshot>>,
    open_filter: Signal<Option<UsageFilterKind>>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_slot = dynamic(move || {
        let is_open = open_filter.get() == Some(kind);
        let (label, is_filtered, fg) = snapshot.with(|snap| {
            let theme = UsageTheme::from_snapshot(snap);
            let options = filter_options_for_kind(snap, kind);
            let selected = selected_filter_ids(&snap.request, kind);
            let is_filtered = !selected.is_empty();
            let dim_label = filter_dimension_label(kind, snap.locale);
            let label = usage_filter_trigger_label(dim_label, options, &selected);
            let fg = if is_filtered || is_open {
                theme.fg
            } else {
                theme.fg_secondary
            };
            (label, is_filtered, fg)
        });

        text(label)
            .text_size(px(12.0))
            .font_weight(if is_filtered {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate()
            .into_element()
    });

    button()
        .element_ref(anchor_ref)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .max_w(px(210.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(move || {
            let is_open = open_filter.get() == Some(kind);
            snapshot.with(|snap| {
                let theme = UsageTheme::from_snapshot(snap);
                let is_filtered = filter_is_selected(&snap.request, kind);
                if is_open {
                    mix_hsla(
                        theme.surface_card,
                        theme.fg,
                        if theme.dark { 0.11 } else { 0.08 },
                    )
                } else if is_filtered {
                    with_alpha(theme.primary, if theme.dark { 0.17 } else { 0.12 })
                } else {
                    theme.surface_card
                }
            })
        })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| {
            s.bg(move || {
                snapshot.with(|snap| {
                    let theme = UsageTheme::from_snapshot(snap);
                    let is_filtered = filter_is_selected(&snap.request, kind);
                    if is_filtered {
                        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.18 })
                    } else {
                        mix_hsla(
                            theme.surface_card,
                            theme.fg,
                            if theme.dark { 0.08 } else { 0.055 },
                        )
                    }
                })
            })
        })
        .active(|s| s.opacity(0.84))
        .child(
            svg(filter_icon(kind))
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(move || {
                    let is_open = open_filter.get() == Some(kind);
                    snapshot.with(|snap| {
                        let theme = UsageTheme::from_snapshot(snap);
                        if filter_is_selected(&snap.request, kind) {
                            theme.primary
                        } else if is_open {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        }
                    })
                }),
        )
        .child(label_slot)
        .child(
            svg(move || {
                if open_filter.get() == Some(kind) {
                    icons::chevron_up()
                } else {
                    icons::chevron_down()
                }
            })
            .size(px(12.0))
            .flex_shrink_0()
            .text_color(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).fg_secondary),
        )
}

/// Anchored borderless multi-select dropdown popover rendered in the root NSH
/// overlay layer for a cross-filter dimension.
///
/// Automatically provides an instant client-side search box when `options.len() >= 8`,
/// keeps the search input and scroll container mounted across typing and multi-select
/// toggles, and bounds long session titles while preserving the full title in `.tooltip(...)`.
#[allow(clippy::too_many_arguments)]
pub fn filter_dropdown_popover(
    kind: UsageFilterKind,
    anchor: &ElementRef,
    snapshot: Signal<Arc<UsageSnapshot>>,
    search_signal: Signal<String>,
    bridge: Arc<UsageBridge>,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    let menu_width = if kind == UsageFilterKind::Session {
        USAGE_SESSION_FILTER_MENU_WIDTH
    } else {
        260.0
    };
    let (show_search, initial_locale, initial_theme, reduced_motion) =
        snapshot.with_untracked(|snap| {
            (
                filter_options_for_kind(snap, kind).len() >= 8,
                snap.locale,
                UsageTheme::from_snapshot(snap),
                snap.appearance.reduced_motion,
            )
        });

    let on_close = Arc::new(on_close);
    let close_out = on_close.clone();
    let close_esc = on_close.clone();

    let mut popover = view()
        .flex_col()
        .w(px(menu_width))
        .max_w(px(menu_width))
        .rounded(px(12.0))
        .bg(move || {
            snapshot
                .with(|s| UsageTheme::from_snapshot(s))
                .surface_elevated
        })
        .shadow_lg()
        .p(px(6.0))
        .gap(px(4.0));

    if !reduced_motion {
        let enter_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(140.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::Opacity, [0.0, 1.0])
            .values(MotionChannel::ScaleX, [0.97, 1.0])
            .values(MotionChannel::ScaleY, [0.97, 1.0])
            .values(MotionChannel::TranslateY, [-4.0, 0.0]),
        );
        popover = popover.bind_motion(&enter_motion);
    }

    if show_search {
        let search_ref = element_ref();
        let focus_on_open = search_ref;
        let focus_after_clear = search_ref;
        let focused_once = Cell::new(false);

        let clear_btn = dynamic(move || {
            if search_signal.get().is_empty() {
                return view().w(px(0.0)).into_element();
            }
            let theme = snapshot.with(|s| UsageTheme::from_snapshot(s));
            button()
                .on_press(move || {
                    search_signal.set(String::new());
                    focus_after_clear.focus();
                })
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
        });

        let search_bar = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .bg(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).surface_card)
            .child(
                svg(icons::search())
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(move || {
                        snapshot.with(|s| UsageTheme::from_snapshot(s)).fg_secondary
                    }),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    input()
                        .element_ref(&search_ref)
                        .w_full()
                        .value(move || search_signal.get())
                        .placeholder(initial_locale.tr("Filter options…", "搜索选项…", "搜尋選項…"))
                        .placeholder_color(initial_theme.fg_muted)
                        .caret_color(initial_theme.fg)
                        .text_size(px(11.5))
                        .text_color(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).fg)
                        .on_layout(move |_: &Bounds<Points>| {
                            if !focused_once.replace(true) {
                                focus_on_open.focus();
                            }
                        })
                        .on_change(move |val: &str| {
                            search_signal.set(val.to_string());
                        }),
                ),
            )
            .child(clear_btn);
        popover = popover.child(search_bar);
    }

    // "All <dimension>" clear item
    let b_clear = bridge.clone();
    let close_after_clear = on_close.clone();
    let all_row = dynamic(move || {
        let (is_all, locale, theme) = snapshot.with(|snap| {
            (
                !filter_is_selected(&snap.request, kind),
                snap.locale,
                UsageTheme::from_snapshot(snap),
            )
        });
        let b_clear = b_clear.clone();
        let close_after_clear = close_after_clear.clone();

        button()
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
            })
            .into_element()
    });
    popover = popover.child(all_row);

    // Scrollable options list: scroll container stays mounted across typing and multi-select
    let b_list = bridge;
    let options_list = dynamic(move || {
        let query_lower = search_signal.get().trim().to_ascii_lowercase();
        let (options, selected, locale, theme) = snapshot.with(|snap| {
            (
                filter_options_for_kind(snap, kind).to_vec(),
                selected_filter_ids(&snap.request, kind),
                snap.locale,
                UsageTheme::from_snapshot(snap),
            )
        });

        let filtered_options: Vec<AgentUsageFilterOption> = options
            .into_iter()
            .filter(|opt| {
                query_lower.is_empty()
                    || opt.label.to_ascii_lowercase().contains(&query_lower)
                    || opt.id.to_ascii_lowercase().contains(&query_lower)
            })
            .collect();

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
                let id = option.id;
                let b_toggle = b_list.clone();
                let full_label = option.label;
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

        list.into_element()
    });

    // Footer pill strip if multi-selection is active
    let close_done = on_close;
    let footer_slot = dynamic(move || {
        let (selected_count, locale, theme) = snapshot.with(|snap| {
            (
                selected_filter_ids(&snap.request, kind).len(),
                snap.locale,
                UsageTheme::from_snapshot(snap),
            )
        });
        if selected_count == 0 {
            return view().h(px(0.0)).into_element();
        }
        let count_text = locale.tr_fmt(
            "{count} selected",
            "已选 {count} 项",
            "已選 {count} 項",
            &[("count", selected_count.to_string())],
        );
        let close_done = close_done.clone();
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .mt(px(6.0))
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
            )
            .into_element()
    });

    popover = popover.child(
        view()
            .flex_col()
            .w_full()
            .child(scroll().w_full().max_h(px(264.0)).child(options_list))
            .child(footer_slot),
    );

    // Right-anchor the trailing filter popovers so wide menus align cleanly
    // inside the dashboard, while NSH overlay still flips on viewport collision.
    let align = if matches!(kind, UsageFilterKind::Project | UsageFilterKind::Session) {
        Align::End
    } else {
        Align::Start
    };

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(align)
        .offset(px(5.0))
        .margin(px(10.0))
        .on_press_outside(move |_: &Point<Points>| close_out())
        .on_cancel(move || close_esc())
        .child(popover)
        .into_element()
}

/// Anchored borderless custom date range picker popover rendered in NSH's root
/// overlay layer, supporting quick presets, direct `YYYY-MM-DD` input, and
/// interactive month calendar range selection.
#[allow(clippy::too_many_arguments)]
pub fn custom_range_popover(
    anchor: &ElementRef,
    snapshot: Signal<Arc<UsageSnapshot>>,
    display_month: Signal<NaiveDate>,
    draft_start: Signal<Option<NaiveDate>>,
    draft_end: Signal<Option<NaiveDate>>,
    start_text: Signal<String>,
    end_text: Signal<String>,
    bridge: Arc<UsageBridge>,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    const POPOVER_WIDTH: f32 = 304.0;
    const MAX_SPAN_DAYS: i64 = 3_660;

    let (initial_locale, initial_theme, reduced_motion, initial_today) =
        snapshot.with_untracked(|snap| {
            (
                snap.locale,
                UsageTheme::from_snapshot(snap),
                snap.appearance.reduced_motion,
                resolve_today_date(snap.now_ms),
            )
        });

    let on_close = Arc::new(on_close);
    let close_out = on_close.clone();
    let close_esc = on_close.clone();

    let mut popover = view()
        .flex_col()
        .w(px(POPOVER_WIDTH))
        .max_w(px(POPOVER_WIDTH))
        .rounded(px(12.0))
        .bg(move || {
            snapshot
                .with(|s| UsageTheme::from_snapshot(s))
                .surface_elevated
        })
        .shadow_lg()
        .p(px(10.0))
        .gap(px(8.0));

    if !reduced_motion {
        let enter_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(140.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::Opacity, [0.0, 1.0])
            .values(MotionChannel::ScaleX, [0.97, 1.0])
            .values(MotionChannel::ScaleY, [0.97, 1.0])
            .values(MotionChannel::TranslateY, [-4.0, 0.0]),
        );
        popover = popover.bind_motion(&enter_motion);
    }

    // 1. Quick relative range presets
    let (prev_m_start, prev_m_end) = previous_month_range(initial_today);
    let presets: [(&'static str, NaiveDate, NaiveDate); 5] = [
        (
            initial_locale.tr("Yesterday", "昨天", "昨天"),
            initial_today - Duration::days(1),
            initial_today - Duration::days(1),
        ),
        (
            initial_locale.tr("14d", "近 14 天", "近 14 天"),
            initial_today - Duration::days(13),
            initial_today,
        ),
        (
            initial_locale.tr("This month", "本月", "本月"),
            month_first_day(initial_today),
            initial_today,
        ),
        (
            initial_locale.tr("Last month", "上月", "上月"),
            prev_m_start,
            prev_m_end,
        ),
        (
            initial_locale.tr("90d", "近 90 天", "近 90 天"),
            initial_today - Duration::days(89),
            initial_today,
        ),
    ];

    let mut presets_row = view().flex_row().flex_wrap().items_center().gap(px(4.0));
    for (label, p_start, p_end) in presets {
        let b_preset = bridge.clone();
        let close_preset = on_close.clone();
        let pill = button()
            .on_press(move || {
                let s_str = format_iso_date(p_start);
                let e_str = format_iso_date(p_end);
                draft_start.set(Some(p_start));
                draft_end.set(Some(p_end));
                start_text.set(s_str.clone());
                end_text.set(e_str.clone());
                display_month.set(month_first_day(p_end));
                b_preset.send(UsageCommand::ChooseCustomRange {
                    start_date: s_str,
                    end_date: e_str,
                });
                close_preset();
            })
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .items_center()
            .justify_center()
            .bg(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).surface_card)
            .hover(move |s| s.bg(initial_theme.surface_hover))
            .active(|s| s.opacity(0.84))
            .child(
                text(label)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        snapshot.with(|s| UsageTheme::from_snapshot(s)).fg_secondary
                    }),
            );
        presets_row = presets_row.child(pill);
    }
    popover = popover.child(presets_row);

    // 2. Direct YYYY-MM-DD start / end inputs (stay stably mounted across typing)
    let start_input = view()
        .flex_1()
        .min_w(px(0.0))
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).surface_card)
        .items_center()
        .child(
            input()
                .w_full()
                .value(move || start_text.get())
                .placeholder(initial_locale.tr("Start date", "开始日期", "開始日期"))
                .placeholder_color(initial_theme.fg_muted)
                .caret_color(initial_theme.fg)
                .text_size(px(11.5))
                .text_color(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).fg)
                .on_change(move |val: &str| {
                    start_text.set(val.to_string());
                    let today = snapshot.with_untracked(|s| resolve_today_date(s.now_ms));
                    if let Some(parsed) = parse_iso_date(val)
                        && parsed <= today
                    {
                        draft_start.set(Some(parsed));
                        display_month.set(month_first_day(parsed));
                    } else if val.trim().is_empty() {
                        draft_start.set(None);
                    }
                }),
        );

    let end_input = view()
        .flex_1()
        .min_w(px(0.0))
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).surface_card)
        .items_center()
        .child(
            input()
                .w_full()
                .value(move || end_text.get())
                .placeholder(initial_locale.tr("End date", "结束日期", "結束日期"))
                .placeholder_color(initial_theme.fg_muted)
                .caret_color(initial_theme.fg)
                .text_size(px(11.5))
                .text_color(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).fg)
                .on_change(move |val: &str| {
                    end_text.set(val.to_string());
                    let today = snapshot.with_untracked(|s| resolve_today_date(s.now_ms));
                    if let Some(parsed) = parse_iso_date(val)
                        && parsed <= today
                    {
                        draft_end.set(Some(parsed));
                        display_month.set(month_first_day(parsed));
                    } else if val.trim().is_empty() {
                        draft_end.set(None);
                    }
                }),
        );

    let inputs_row = view()
        .flex_row()
        .w_full()
        .items_center()
        .gap(px(6.0))
        .child(start_input)
        .child(
            text("–")
                .text_size(px(11.5))
                .text_color(move || snapshot.with(|s| UsageTheme::from_snapshot(s)).fg_muted),
        )
        .child(end_input);
    popover = popover.child(inputs_row);

    // 3. Interactive Month Calendar
    let calendar_slot = dynamic(move || {
        let month = month_first_day(display_month.get());
        let sel_start = draft_start.get();
        let sel_end = draft_end.get();
        let (locale, theme, today) = snapshot.with(|snap| {
            (
                snap.locale,
                UsageTheme::from_snapshot(snap),
                resolve_today_date(snap.now_ms),
            )
        });
        let this_month = month_first_day(today);
        let next_month_first = shift_calendar_month(month, 1);
        let can_next = next_month_first <= this_month;

        let mut header = view()
            .flex_row()
            .w_full()
            .items_center()
            .justify_between()
            .px(px(2.0))
            .child(
                button()
                    .on_press(move || display_month.set(shift_calendar_month(month, -1)))
                    .size(px(26.0))
                    .rounded(px(6.0))
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .active(|s| s.opacity(0.8))
                    .child(
                        svg(icons::chevron_left())
                            .size(px(14.0))
                            .text_color(theme.fg_secondary),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(format_calendar_month_title(month, locale))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(theme.fg),
                    )
                    .child(if month != this_month {
                        button()
                            .on_press(move || display_month.set(this_month))
                            .h(px(20.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .items_center()
                            .justify_center()
                            .bg(theme.surface_card)
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                text(locale.tr("Today", "今天", "今天"))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary),
                            )
                            .into_element()
                    } else {
                        view().w(px(0.0)).into_element()
                    }),
            );

        header = header.child(
            button()
                .disabled(!can_next)
                .on_press(move || {
                    if can_next {
                        display_month.set(next_month_first);
                    }
                })
                .size(px(26.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .opacity(if can_next { 1.0 } else { 0.35 })
                .hover(move |s| s.bg(theme.surface_hover))
                .active(|s| s.opacity(0.8))
                .child(
                    svg(icons::chevron_right())
                        .size(px(14.0))
                        .text_color(theme.fg_secondary),
                ),
        );

        // Weekday labels
        let mut weekday_row = view().flex_row().w_full().gap(px(2.0));
        for wd in calendar_weekday_headers(locale) {
            weekday_row = weekday_row.child(
                view()
                    .flex_1()
                    .h(px(22.0))
                    .items_center()
                    .justify_center()
                    .child(
                        text(wd)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    ),
            );
        }

        // 6x7 day grid
        let cells = calendar_month_cells(month);
        let mut grid = view().flex_col().w_full().gap(px(2.0));
        for week in cells.chunks(7) {
            let mut row = view().flex_row().w_full().gap(px(2.0));
            for &day in week {
                let is_future = day > today;
                let is_outside = day.month() != month.month();
                let is_today = day == today;
                let is_start = sel_start == Some(day);
                let is_end = sel_end == Some(day);
                let is_endpoint = is_start || is_end;
                let is_between = matches!(
                    (sel_start, sel_end),
                    (Some(s), Some(e)) if s <= e && day > s && day < e
                );

                let bg = if is_endpoint {
                    theme.primary
                } else if is_between {
                    with_alpha(theme.primary, if theme.dark { 0.20 } else { 0.13 })
                } else if is_today {
                    theme.surface_subtle
                } else {
                    rgba(0x00000000).into()
                };
                let hover_bg = if is_endpoint {
                    theme.primary
                } else if is_between {
                    with_alpha(theme.primary, if theme.dark { 0.28 } else { 0.20 })
                } else {
                    theme.surface_hover
                };
                let fg = if is_endpoint {
                    theme.primary_fg
                } else if is_between {
                    theme.fg
                } else if is_today {
                    theme.primary
                } else if is_outside {
                    with_alpha(theme.fg_muted, 0.5)
                } else {
                    theme.fg
                };

                let cell = button()
                    .disabled(is_future)
                    .on_press(move || {
                        if is_future {
                            return;
                        }
                        match (draft_start.get_untracked(), draft_end.get_untracked()) {
                            (Some(s), None) => {
                                let (start, end) = if day < s { (day, s) } else { (s, day) };
                                draft_start.set(Some(start));
                                draft_end.set(Some(end));
                                start_text.set(format_iso_date(start));
                                end_text.set(format_iso_date(end));
                            }
                            _ => {
                                draft_start.set(Some(day));
                                draft_end.set(None);
                                start_text.set(format_iso_date(day));
                                end_text.set(String::new());
                            }
                        }
                        if day.month() != month.month() {
                            display_month.set(month_first_day(day));
                        }
                    })
                    .flex_1()
                    .h(px(28.0))
                    .rounded(px(if is_between { 4.0 } else { 7.0 }))
                    .items_center()
                    .justify_center()
                    .bg(bg)
                    .opacity(if is_future { 0.30 } else { 1.0 })
                    .hover(move |s| s.bg(hover_bg))
                    .active(|s| s.opacity(0.84))
                    .child(
                        text(day.day().to_string())
                            .text_size(px(11.5))
                            .font_weight(if is_endpoint || is_today {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .tabular_nums()
                            .text_color(fg),
                    );
                row = row.child(cell);
            }
            grid = grid.child(row);
        }

        view()
            .flex_col()
            .w_full()
            .gap(px(4.0))
            .p(px(6.0))
            .rounded(px(10.0))
            .bg(theme.surface_card)
            .child(header)
            .child(weekday_row)
            .child(grid)
            .into_element()
    });
    popover = popover.child(calendar_slot);

    // 4. Footer: summary / validation + Cancel / Apply
    let b_apply = bridge;
    let close_cancel = on_close.clone();
    let close_apply = on_close;
    let footer_slot = dynamic(move || {
        let s_raw = start_text.get();
        let e_raw = end_text.get();
        let _ds = draft_start.get();
        let _de = draft_end.get();
        let (locale, theme, today) = snapshot.with(|snap| {
            (
                snap.locale,
                UsageTheme::from_snapshot(snap),
                resolve_today_date(snap.now_ms),
            )
        });

        let s_trimmed = s_raw.trim();
        let e_trimmed = e_raw.trim();

        let resolved: Result<(NaiveDate, NaiveDate, bool), &'static str> = if s_trimmed.is_empty() {
            Err(locale.tr("Select start date", "请选择开始日期", "請選擇開始日期"))
        } else if let Some(s_date) = parse_iso_date(s_trimmed) {
            if s_date > today {
                Err(locale.tr("Cannot be in future", "不能晚于今天", "不能晚於今天"))
            } else if e_trimmed.is_empty() {
                Ok((s_date, s_date, true))
            } else if let Some(e_date) = parse_iso_date(e_trimmed) {
                if e_date > today {
                    Err(locale.tr("Cannot be in future", "不能晚于今天", "不能晚於今天"))
                } else if e_date < s_date {
                    Err(locale.tr(
                        "End before start",
                        "结束日期不能早于开始",
                        "結束日期不能早於開始",
                    ))
                } else if e_date.signed_duration_since(s_date).num_days() > MAX_SPAN_DAYS {
                    Err(locale.tr("Max 10 years", "最多选择 10 年", "最多選擇 10 年"))
                } else {
                    Ok((s_date, e_date, false))
                }
            } else {
                Err(locale.tr("Use YYYY-MM-DD", "格式: YYYY-MM-DD", "格式: YYYY-MM-DD"))
            }
        } else {
            Err(locale.tr("Use YYYY-MM-DD", "格式: YYYY-MM-DD", "格式: YYYY-MM-DD"))
        };

        let (summary_text, is_warning, apply_range) = match resolved {
            Ok((s, e, half_picked)) => {
                let summary = if half_picked {
                    format!(
                        "{:02}-{:02} · {}",
                        s.month(),
                        s.day(),
                        locale.tr("Pick end or apply", "选结束日或应用", "選結束日或套用")
                    )
                } else {
                    format_custom_range_summary(s, e, locale)
                };
                (summary, false, Some((s, e)))
            }
            Err(msg) => (msg.to_string(), !s_trimmed.is_empty(), None),
        };

        let can_apply = apply_range.is_some();
        let b_apply = b_apply.clone();
        let close_cancel = close_cancel.clone();
        let close_apply = close_apply.clone();

        view()
            .flex_row()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pt(px(2.0))
            .child(
                text(summary_text)
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(10.5))
                    .tabular_nums()
                    .text_color(if is_warning {
                        theme.warning
                    } else {
                        theme.fg_muted
                    })
                    .truncate(),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .child(
                        button()
                            .on_press(move || close_cancel())
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                text(locale.tr("Cancel", "取消", "取消"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                            ),
                    )
                    .child(
                        button()
                            .disabled(!can_apply)
                            .on_press(move || {
                                if let Some((s, e)) = apply_range {
                                    b_apply.send(UsageCommand::ChooseCustomRange {
                                        start_date: format_iso_date(s),
                                        end_date: format_iso_date(e),
                                    });
                                    close_apply();
                                }
                            })
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .items_center()
                            .justify_center()
                            .bg(theme.primary)
                            .opacity(if can_apply { 1.0 } else { 0.42 })
                            .active(|s| s.opacity(0.84))
                            .child(
                                text(locale.tr("Apply", "应用", "套用"))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary_fg),
                            ),
                    ),
            )
            .into_element()
    });
    popover = popover.child(footer_slot);

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(5.0))
        .margin(px(10.0))
        .on_press_outside(move |_: &Point<Points>| close_out())
        .on_cancel(move || close_esc())
        .child(popover)
        .into_element()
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
