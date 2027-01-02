//! Dashboard section builders for the NSH Usage Statistics view:
//! toolbar, KPI summary grid, trend/heatmap/models card, insights grid,
//! subscription quotas card, and sortable/searchable dimension table.

use std::sync::Arc;

use chrono::{Duration, NaiveDate};
use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    AgentQuotaWindow, AgentSubscriptionQuota, AgentUsageAggregate, AgentUsageDimension,
    AgentUsageDimensionRow, AgentUsageMetricCoverage, AgentUsageMetricValue, AgentUsageRange,
    AgentUsageRankedEntry, AgentUsageSortDirection, AgentUsageSortMetric, AgentUsageStatistics,
    AgentUsageTrendBucket, AgentUsageTrendMetric,
};

use crate::{
    bridge::{
        USAGE_RANGES, UsageBridge, UsageCommand, UsageFilterKind, UsageHeatmapMetric, UsageLocale,
        UsageModelMetric, UsageRankedTab, UsageSnapshot, UsageTrendView,
    },
    charts::{
        DonutSlice, render_annual_heatmap_chart, render_model_share_chart,
        render_token_composition_donut, render_trend_bar_chart, trend_series_catalog,
    },
    controls::{
        SegmentItem, active_filter_chips_bar, custom_range_popover, filter_dropdown_popover,
        filter_trigger_btn, ghost_btn, secondary_btn, segmented_control, skeleton_bar,
        status_badge, usage_card, usage_tooltip,
    },
    format::{
        cache_hit_detail, compute_period_trend_delta, coverage_compact_label, coverage_detail,
        dimension_label, dimension_tab_label, format_balance_amount, format_basis_points,
        format_compact_number, format_custom_range_trigger_label, format_full_number,
        format_iso_date, format_reset_countdown, format_timestamp, metric_coverage_label,
        metric_detail, metric_full_value, month_first_day, parse_iso_date, quota_grid_columns,
        quota_is_active, quota_status_label, resolve_today_date, sorted_visible_quotas,
        summary_columns, uncached_input_tokens_without_cache_double_count,
        usage_metric_compact_text, usage_range_label,
        visible_output_tokens_without_thought_double_count,
    },
    icons,
    theme::{UsageTheme, with_alpha},
};

/// Local presentation signals held entirely inside NSH (zero GPUI round-trips).
#[derive(Clone, Copy)]
pub struct UsageUiSignals {
    pub open_filter: Signal<Option<UsageFilterKind>>,
    pub filter_search: Signal<String>,
    pub custom_range_open: Signal<bool>,
    pub custom_range_month: Signal<NaiveDate>,
    pub custom_draft_start: Signal<Option<NaiveDate>>,
    pub custom_draft_end: Signal<Option<NaiveDate>>,
    pub custom_start_text: Signal<String>,
    pub custom_end_text: Signal<String>,
    pub trend_view: Signal<UsageTrendView>,
    pub enabled_trend_metrics: Signal<Vec<AgentUsageTrendMetric>>,
    pub heatmap_metric: Signal<UsageHeatmapMetric>,
    pub model_metric: Signal<UsageModelMetric>,
    pub ranked_tab: Signal<UsageRankedTab>,
    pub show_quotas: Signal<bool>,
    pub quotas_show_all: Signal<bool>,
    pub table_search: Signal<String>,
    pub trend_hover: Signal<Option<(usize, f32, f32)>>,
    pub trend_width: Signal<f32>,
    pub heatmap_hover: Signal<Option<(usize, f32, f32)>>,
    pub heatmap_width: Signal<f32>,
    pub model_hover: Signal<Option<(usize, f32, f32)>>,
    pub model_highlight_cat: Signal<Option<usize>>,
    pub model_width: Signal<f32>,
    pub donut_hover: Signal<Option<usize>>,
    pub weekday_hover: Signal<Option<(usize, usize, f32, f32)>>,
    pub weekday_width: Signal<f32>,
}

// ---------------------------------------------------------------------------
// 1. Toolbar (Range selector + 5 cross-filters + active chips)
// ---------------------------------------------------------------------------

pub fn render_toolbar(
    snapshot: Signal<Arc<UsageSnapshot>>,
    signals: UsageUiSignals,
    bridge: Arc<UsageBridge>,
) -> View {
    // Unified range segmented track: preset ranges + stably anchored Custom date range trigger
    let custom_range_ref = element_ref();
    let custom_open_sig = signals.custom_range_open;
    let open_filter_for_range = signals.open_filter;
    let filter_search_for_range = signals.filter_search;

    let b_range_outer = bridge.clone();
    let preset_segments = dynamic(move || {
        let (locale, active_range, theme) = snapshot.with(|snap| {
            (
                snap.locale,
                snap.request.range,
                UsageTheme::from_snapshot(snap),
            )
        });
        let mut row = view().flex_row().items_center().flex_shrink_0();
        for &range in &USAGE_RANGES {
            let selected = active_range == range;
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
            let b_range = b_range_outer.clone();

            let mut seg = button()
                .on_press(move || {
                    custom_open_sig.set(false);
                    open_filter_for_range.set(None);
                    filter_search_for_range.set(String::new());
                    b_range.send(UsageCommand::ChooseRange(range));
                })
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .h(px(24.0))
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

            seg = seg.child(
                text(usage_range_label(range, locale))
                    .text_size(px(11.5))
                    .font_weight(if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(fg)
                    .truncate(),
            );
            row = row.child(seg);
        }
        row.into_element()
    });

    let custom_month_sig = signals.custom_range_month;
    let custom_draft_start_sig = signals.custom_draft_start;
    let custom_draft_end_sig = signals.custom_draft_end;
    let custom_start_text_sig = signals.custom_start_text;
    let custom_end_text_sig = signals.custom_end_text;

    let custom_segment_btn = dynamic(move || {
        let is_open = custom_open_sig.get();
        let (is_custom_active, label, tooltip_text, theme) = snapshot.with(|snap| {
            let theme = UsageTheme::from_snapshot(snap);
            let is_custom = snap.request.range == AgentUsageRange::Custom;
            let today = resolve_today_date(snap.now_ms);
            let label = if is_custom {
                format_custom_range_trigger_label(
                    snap.request.custom_start_date.as_deref(),
                    snap.request.custom_end_date.as_deref(),
                    today,
                    snap.locale,
                )
            } else {
                usage_range_label(AgentUsageRange::Custom, snap.locale).to_string()
            };
            let tooltip_text = if is_custom {
                match (
                    snap.request.custom_start_date.as_deref(),
                    snap.request.custom_end_date.as_deref(),
                ) {
                    (Some(s), Some(e)) => Some(format!("{s} ~ {e}")),
                    _ => None,
                }
            } else {
                None
            };
            (is_custom, label, tooltip_text, theme)
        });

        let bg = if is_custom_active {
            theme.surface_tile
        } else if is_open {
            theme.surface_hover
        } else {
            rgba(0x00000000).into()
        };
        let hover_bg = if is_custom_active {
            theme.surface_tile
        } else {
            theme.surface_hover
        };
        let fg = if is_custom_active || is_open {
            theme.fg
        } else {
            theme.fg_muted
        };

        let mut seg = button()
            .on_press(move || {
                open_filter_for_range.set(None);
                filter_search_for_range.set(String::new());
                if custom_open_sig.get_untracked() {
                    custom_open_sig.set(false);
                } else {
                    let (start, end, month) = snapshot.with_untracked(|snap| {
                        let today = resolve_today_date(snap.now_ms);
                        let existing = if snap.request.range == AgentUsageRange::Custom {
                            snap.request
                                .custom_start_date
                                .as_deref()
                                .and_then(parse_iso_date)
                                .zip(
                                    snap.request
                                        .custom_end_date
                                        .as_deref()
                                        .and_then(parse_iso_date),
                                )
                                .filter(|(s, e)| s <= e)
                        } else {
                            None
                        };
                        let (s, e) = existing.unwrap_or((today - Duration::days(6), today));
                        (s, e, month_first_day(e))
                    });
                    custom_draft_start_sig.set(Some(start));
                    custom_draft_end_sig.set(Some(end));
                    custom_start_text_sig.set(format_iso_date(start));
                    custom_end_text_sig.set(format_iso_date(end));
                    custom_month_sig.set(month);
                    custom_open_sig.set(true);
                }
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(24.0))
            .px(px(9.0))
            .rounded(px(6.0))
            .flex_shrink_0()
            .bg(bg)
            .transition_all()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .active(|s| s.opacity(0.86))
            .child(
                svg(icons::calendar())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(fg),
            )
            .child(
                text(label)
                    .text_size(px(11.5))
                    .font_weight(if is_custom_active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .tabular_nums()
                    .text_color(fg)
                    .truncate(),
            );

        if is_custom_active {
            seg = seg.shadow_sm();
        }
        if let Some(tip) = tooltip_text {
            seg = seg.tooltip(usage_tooltip(tip, theme));
        }

        seg.into_element()
    });

    // Keep the anchor wrapper stably mounted across snapshot & popover changes
    // so NSH's root overlay stays locked to the Custom segment trigger.
    let custom_segment_anchor = view()
        .element_ref(&custom_range_ref)
        .flex_shrink_0()
        .child(custom_segment_btn);

    let b_custom = bridge.clone();
    let custom_popover_slot = dynamic(move || {
        if !custom_open_sig.get() {
            return view().size(px(0.0)).into_element();
        }
        custom_range_popover(
            &custom_range_ref,
            snapshot,
            custom_month_sig,
            custom_draft_start_sig,
            custom_draft_end_sig,
            custom_start_text_sig,
            custom_end_text_sig,
            b_custom.clone(),
            move || custom_open_sig.set(false),
        )
    });

    let range_ctrl = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .h(px(28.0))
                .p(px(2.0))
                .rounded(px(8.0))
                .bg(move || {
                    snapshot
                        .with(|s| UsageTheme::from_snapshot(s))
                        .segmented_track(false)
                })
                .child(preset_segments)
                .child(custom_segment_anchor),
        )
        .child(custom_popover_slot);

    let filter_kinds = [
        UsageFilterKind::Agent,
        UsageFilterKind::ModelSource,
        UsageFilterKind::Model,
        UsageFilterKind::Project,
        UsageFilterKind::Session,
    ];

    let mut filters_row = view().flex_row().flex_wrap().items_center().gap(px(6.0));

    for kind in filter_kinds {
        let trigger_ref = element_ref();
        let open_sig = signals.open_filter;
        let search_sig = signals.filter_search;
        let b_popover = bridge.clone();

        let trigger = filter_trigger_btn(&trigger_ref, kind, snapshot, open_sig, move || {
            custom_open_sig.set(false);
            search_sig.set(String::new());
            if open_sig.get_untracked() == Some(kind) {
                open_sig.set(None);
            } else {
                open_sig.set(Some(kind));
            }
        });

        let popover_slot = dynamic(move || {
            if open_sig.get() != Some(kind) {
                return view().size(px(0.0)).into_element();
            }
            let close_sig = open_sig;
            let clear_search = search_sig;
            filter_dropdown_popover(
                kind,
                &trigger_ref,
                snapshot,
                search_sig,
                b_popover.clone(),
                move || {
                    if close_sig.get_untracked() == Some(kind) {
                        close_sig.set(None);
                        clear_search.set(String::new());
                    }
                },
            )
        });

        let wrapper = view().flex_shrink_0().child(trigger).child(popover_slot);
        filters_row = filters_row.child(wrapper);
    }

    let main_bar = view()
        .flex_row()
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(range_ctrl)
        .child(filters_row);

    let b_chips = bridge;
    let chips_slot = dynamic(move || {
        let chips = snapshot.with(|snap| {
            let empty_opts = vibex_core::AgentUsageFilterOptions::default();
            let filter_opts = snap
                .statistics
                .as_ref()
                .map(|s| &s.filter_options)
                .unwrap_or(&empty_opts);
            let theme = UsageTheme::from_snapshot(snap);
            active_filter_chips_bar(
                &snap.request,
                filter_opts,
                snap.locale,
                theme,
                b_chips.clone(),
            )
        });
        match chips {
            Some(row) => row.mt(px(8.0)).into_element(),
            None => view().h(px(0.0)).into_element(),
        }
    });

    view().flex_col().w_full().child(main_bar).child(chips_slot)
}

// ---------------------------------------------------------------------------
// 2. KPI Summary Grid (6 Tiles)
// ---------------------------------------------------------------------------

pub fn render_summary_grid(
    aggregate: &AgentUsageAggregate,
    trend_buckets: &[AgentUsageTrendBucket],
    viewport_width: f32,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let cols = summary_columns(viewport_width);
    let period_delta = compute_period_trend_delta(trend_buckets);

    let (request_label, request_value, request_subtext) = if aggregate.api_requests_are_complete() {
        (
            locale.tr("API requests", "API 请求数", "API 請求數"),
            aggregate.api_requests.unwrap_or(aggregate.requests),
            format!(
                "{} {}",
                format_compact_number(aggregate.requests),
                locale.tr("turns", "轮次", "輪次")
            ),
        )
    } else {
        let sub = if aggregate.api_requests_reported_turns > 0 {
            format!(
                "{} {}",
                format_compact_number(aggregate.api_requests.unwrap_or(0)),
                locale.tr("reported reqs", "已报请求", "已報請求")
            )
        } else {
            format!(
                "{}/{} {}",
                aggregate.coverage.complete_requests,
                aggregate.coverage.total_requests,
                locale.tr("complete", "完整统计", "完整統計")
            )
        };
        (
            locale.tr("Turns", "对话轮次", "對話輪次"),
            aggregate.requests,
            sub,
        )
    };

    let total_val = aggregate.total_tokens.value.unwrap_or(0);
    let input_share = aggregate
        .input_tokens
        .value
        .filter(|_| total_val > 0)
        .map(|v| {
            format!(
                "{:.1}% {}",
                v as f64 / total_val as f64 * 100.0,
                locale.tr("of total", "占比", "佔比")
            )
        })
        .unwrap_or_else(|| {
            metric_coverage_label(aggregate.input_tokens.coverage, locale).to_string()
        });
    let output_share = aggregate
        .output_tokens
        .value
        .filter(|_| total_val > 0)
        .map(|v| {
            format!(
                "{:.1}% {}",
                v as f64 / total_val as f64 * 100.0,
                locale.tr("of total", "占比", "佔比")
            )
        })
        .unwrap_or_else(|| {
            metric_coverage_label(aggregate.output_tokens.coverage, locale).to_string()
        });
    let cached_subtext = if aggregate.cached_write_tokens.value.unwrap_or(0) > 0 {
        format!(
            "+{} {}",
            format_compact_number(aggregate.cached_write_tokens.value.unwrap_or(0)),
            locale.tr("write", "写入", "寫入")
        )
    } else {
        metric_coverage_label(aggregate.cached_tokens.coverage, locale).to_string()
    };
    let cache_hit_subtext = if aggregate.cache_hit_rate.denominator_tokens > 0 {
        format!(
            "{} / {}",
            format_compact_number(aggregate.cache_hit_rate.cached_read_tokens),
            format_compact_number(aggregate.cache_hit_rate.denominator_tokens)
        )
    } else {
        metric_coverage_label(aggregate.cache_hit_rate.coverage, locale).to_string()
    };
    let total_subtext = if aggregate.thought_tokens.value.unwrap_or(0) > 0 {
        format!(
            "{} {}",
            format_compact_number(aggregate.thought_tokens.value.unwrap_or(0)),
            locale.tr("thought", "思考", "思考")
        )
    } else {
        metric_coverage_label(aggregate.total_tokens.coverage, locale).to_string()
    };

    let tiles = vec![
        summary_metric_value_tile(
            locale.tr("Total tokens", "总 Token", "總 Token"),
            theme.chart_1(),
            &aggregate.total_tokens,
            total_subtext,
            period_delta,
            true,
            locale,
            theme,
        ),
        summary_tile(
            request_label,
            theme.chart_2(),
            format_compact_number(request_value),
            request_subtext,
            Some(format!(
                "{request_label}: {}",
                format_full_number(request_value)
            )),
            false,
            None,
            false,
            theme,
        ),
        summary_metric_value_tile(
            locale.tr("Input", "输入", "輸入"),
            theme.chart_3(),
            &aggregate.input_tokens,
            input_share,
            None,
            false,
            locale,
            theme,
        ),
        summary_metric_value_tile(
            locale.tr("Output", "输出", "輸出"),
            theme.chart_4(),
            &aggregate.output_tokens,
            output_share,
            None,
            false,
            locale,
            theme,
        ),
        summary_metric_value_tile(
            locale.tr("Cached read", "缓存读取", "快取讀取"),
            theme.chart_5(),
            &aggregate.cached_tokens,
            cached_subtext,
            None,
            false,
            locale,
            theme,
        ),
        summary_tile(
            locale.tr("Cache hit rate", "缓存命中率", "快取命中率"),
            theme.success,
            format_basis_points(aggregate.cache_hit_rate.basis_points),
            cache_hit_subtext,
            aggregate.cache_hit_rate.basis_points.map(|bp| {
                format!(
                    "{}: {} ({}/{})",
                    locale.tr("Cache hit rate", "缓存命中率", "快取命中率"),
                    format_basis_points(Some(bp)),
                    format_full_number(aggregate.cache_hit_rate.cached_read_tokens),
                    format_full_number(aggregate.cache_hit_rate.denominator_tokens),
                )
            }),
            aggregate.cache_hit_rate.basis_points.is_none(),
            None,
            true,
            theme,
        ),
    ];

    layout_grid_rows_staggered(tiles, cols, 12.0, 0)
}

#[allow(clippy::too_many_arguments)]
fn summary_metric_value_tile(
    label: &'static str,
    accent: Hsla,
    metric: &AgentUsageMetricValue,
    subtext: String,
    delta_percent: Option<f64>,
    primary: bool,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let display_value = metric
        .value
        .map(|value| {
            let formatted = format_compact_number(value);
            match metric.coverage {
                AgentUsageMetricCoverage::Partial => format!("≥ {formatted}"),
                _ => formatted,
            }
        })
        .unwrap_or_else(|| locale.tr("Unknown", "未知", "未知").to_string());
    let tooltip = Some(format!(
        "{label}: {} ({})",
        metric_full_value(metric, locale),
        metric_detail(metric, locale)
    ));
    summary_tile(
        label,
        accent,
        display_value,
        subtext,
        tooltip,
        metric.value.is_none(),
        delta_percent,
        primary,
        theme,
    )
}

#[allow(clippy::too_many_arguments)]
fn summary_tile(
    label: &'static str,
    accent: Hsla,
    value: String,
    subtext: String,
    tooltip: Option<String>,
    unknown: bool,
    delta_percent: Option<f64>,
    primary: bool,
    theme: UsageTheme,
) -> View {
    let mut header = view()
        .flex_row()
        .min_w(px(0.0))
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .min_w(px(0.0))
                .flex_1()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .size(px(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(accent),
                )
                .child(
                    text(label)
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    if let Some(delta) = delta_percent {
        let rounded = delta.round() as i64;
        let (delta_txt, delta_color) = if rounded > 0 {
            (format!("+{rounded}%"), theme.warning)
        } else if rounded < 0 {
            (format!("{rounded}%"), theme.success)
        } else {
            ("0%".to_string(), theme.fg_muted)
        };
        header = header.child(
            view()
                .flex_shrink_0()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(with_alpha(delta_color, 0.14))
                .child(
                    text(delta_txt)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(delta_color),
                ),
        );
    }

    let mut tile = view()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .justify_between()
        .gap(px(5.0))
        .rounded(px(12.0))
        .bg(if primary {
            theme.primary_kpi_surface(accent)
        } else {
            theme.surface_card
        })
        .px(px(14.0))
        .py(px(12.0))
        .child(header)
        .child(
            text(value)
                .text_size(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(if unknown { theme.fg_muted } else { theme.fg })
                .truncate(),
        )
        .child(
            text(subtext)
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if let Some(tip) = tooltip {
        tile = tile.tooltip(usage_tooltip(tip, theme));
    }

    tile
}

// ---------------------------------------------------------------------------
// 3. Trend / Annual Heatmap / 30d Model Share Card
// ---------------------------------------------------------------------------

pub fn render_trend_card(
    statistics: &AgentUsageStatistics,
    viewport_width: f32,
    signals: UsageUiSignals,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let active_view = signals.trend_view.get();
    let enabled_metrics = signals.enabled_trend_metrics.get();
    let heatmap_metric = signals.heatmap_metric.get();
    let model_metric = signals.model_metric.get();

    let section_title = match active_view {
        UsageTrendView::Bars => locale.tr("Usage trend", "用量趋势", "用量趨勢"),
        UsageTrendView::Heatmap => locale.tr(
            "Annual activity heatmap",
            "年度用量热力图",
            "年度用量熱力圖",
        ),
        UsageTrendView::Models => locale.tr(
            "Daily model share (30d)",
            "每日模型占比（近 30 天）",
            "每日模型佔比（近 30 天）",
        ),
    };

    let view_idx = match active_view {
        UsageTrendView::Bars => 0,
        UsageTrendView::Heatmap => 1,
        UsageTrendView::Models => 2,
    };
    let tv_sig = signals.trend_view;
    let th_sig = signals.trend_hover;
    let hh_sig = signals.heatmap_hover;
    let mh_sig = signals.model_hover;
    let view_switcher = segmented_control(
        vec![
            SegmentItem {
                label: locale.tr("Trend", "趋势", "趨勢").to_string(),
                icon: Some(icons::bar_chart()),
            },
            SegmentItem {
                label: locale.tr("Heatmap", "热力图", "熱力圖").to_string(),
                icon: Some(icons::calendar_grid()),
            },
            SegmentItem {
                label: locale.tr("Models", "模型占比", "模型佔比").to_string(),
                icon: Some(icons::layers()),
            },
        ],
        view_idx,
        true,
        26.0,
        theme,
        move |idx| {
            let next = match idx {
                1 => UsageTrendView::Heatmap,
                2 => UsageTrendView::Models,
                _ => UsageTrendView::Bars,
            };
            th_sig.set(None);
            hh_sig.set(None);
            mh_sig.set(None);
            tv_sig.set(next);
        },
    );

    let trailing_control: View = match active_view {
        UsageTrendView::Bars => {
            let mut legend = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(4.0));
            for s in trend_series_catalog(locale, theme) {
                let is_on = enabled_metrics.contains(&s.metric);
                let em_sig = signals.enabled_trend_metrics;
                let metric = s.metric;
                let bg = if is_on {
                    theme.surface_tile
                } else {
                    rgba(0x00000000).into()
                };
                let hover_bg = if is_on {
                    theme.surface_tile
                } else {
                    theme.surface_hover
                };
                let mut chip = button()
                    .on_press(move || {
                        let mut cur = em_sig.get_untracked();
                        crate::format::toggle_typed(&mut cur, metric);
                        em_sig.set(cur);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .bg(bg)
                    .opacity(if is_on { 1.0 } else { 0.55 })
                    .transition_all()
                    .duration(110.0)
                    .ease_out()
                    .hover(move |st| st.bg(hover_bg))
                    .child(view().size(px(7.0)).rounded_full().bg(s.color))
                    .child(
                        text(s.label)
                            .text_size(px(11.0))
                            .font_weight(if is_on {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_on { theme.fg } else { theme.fg_muted }),
                    );
                if is_on {
                    chip = chip.shadow_sm();
                }
                legend = legend.child(chip);
            }
            legend
        }
        UsageTrendView::Heatmap => {
            let hm_sig = signals.heatmap_metric;
            let hh_reset = signals.heatmap_hover;
            segmented_control(
                vec![
                    SegmentItem {
                        label: locale.tr("Tokens", "Token", "Token").to_string(),
                        icon: None,
                    },
                    SegmentItem {
                        label: locale.tr("Turns", "轮次", "輪次").to_string(),
                        icon: None,
                    },
                ],
                match heatmap_metric {
                    UsageHeatmapMetric::Tokens => 0,
                    UsageHeatmapMetric::Turns => 1,
                },
                true,
                26.0,
                theme,
                move |idx| {
                    hh_reset.set(None);
                    hm_sig.set(if idx == 1 {
                        UsageHeatmapMetric::Turns
                    } else {
                        UsageHeatmapMetric::Tokens
                    });
                },
            )
        }
        UsageTrendView::Models => {
            let mm_sig = signals.model_metric;
            let mh_reset = signals.model_hover;
            segmented_control(
                vec![
                    SegmentItem {
                        label: locale.tr("Turns", "对话轮次", "對話輪次").to_string(),
                        icon: None,
                    },
                    SegmentItem {
                        label: locale
                            .tr("Total tokens", "总 Token", "總 Token")
                            .to_string(),
                        icon: None,
                    },
                ],
                match model_metric {
                    UsageModelMetric::Requests => 0,
                    UsageModelMetric::TotalTokens => 1,
                },
                true,
                26.0,
                theme,
                move |idx| {
                    mh_reset.set(None);
                    mm_sig.set(if idx == 0 {
                        UsageModelMetric::Requests
                    } else {
                        UsageModelMetric::TotalTokens
                    });
                },
            )
        }
    };

    let chart_body = match active_view {
        UsageTrendView::Bars => render_trend_bar_chart(
            statistics,
            &enabled_metrics,
            signals.trend_hover,
            signals.trend_width,
            locale,
            theme,
        ),
        UsageTrendView::Heatmap => render_annual_heatmap_chart(
            statistics.annual.as_ref(),
            heatmap_metric,
            viewport_width,
            signals.heatmap_hover,
            signals.heatmap_width,
            locale,
            theme,
        ),
        UsageTrendView::Models => render_model_share_chart(
            statistics.annual.as_ref(),
            model_metric,
            signals.model_hover,
            signals.model_highlight_cat,
            signals.model_width,
            locale,
            theme,
        ),
    };

    let header = if viewport_width >= 840.0 {
        view()
            .flex_row()
            .w_full()
            .items_center()
            .gap(px(12.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .child(
                        text(section_title)
                            .min_w(px(0.0))
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(view().flex_shrink_0().child(view_switcher))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .child(trailing_control),
            )
    } else {
        view()
            .flex_col()
            .w_full()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(section_title)
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(trailing_control),
            )
            .child(
                view()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .child(view_switcher),
            )
    };

    usage_card(theme)
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(14.0))
        .child(header)
        .child(chart_body)
}

// ---------------------------------------------------------------------------
// 4. Insights Grid (Token Composition & Cache + Top Usage Ranked Breakdown)
// ---------------------------------------------------------------------------

pub fn render_insights_grid(
    snap: &UsageSnapshot,
    statistics: &AgentUsageStatistics,
    viewport_width: f32,
    signals: UsageUiSignals,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
) -> View {
    let cols = if viewport_width >= 920.0 { 2 } else { 1 };
    let composition =
        render_token_composition_card(&statistics.totals, signals.donut_hover, snap.locale, theme);
    let ranked = render_ranked_breakdown_card(snap, statistics, signals.ranked_tab, theme, bridge);

    layout_grid_rows_staggered(vec![composition, ranked], cols, 12.0, 5)
}

fn render_token_composition_card(
    aggregate: &AgentUsageAggregate,
    donut_hover: Signal<Option<usize>>,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let raw_input = aggregate.input_tokens.value.unwrap_or(0);
    let cache_read = aggregate.cached_tokens.value.unwrap_or(0);
    let cache_write = aggregate.cached_write_tokens.value.unwrap_or(0);
    let output = aggregate.output_tokens.value.unwrap_or(0);
    let thought = aggregate.thought_tokens.value.unwrap_or(0);
    let uncached_input = uncached_input_tokens_without_cache_double_count(
        raw_input,
        cache_read,
        cache_write,
        output,
        aggregate.total_tokens.value,
    );
    let visible_output = visible_output_tokens_without_thought_double_count(
        uncached_input,
        cache_read,
        cache_write,
        output,
        thought,
        aggregate.total_tokens.value,
    );

    let rows: [(&'static str, u64, Hsla); 5] = [
        (
            locale.tr("Uncached input", "未缓存输入", "未快取輸入"),
            uncached_input,
            theme.chart_3(),
        ),
        (
            locale.tr("Cache read", "缓存读取", "快取讀取"),
            cache_read,
            theme.success,
        ),
        (
            locale.tr("Cache write", "缓存写入", "快取寫入"),
            cache_write,
            theme.chart_2(),
        ),
        (
            locale.tr("Output", "输出", "輸出"),
            visible_output,
            theme.chart_4(),
        ),
        (
            locale.tr("Thought", "思考", "思考"),
            thought,
            theme.chart_5(),
        ),
    ];

    let composition_sum: u64 = rows
        .iter()
        .map(|(_, v, _)| *v)
        .fold(0_u64, u64::saturating_add);

    let slices: Arc<[DonutSlice]> = rows
        .iter()
        .enumerate()
        .filter(|(_, (_, v, _))| *v > 0)
        .map(|(i, (label, value, color))| DonutSlice {
            row_index: i,
            label,
            value: *value,
            color: *color,
        })
        .collect::<Vec<_>>()
        .into();

    let (center_primary, center_secondary) = if let Some(bp) = aggregate.cache_hit_rate.basis_points
    {
        (
            format_basis_points(Some(bp)),
            locale.tr("Cache hit", "缓存命中", "快取命中"),
        )
    } else {
        (
            aggregate
                .total_tokens
                .value
                .map(format_compact_number)
                .unwrap_or_else(|| "—".to_string()),
            locale.tr("Total", "总 Token", "總 Token"),
        )
    };

    let donut = render_token_composition_donut(
        slices,
        center_primary,
        center_secondary,
        donut_hover,
        theme,
    );

    let mut breakdown_list = view().flex_col().flex_1().min_w(px(0.0)).gap(px(4.0));
    for (idx, (label, value, color)) in rows.iter().enumerate() {
        let share = if composition_sum > 0 && *value > 0 {
            format!("{:.1}%", *value as f64 / composition_sum as f64 * 100.0)
        } else {
            "—".to_string()
        };
        let enter_sig = donut_hover;
        let leave_sig = donut_hover;
        let active_sig = donut_hover;
        let has_val = *value > 0;
        let tip = format!("{label}: {} ({share})", format_full_number(*value));

        breakdown_list = breakdown_list.child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(6.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(move || {
                    if active_sig.get() == Some(idx) {
                        theme.surface_hover
                    } else {
                        rgba(0x00000000).into()
                    }
                })
                .on_mouse_enter(move |_: &MouseEvent| {
                    if has_val {
                        enter_sig.set(Some(idx));
                    }
                })
                .on_mouse_leave(move |_: &MouseEvent| {
                    if leave_sig.get_untracked() == Some(idx) {
                        leave_sig.set(None);
                    }
                })
                .tooltip(usage_tooltip(tip, theme))
                .child(
                    view()
                        .flex_row()
                        .min_w(px(0.0))
                        .flex_1()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            view()
                                .size(px(8.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(*color),
                        )
                        .child(
                            text(*label)
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(share)
                                .text_size(px(11.0))
                                .tabular_nums()
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(format_compact_number(*value))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(theme.fg),
                        ),
                ),
        );
    }

    let mut stacked_bar = view()
        .flex_row()
        .w_full()
        .h(px(6.0))
        .rounded_full()
        .bg(theme.surface_subtle)
        .overflow_hidden()
        .gap(px(1.0));
    for (_, value, color) in &rows {
        if *value > 0 && composition_sum > 0 {
            let ratio = (*value as f32 / composition_sum as f32).clamp(0.015, 1.0);
            stacked_bar = stacked_bar.child(view().h_full().w(relative(ratio)).bg(*color));
        }
    }

    let mut header = view()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Token composition & cache",
                "Token 构成与缓存诊断",
                "Token 構成與快取診斷",
            ))
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg),
        );
    if let Some(bp) = aggregate.cache_hit_rate.basis_points {
        let hit_label = format!(
            "{} {}",
            locale.tr("Hit", "命中", "命中"),
            format_basis_points(Some(bp))
        );
        header = header.child(status_badge(hit_label, theme.success));
    }

    usage_card(theme)
        .flex_1()
        .min_w(px(0.0))
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(14.0))
        .child(header)
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .gap(px(16.0))
                .child(donut)
                .child(breakdown_list),
        )
        .child(stacked_bar)
}

fn render_ranked_breakdown_card(
    snap: &UsageSnapshot,
    statistics: &AgentUsageStatistics,
    ranked_tab: Signal<UsageRankedTab>,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
) -> View {
    let locale = snap.locale;
    let active_tab = ranked_tab.get();
    let entries: &[AgentUsageRankedEntry] = statistics
        .breakdowns
        .as_ref()
        .map(|b| match active_tab {
            UsageRankedTab::Models => b.models.as_slice(),
            UsageRankedTab::Agents => b.agents.as_slice(),
            UsageRankedTab::Projects => b.projects.as_slice(),
            UsageRankedTab::Sessions => b.sessions.as_slice(),
        })
        .unwrap_or(&[]);

    let tab_idx = match active_tab {
        UsageRankedTab::Models => 0,
        UsageRankedTab::Agents => 1,
        UsageRankedTab::Projects => 2,
        UsageRankedTab::Sessions => 3,
    };
    let tab_ctrl = segmented_control(
        vec![
            SegmentItem {
                label: locale.tr("Models", "模型", "模型").to_string(),
                icon: None,
            },
            SegmentItem {
                label: locale.tr("Agents", "Agent", "Agent").to_string(),
                icon: None,
            },
            SegmentItem {
                label: locale.tr("Projects", "项目", "專案").to_string(),
                icon: None,
            },
            SegmentItem {
                label: locale.tr("Sessions", "会话", "會話").to_string(),
                icon: None,
            },
        ],
        tab_idx,
        true,
        24.0,
        theme,
        move |idx| {
            ranked_tab.set(match idx {
                1 => UsageRankedTab::Agents,
                2 => UsageRankedTab::Projects,
                3 => UsageRankedTab::Sessions,
                _ => UsageRankedTab::Models,
            });
        },
    );

    let filter_kind = match active_tab {
        UsageRankedTab::Models => UsageFilterKind::Model,
        UsageRankedTab::Agents => UsageFilterKind::Agent,
        UsageRankedTab::Projects => UsageFilterKind::Project,
        UsageRankedTab::Sessions => UsageFilterKind::Session,
    };

    let is_entry_filtered = |id: &str| -> bool {
        match filter_kind {
            UsageFilterKind::Model => snap.request.model_ids.iter().any(|m| m == id),
            UsageFilterKind::Agent => snap.request.agent_ids.iter().any(|a| a.as_str() == id),
            UsageFilterKind::Project => snap.request.project_ids.iter().any(|p| p.as_str() == id),
            UsageFilterKind::Session => snap.request.session_ids.iter().any(|s| s.as_str() == id),
            UsageFilterKind::ModelSource => false,
        }
    };

    let max_tokens = entries.iter().map(|e| e.total_tokens).max().unwrap_or(0);
    let max_requests = entries.iter().map(|e| e.requests).max().unwrap_or(0);
    let sum_tokens: u64 = entries
        .iter()
        .map(|e| e.total_tokens)
        .fold(0_u64, u64::saturating_add);

    let body: View = if entries.is_empty() {
        view()
            .flex_1()
            .w_full()
            .min_h(px(140.0))
            .items_center()
            .justify_center()
            .child(
                text(locale.tr(
                    "No breakdown data in this range",
                    "当前范围内暂无排行数据",
                    "目前範圍內暫無排行資料",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
    } else {
        let mut list = view().flex_col().w_full().gap(px(6.0));
        for (index, entry) in entries.iter().take(6).enumerate() {
            let ratio = if max_tokens > 0 {
                (entry.total_tokens as f32 / max_tokens as f32).clamp(0.03, 1.0)
            } else if max_requests > 0 {
                (entry.requests as f32 / max_requests as f32).clamp(0.03, 1.0)
            } else {
                0.0
            };
            let share_text = (sum_tokens > 0 && entry.total_tokens > 0).then(|| {
                format!(
                    "{:.0}%",
                    entry.total_tokens as f64 / sum_tokens as f64 * 100.0
                )
            });
            let primary_value = if entry.total_tokens > 0 {
                format_compact_number(entry.total_tokens)
            } else {
                format!(
                    "{} {}",
                    format_compact_number(entry.requests),
                    locale.tr("turns", "轮", "輪")
                )
            };
            let active_filter = is_entry_filtered(&entry.id);
            let tooltip_text = format!(
                "{}{} · {} {} · {} {} · {}",
                entry.label,
                entry
                    .secondary_label
                    .as_deref()
                    .map(|s| format!(" ({s})"))
                    .unwrap_or_default(),
                format_full_number(entry.total_tokens),
                locale.tr("tokens", "Token", "Token"),
                format_full_number(entry.requests),
                locale.tr("turns", "轮次", "輪次"),
                locale.tr("Click to filter", "点击按此筛选", "點擊依此篩選"),
            );

            let entry_id = entry.id.clone();
            let b_click = bridge.clone();

            let mut left_info = view()
                .flex_row()
                .min_w(px(0.0))
                .flex_1()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(entry.label.clone())
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if active_filter {
                            theme.primary
                        } else {
                            theme.fg
                        })
                        .truncate(),
                );
            if let Some(sub) = entry.secondary_label.as_ref() {
                left_info = left_info.child(
                    text(sub.clone())
                        .flex_shrink_0()
                        .max_w(px(110.0))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            }

            let mut right_info = view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.0));
            if let Some(s) = share_text {
                right_info = right_info.child(
                    text(s)
                        .text_size(px(10.5))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                );
            }
            right_info = right_info.child(
                text(primary_value)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .tabular_nums()
                    .text_color(theme.fg),
            );

            list = list.child(
                button()
                    .on_press(move || {
                        b_click.send(UsageCommand::ToggleFilter {
                            kind: filter_kind,
                            id: entry_id.clone(),
                        });
                    })
                    .flex_col()
                    .w_full()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(if active_filter {
                        with_alpha(theme.primary, if theme.dark { 0.12 } else { 0.08 })
                    } else {
                        rgba(0x00000000).into()
                    })
                    .transition_all()
                    .duration(110.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .tooltip(usage_tooltip(tooltip_text, theme))
                    .child(
                        view()
                            .flex_row()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(left_info)
                            .child(right_info),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(5.0))
                            .rounded_full()
                            .bg(theme.surface_subtle)
                            .overflow_hidden()
                            .child(view().h_full().w(relative(ratio)).rounded_full().bg(
                                with_alpha(
                                    theme.primary,
                                    if index == 0 || active_filter {
                                        0.92
                                    } else {
                                        0.62
                                    },
                                ),
                            )),
                    ),
            );
        }
        list
    };

    usage_card(theme)
        .flex_1()
        .min_w(px(0.0))
        .gap(px(10.0))
        .px(px(16.0))
        .py(px(14.0))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Top usage", "用量排行", "用量排行"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(tab_ctrl),
        )
        .child(body)
}

// ---------------------------------------------------------------------------
// 5. Subscription Accounts & Quotas Card (Collapsible)
// ---------------------------------------------------------------------------

pub fn render_subscription_quotas_card(
    snap: &UsageSnapshot,
    viewport_width: f32,
    signals: UsageUiSignals,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
) -> Option<View> {
    if !snap.has_backend && snap.subscription_quotas.is_empty() {
        return None;
    }
    let locale = snap.locale;
    let quotas = snap.subscription_quotas.as_ref();
    let active_count = quotas.iter().filter(|q| quota_is_active(q)).count();
    let total_count = quotas.len();
    let show_all = signals.quotas_show_all.get();
    let expanded = signals.show_quotas.get();
    let visible_quotas = sorted_visible_quotas(quotas, show_all);
    let cols = quota_grid_columns(viewport_width);

    let active_pill_label = locale.tr_fmt(
        "{count} active",
        "{count} 个已接入",
        "{count} 個已接入",
        &[("count", active_count.to_string())],
    );
    let all_label = if total_count > 0 {
        locale.tr_fmt(
            "All ({count})",
            "全部 ({count})",
            "全部 ({count})",
            &[("count", total_count.to_string())],
        )
    } else {
        locale.tr("All 16", "全部 16 个", "全部 16 個").to_string()
    };

    let mut left_header = view().flex_row().items_center().gap(px(8.0)).child(
        text(locale.tr(
            "Subscription accounts & quotas",
            "订阅账户与额度",
            "訂閱帳戶與額度",
        ))
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg),
    );
    if total_count > 0 {
        left_header = left_header.child(status_badge(active_pill_label, theme.primary));
    }

    let mut right_header = view().flex_row().flex_wrap().items_center().gap(px(8.0));
    if expanded {
        let sa_sig = signals.quotas_show_all;
        right_header = right_header
            .child(segmented_control(
                vec![
                    SegmentItem {
                        label: locale.tr("Active", "已登录", "已登入").to_string(),
                        icon: None,
                    },
                    SegmentItem {
                        label: all_label,
                        icon: None,
                    },
                ],
                usize::from(show_all),
                true,
                26.0,
                theme,
                move |idx| sa_sig.set(idx == 1),
            ))
            .child({
                let b_ref = bridge.clone();
                secondary_btn(
                    if snap.quotas_loading {
                        locale.tr("Checking...", "查询中...", "查詢中...")
                    } else {
                        locale.tr("Refresh", "刷新", "重新整理")
                    },
                    Some(icons::refresh()),
                    snap.quotas_loading,
                    true,
                    26.0,
                    theme,
                    move || b_ref.send(UsageCommand::RefreshQuotas { force: true }),
                )
            });
    }

    let sq_sig = signals.show_quotas;
    right_header = right_header.child(ghost_btn(
        if expanded {
            locale.tr("Hide", "收起", "收合")
        } else {
            locale.tr("Show quotas", "展开订阅额度", "展開訂閱額度")
        },
        Some(if expanded {
            icons::chevron_up()
        } else {
            icons::chevron_down()
        }),
        false,
        false,
        24.0,
        theme,
        move || sq_sig.set(!sq_sig.get_untracked()),
    ));

    let header = view()
        .flex_row()
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(left_header)
        .child(right_header);

    let mut card = usage_card(theme)
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(14.0))
        .child(header);

    if expanded {
        let body: View = if snap.quotas_loading && quotas.is_empty() {
            let placeholders = (0..3)
                .map(|_| {
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(skeleton_bar(116.0, 1.0, theme))
                })
                .collect();
            layout_grid_rows(placeholders, cols, 12.0)
        } else if visible_quotas.is_empty()
            && let Some(error_detail) = snap.quotas_error.as_ref()
        {
            let b_retry = bridge;
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(10.0))
                .bg(with_alpha(
                    theme.danger,
                    if theme.dark { 0.14 } else { 0.10 },
                ))
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(locale.tr(
                                "Failed to load native agent subscription quotas",
                                "获取原生 Agent 订阅额度失败",
                                "取得原生 Agent 訂閱額度失敗",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(error_detail.clone())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(secondary_btn(
                    locale.tr("Retry", "重试", "重試"),
                    None,
                    false,
                    true,
                    26.0,
                    theme,
                    move || b_retry.send(UsageCommand::RefreshQuotas { force: true }),
                ))
        } else if visible_quotas.is_empty() {
            let sa_cta = signals.quotas_show_all;
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(10.0))
                .bg(theme.surface_tile)
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(locale.tr(
                                "No active native agent subscriptions detected",
                                "暂未检测到已登录的原生 Agent 订阅账号",
                                "暫未偵測到已登入的原生 Agent 訂閱帳號",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Sign in through an Agent CLI or switch to All to inspect detection status for all 16 Agents.",
                                "在对应 Agent CLI 登录账号即可自动采集实时额度，或切换到「全部」查看 16 个 Agent 的检测状态。",
                                "在對應 Agent CLI 登入帳號即可自動採集即時額度，或切換至「全部」檢視 16 個 Agent 的偵測狀態。",
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(secondary_btn(
                    locale.tr("Show all 16", "查看全部 16 个", "檢視全部 16 個"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || sa_cta.set(true),
                ))
        } else {
            let cards = visible_quotas
                .into_iter()
                .map(|q| render_agent_quota_card(q, snap.now_ms, locale, theme))
                .collect();
            layout_grid_rows(cards, cols, 12.0)
        };
        card = card.child(body);
    }

    Some(card)
}

fn render_agent_quota_card(
    quota: &AgentSubscriptionQuota,
    now_ms: i64,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let status_color = theme.quota_status_color(quota);
    let status_label = quota_status_label(quota.status, locale);

    let mut windows: Vec<&AgentQuotaWindow> = quota.windows.iter().collect();
    if windows.len() > 4 {
        windows.sort_by(|left, right| {
            let l = left.effective_remaining_percent().unwrap_or(101.0);
            let r = right.effective_remaining_percent().unwrap_or(101.0);
            l.total_cmp(&r)
        });
    }
    let shown_windows: Vec<&AgentQuotaWindow> = windows.iter().take(4).copied().collect();
    let hidden_count = windows.len().saturating_sub(shown_windows.len());
    let hidden_tooltip = if hidden_count > 0 {
        Some(
            windows
                .iter()
                .skip(4)
                .map(|w| {
                    let pct = w
                        .effective_remaining_percent()
                        .map(|p| format!("{p:.0}%"))
                        .unwrap_or_else(|| "—".to_string());
                    format!("{}: {pct}", w.label)
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    } else {
        None
    };

    let identity_line = match (quota.account_label.as_deref(), quota.auth_mode.as_deref()) {
        (Some(account), Some(auth)) => Some(format!("{account} · {auth}")),
        (Some(account), None) => Some(account.to_string()),
        (None, Some(auth)) => Some(auth.to_string()),
        (None, None) => None,
    };

    let mut title_group = view()
        .flex_row()
        .min_w(px(0.0))
        .flex_1()
        .items_center()
        .gap(px(6.0))
        .child(
            text(quota.agent_label.clone())
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(plan) = quota.plan_label.as_ref() {
        title_group = title_group.child(
            view()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(with_alpha(theme.primary, 0.12))
                .child(
                    text(plan.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.primary),
                ),
        );
    }

    let mut card = view()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .gap(px(10.0))
        .rounded(px(10.0))
        .bg(theme.surface_tile)
        .px(px(14.0))
        .py(px(12.0))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(title_group)
                .child(status_badge(status_label, status_color)),
        );

    if let Some(identity) = identity_line {
        card = card.child(
            text(identity)
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    if !shown_windows.is_empty() {
        let mut bars = view().flex_col().w_full().gap(px(8.0));
        for w in shown_windows {
            bars = bars.child(render_compact_quota_bar_row(w, now_ms, locale, theme));
        }
        if let Some(tip) = hidden_tooltip {
            let more_label = locale.tr_fmt(
                "+{count} more windows",
                "+{count} 项更多配额",
                "+{count} 項更多配額",
                &[("count", hidden_count.to_string())],
            );
            bars = bars.child(
                text(more_label)
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .tooltip(usage_tooltip(tip, theme)),
            );
        }
        card = card.child(bars);
    }

    if !quota.balances.is_empty() {
        let mut balances = view().flex_row().flex_wrap().w_full().gap(px(6.0));
        for b in &quota.balances {
            let value = match (b.used, b.limit) {
                (Some(used), Some(limit)) => format!(
                    "{} / {}",
                    format_balance_amount(used, &b.currency),
                    format_balance_amount(limit, &b.currency),
                ),
                _ => format_balance_amount(b.total, &b.currency),
            };
            balances = balances.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .py(px(2.5))
                    .rounded(px(5.0))
                    .bg(theme.surface_subtle)
                    .child(
                        text(format!("{}:", b.label))
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(value)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(theme.fg),
                    ),
            );
        }
        card = card.child(balances);
    }

    if !quota.details.is_empty() {
        let max_details = if quota.windows.is_empty() { 3 } else { 2 };
        let mut details = view()
            .flex_col()
            .w_full()
            .gap(px(3.0))
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(theme.surface_subtle);
        for item in quota.details.iter().take(max_details) {
            details = details.child(
                view()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(item.label.clone())
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(item.value.clone())
                            .min_w(px(0.0))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            );
        }
        card = card.child(details);
    }

    if quota.windows.is_empty()
        && quota.balances.is_empty()
        && let Some(note) = quota.note.as_ref()
    {
        card = card.child(
            text(note.clone())
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );
    }

    card
}

fn render_compact_quota_bar_row(
    window: &AgentQuotaWindow,
    now_ms: i64,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let rem_pct = window.effective_remaining_percent();
    let bar_color = theme.quota_remaining_color(rem_pct, window.unlimited);
    let fill_ratio = rem_pct
        .map(|p| (p / 100.0).clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);

    let readout = if window.unlimited {
        locale.tr("Unlimited", "不限量", "不限量").to_string()
    } else if let Some(rem) = rem_pct {
        format!("{:.0}% {}", rem, locale.tr("left", "剩余", "剩餘"))
    } else {
        "—".to_string()
    };

    let mut right = view()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.0));
    if let Some(ms) = window.resets_at_ms
        && let Some(countdown) = format_reset_countdown(ms, now_ms, locale)
    {
        right = right.child(
            text(countdown)
                .text_size(px(10.5))
                .tabular_nums()
                .text_color(theme.fg_muted),
        );
    }
    right = right.child(
        text(readout)
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .tabular_nums()
            .text_color(bar_color),
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(window.label.clone())
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(right),
        )
        .child(
            view()
                .w_full()
                .h(px(5.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .w(relative(fill_ratio))
                        .rounded_full()
                        .bg(bar_color),
                ),
        )
}

// ---------------------------------------------------------------------------
// 6. Dimension Breakdown Table Card (Sortable + Searchable + Drilldown)
// ---------------------------------------------------------------------------

const COL_WIDTHS: [f32; 9] = [260.0, 84.0, 108.0, 100.0, 100.0, 100.0, 92.0, 128.0, 112.0];
const TABLE_MIN_WIDTH: f32 = 1084.0;

pub fn render_dimensions_table_card(
    snap: &UsageSnapshot,
    statistics: Arc<AgentUsageStatistics>,
    table_search: Signal<String>,
    theme: UsageTheme,
    bridge: Arc<UsageBridge>,
) -> View {
    let locale = snap.locale;
    let selected_dim = snap.request.dimension;
    let sort_metric = snap.request.sort_metric;
    let sort_direction = snap.request.sort_direction;

    let dimensions = [
        AgentUsageDimension::Time,
        AgentUsageDimension::Agent,
        AgentUsageDimension::Project,
        AgentUsageDimension::ModelProvider,
        AgentUsageDimension::Model,
    ];

    let active_dim_idx = dimensions
        .iter()
        .position(|d| *d == selected_dim)
        .unwrap_or(0);
    let dim_items: Vec<SegmentItem> = dimensions
        .iter()
        .map(|dim| SegmentItem {
            label: dimension_tab_label(*dim, locale).to_string(),
            icon: None,
        })
        .collect();
    let b_dim = bridge.clone();
    let clear_q = table_search;
    let dim_tabs = segmented_control(dim_items, active_dim_idx, true, 28.0, theme, move |idx| {
        if let Some(&dim) = dimensions.get(idx) {
            clear_q.set(String::new());
            b_dim.send(UsageCommand::ChooseDimension(dim));
        }
    });

    // Client-side search box (zero backend round-trip, reactive without rebuilding input)
    let search_ref = element_ref();
    let focus_after_clear = search_ref;
    let total_rows = statistics.dimension_rows.len();
    let search_suffix = dynamic(move || {
        if !table_search.get().is_empty() {
            button()
                .on_press(move || {
                    table_search.set(String::new());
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
        } else {
            text(format!("{total_rows}"))
                .text_size(px(10.5))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .into_element()
        }
    });

    let search_input = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .w(px(210.0))
        .px(px(9.0))
        .rounded(px(8.0))
        .bg(theme.surface_tile)
        .child(
            svg(icons::search())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                input()
                    .element_ref(&search_ref)
                    .w_full()
                    .value(move || table_search.get())
                    .placeholder(locale.tr("Filter rows…", "筛选行…", "篩選列…"))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.fg)
                    .text_size(px(11.5))
                    .text_color(theme.fg)
                    .on_change(move |v: &str| table_search.set(v.to_string())),
            ),
        )
        .child(search_suffix);

    let header_bar = view()
        .flex_row()
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(10.0))
        .child(dim_tabs)
        .child(search_input);

    // Table column headers
    let columns: [(&'static str, Option<AgentUsageSortMetric>); 9] = [
        (dimension_label(selected_dim, locale), None),
        (
            locale.tr("Requests", "请求", "請求"),
            Some(AgentUsageSortMetric::Requests),
        ),
        (
            locale.tr("Total", "总量", "總量"),
            Some(AgentUsageSortMetric::TotalTokens),
        ),
        (
            locale.tr("Input", "输入", "輸入"),
            Some(AgentUsageSortMetric::InputTokens),
        ),
        (
            locale.tr("Output", "输出", "輸出"),
            Some(AgentUsageSortMetric::OutputTokens),
        ),
        (
            locale.tr("Cache", "缓存", "快取"),
            Some(AgentUsageSortMetric::CachedTokens),
        ),
        (
            locale.tr("Hit rate", "命中率", "命中率"),
            Some(AgentUsageSortMetric::CacheHitRate),
        ),
        (
            locale.tr("Last activity", "最近活动", "最近活動"),
            Some(AgentUsageSortMetric::LastActivity),
        ),
        (locale.tr("Coverage", "上报覆盖", "回報覆蓋"), None),
    ];

    let mut thead = view()
        .flex_row()
        .w_full()
        .min_w(px(TABLE_MIN_WIDTH))
        .h(px(36.0))
        .items_center()
        .bg(theme.table_header_bg());

    for (col_ix, (col_label, target_metric)) in columns.iter().enumerate() {
        let w = COL_WIDTHS[col_ix];
        if col_ix == 0 {
            thead = thead.child(
                view()
                    .flex_1()
                    .min_w(px(w))
                    .h_full()
                    .flex_row()
                    .items_center()
                    .px(px(14.0))
                    .child(
                        text(*col_label)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        } else if let Some(metric) = *target_metric {
            let is_sorted = sort_metric == metric;
            let next_cmd = if !is_sorted {
                UsageCommand::ApplyTableSort {
                    metric,
                    direction: AgentUsageSortDirection::Descending,
                }
            } else {
                match sort_direction {
                    AgentUsageSortDirection::Descending => UsageCommand::ApplyTableSort {
                        metric,
                        direction: AgentUsageSortDirection::Ascending,
                    },
                    AgentUsageSortDirection::Ascending => UsageCommand::ApplyTableSort {
                        metric: AgentUsageSortMetric::default(),
                        direction: AgentUsageSortDirection::default(),
                    },
                }
            };
            let sort_icon = if !is_sorted {
                icons::arrow_up_down()
            } else {
                match sort_direction {
                    AgentUsageSortDirection::Descending => icons::arrow_down(),
                    AgentUsageSortDirection::Ascending => icons::arrow_up(),
                }
            };
            let b_sort = bridge.clone();
            thead = thead.child(
                button()
                    .on_press(move || b_sort.send(next_cmd.clone()))
                    .w(px(w))
                    .flex_shrink_0()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(*col_label)
                            .text_size(px(11.5))
                            .font_weight(if is_sorted {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if is_sorted { theme.fg } else { theme.fg_muted })
                            .truncate(),
                    )
                    .child(svg(sort_icon).size(px(12.0)).flex_shrink_0().text_color(
                        if is_sorted {
                            theme.primary
                        } else {
                            with_alpha(theme.fg_muted, 0.7)
                        },
                    )),
            );
        } else {
            thead = thead.child(
                view()
                    .w(px(w))
                    .flex_shrink_0()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .px(px(10.0))
                    .child(
                        text(*col_label)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }
    }

    let drilldown_kind: Option<UsageFilterKind> = match selected_dim {
        AgentUsageDimension::Time => None,
        AgentUsageDimension::Agent => Some(UsageFilterKind::Agent),
        AgentUsageDimension::Project => Some(UsageFilterKind::Project),
        AgentUsageDimension::ModelProvider => Some(UsageFilterKind::ModelSource),
        AgentUsageDimension::Model => Some(UsageFilterKind::Model),
    };

    let b_rows = bridge;
    let tbody = dynamic(move || {
        let query_lower = table_search.get().trim().to_ascii_lowercase();
        let filtered_rows: Vec<&AgentUsageDimensionRow> = statistics
            .dimension_rows
            .iter()
            .filter(|row| {
                query_lower.is_empty()
                    || row.label.to_ascii_lowercase().contains(&query_lower)
                    || row.id.to_ascii_lowercase().contains(&query_lower)
            })
            .collect();

        let mut tbody = view().flex_col().w_full().min_w(px(TABLE_MIN_WIDTH));
        if filtered_rows.is_empty() {
            tbody = tbody.child(
                view()
                    .w_full()
                    .h(px(96.0))
                    .items_center()
                    .justify_center()
                    .child(
                        text(locale.tr(
                            "No usage facts match these filters",
                            "没有符合筛选条件的用量记录",
                            "沒有符合篩選條件的用量記錄",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            );
        } else {
            for (row_ix, row) in filtered_rows.iter().enumerate() {
                let agg = &row.aggregate;
                let row_bg = if row_ix % 2 == 1 {
                    theme.table_zebra_bg()
                } else {
                    rgba(0x00000000).into()
                };

                let label_cell: AnyElement = if let Some(fk) = drilldown_kind {
                    let row_id = row.id.clone();
                    let b_row = b_rows.clone();
                    let tip = format!(
                        "{} · {}",
                        row.label,
                        locale.tr("Click to filter", "点击按此筛选", "點擊依此篩選")
                    );
                    button()
                        .on_press(move || {
                            b_row.send(UsageCommand::ToggleFilter {
                                kind: fk,
                                id: row_id.clone(),
                            });
                        })
                        .flex_1()
                        .min_w(px(COL_WIDTHS[0]))
                        .h_full()
                        .flex_row()
                        .items_center()
                        .px(px(14.0))
                        .tooltip(usage_tooltip(tip, theme))
                        .child(
                            text(row.label.clone())
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .into_element()
                } else {
                    view()
                        .flex_1()
                        .min_w(px(COL_WIDTHS[0]))
                        .h_full()
                        .flex_row()
                        .items_center()
                        .px(px(14.0))
                        .tooltip(usage_tooltip(row.label.clone(), theme))
                        .child(
                            text(row.label.clone())
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .into_element()
                };

                let requests_tip = format!(
                    "{}: {}. {}",
                    locale.tr("Requests", "请求", "請求"),
                    format_full_number(agg.requests),
                    locale.tr(
                        "Dispatched prompt executions",
                        "实际发送的 prompt 执行数",
                        "實際傳送的 prompt 執行數",
                    )
                );
                let hit_tip = format!(
                    "{}: {}. {}",
                    locale.tr("Cache hit rate", "缓存命中率", "快取命中率"),
                    format_basis_points(agg.cache_hit_rate.basis_points),
                    cache_hit_detail(&agg.cache_hit_rate, locale)
                );
                let last_act_val = agg
                    .last_activity_at_ms
                    .map(format_timestamp)
                    .unwrap_or_else(|| "-".to_string());
                let last_act_tip = agg.last_activity_at_ms.map(|ts| {
                    format!(
                        "{}: {}",
                        locale.tr("Last activity", "最近活动", "最近活動"),
                        format_timestamp(ts)
                    )
                });

                let tr = view()
                    .flex_row()
                    .w_full()
                    .h(px(40.0))
                    .items_center()
                    .bg(row_bg)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(label_cell)
                    .child(table_value_cell(
                        COL_WIDTHS[1],
                        format_compact_number(agg.requests),
                        false,
                        Some(requests_tip),
                        theme,
                    ))
                    .child(table_metric_cell(
                        COL_WIDTHS[2],
                        locale.tr("Total tokens", "总 Token", "總 Token"),
                        &agg.total_tokens,
                        locale,
                        theme,
                    ))
                    .child(table_metric_cell(
                        COL_WIDTHS[3],
                        locale.tr("Input tokens", "输入 Token", "輸入 Token"),
                        &agg.input_tokens,
                        locale,
                        theme,
                    ))
                    .child(table_metric_cell(
                        COL_WIDTHS[4],
                        locale.tr("Output tokens", "输出 Token", "輸出 Token"),
                        &agg.output_tokens,
                        locale,
                        theme,
                    ))
                    .child(table_metric_cell(
                        COL_WIDTHS[5],
                        locale.tr("Cached read tokens", "缓存读取 Token", "快取讀取 Token"),
                        &agg.cached_tokens,
                        locale,
                        theme,
                    ))
                    .child(table_value_cell(
                        COL_WIDTHS[6],
                        format_basis_points(agg.cache_hit_rate.basis_points),
                        agg.cache_hit_rate.basis_points.is_none(),
                        Some(hit_tip),
                        theme,
                    ))
                    .child(table_value_cell(
                        COL_WIDTHS[7],
                        last_act_val,
                        agg.last_activity_at_ms.is_none(),
                        last_act_tip,
                        theme,
                    ))
                    .child(table_value_cell(
                        COL_WIDTHS[8],
                        coverage_compact_label(&agg.coverage, locale),
                        true,
                        Some(coverage_detail(agg, locale)),
                        theme,
                    ));

                tbody = tbody.child(tr);
            }
        }

        tbody.into_element()
    });

    let table_scroll = scroll().horizontal().w_full().child(
        view()
            .flex_col()
            .w_full()
            .min_w(px(TABLE_MIN_WIDTH))
            .child(thead)
            .child(tbody),
    );

    usage_card(theme)
        .overflow_hidden()
        .child(header_bar)
        .child(table_scroll)
}

fn table_value_cell(
    width: f32,
    value: String,
    muted: bool,
    tooltip: Option<String>,
    theme: UsageTheme,
) -> View {
    let mut cell = view()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .flex_row()
        .items_center()
        .justify_end()
        .px(px(8.0))
        .child(
            text(value)
                .text_size(px(12.0))
                .tabular_nums()
                .text_color(if muted { theme.fg_muted } else { theme.fg })
                .truncate(),
        );
    if let Some(tip) = tooltip {
        cell = cell.tooltip(usage_tooltip(tip, theme));
    }
    cell
}

fn table_metric_cell(
    width: f32,
    label: &'static str,
    metric: &AgentUsageMetricValue,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let tip = format!(
        "{label}: {}. {}",
        metric_full_value(metric, locale),
        metric_detail(metric, locale)
    );
    table_value_cell(
        width,
        usage_metric_compact_text(metric),
        metric.value.is_none(),
        Some(tip),
        theme,
    )
}

// ---------------------------------------------------------------------------
// Responsive row-chunked grid helper (flex rows of equal-width items)
// ---------------------------------------------------------------------------

fn layout_grid_rows(items: Vec<View>, columns: usize, gap_px: f32) -> View {
    layout_grid_rows_inner(items, columns, gap_px, None)
}

fn layout_grid_rows_staggered(
    items: Vec<View>,
    columns: usize,
    gap_px: f32,
    start_slot: usize,
) -> View {
    layout_grid_rows_inner(items, columns, gap_px, Some(start_slot))
}

fn layout_grid_rows_inner(
    items: Vec<View>,
    columns: usize,
    gap_px: f32,
    reveal_start_slot: Option<usize>,
) -> View {
    let cols = columns.max(1);
    let mut grid = view().flex_col().w_full().gap(px(gap_px));
    let mut iter = items.into_iter().peekable();
    let mut index = 0_usize;
    while iter.peek().is_some() {
        let mut row = view().flex_row().w_full().gap(px(gap_px));
        let mut placed = 0;
        while placed < cols {
            if let Some(item) = iter.next() {
                let item = match reveal_start_slot {
                    Some(start) => {
                        vibex_nsh_ui::bind_card_grid_reveal_slot(item, start.saturating_add(index))
                    }
                    None => item,
                };
                index += 1;
                row = row.child(item);
            } else {
                // Invisible spacer so partial final rows preserve column alignment
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            placed += 1;
        }
        grid = grid.child(row);
    }
    grid
}
