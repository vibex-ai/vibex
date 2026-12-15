//! GPU-accelerated Native Shell (`nsh`) Canvas charts for the Usage Statistics
//! dashboard:
//!
//! 1. Stacked Trend Bar Chart (with K/M/B axis, dashed grid, hover inspection)
//! 2. Annual 365-Day Activity Heatmap (single Canvas instead of ~400 DOM nodes)
//! 3. Trailing 30-Day 100%-Stacked Model Share Chart (with interactive legend highlight)
//! 4. Token Composition Donut Chart (bidirectional hover sync with breakdown rows)
//! 5. Weekday × Hour Activity Heatmap (single Canvas instead of 168 DOM nodes)

use std::collections::BTreeSet;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use chrono::{Datelike as _, NaiveDate};
use nsh_core::{
    canvas::{CanvasTextAlign, CanvasTextBaseline},
    prelude::*,
};
use vibex_core::{
    AgentUsageAnnualProjection, AgentUsageBreakdowns, AgentUsageStatistics, AgentUsageTrendMetric,
    AgentUsageWeekdayHourCell,
};

use crate::{
    bridge::{UsageHeatmapMetric, UsageLocale, UsageModelMetric},
    controls::{centered_message, usage_card},
    format::{
        USAGE_CHART_HEIGHT, USAGE_HEATMAP_GAP, USAGE_HEATMAP_MIN_WIDTH,
        USAGE_MODEL_CHART_MIN_WIDTH, axis_ticks, format_full_number, format_token_axis_k,
        full_weekday_label, heatmap_cell_height, heatmap_level, heatmap_start_row,
        heatmap_weekday_label, metric_value_text, model_axis_tick_label, model_day_value,
        model_metric_label, month_label, nice_axis_upper, normalized_shares,
        ranked_model_identities_for_days, recent_model_days, stack_values, trend_label_step,
        trend_label_visible, trend_value, usage_heatmap_entries,
    },
    theme::{UsageTheme, with_alpha},
};

const TREND_AXIS_LEFT: f32 = 48.0;
const TREND_AXIS_RIGHT: f32 = 10.0;
const TREND_AXIS_TOP: f32 = 10.0;
const TREND_AXIS_BOTTOM: f32 = 24.0;
const MODEL_AXIS_LEFT: f32 = 40.0;

#[derive(Clone)]
pub struct TrendSeriesMeta {
    pub metric: AgentUsageTrendMetric,
    pub label: &'static str,
    pub color: Hsla,
}

#[derive(Clone)]
pub struct DonutSlice {
    pub row_index: usize,
    pub label: &'static str,
    pub value: u64,
    pub color: Hsla,
}

pub fn trend_series_catalog(locale: UsageLocale, theme: UsageTheme) -> [TrendSeriesMeta; 4] {
    [
        TrendSeriesMeta {
            metric: AgentUsageTrendMetric::TotalTokens,
            label: locale.tr("Total", "总量", "總量"),
            color: theme.chart_2(),
        },
        TrendSeriesMeta {
            metric: AgentUsageTrendMetric::InputTokens,
            label: locale.tr("Input", "输入", "輸入"),
            color: theme.chart_3(),
        },
        TrendSeriesMeta {
            metric: AgentUsageTrendMetric::OutputTokens,
            label: locale.tr("Output", "输出", "輸出"),
            color: theme.chart_4(),
        },
        TrendSeriesMeta {
            metric: AgentUsageTrendMetric::CachedTokens,
            label: locale.tr("Cache", "缓存", "快取"),
            color: theme.chart_5(),
        },
    ]
}

// ---------------------------------------------------------------------------
// Shared floating chart tooltip card
// ---------------------------------------------------------------------------

struct TooltipRow {
    color: Option<Hsla>,
    label: String,
    value: String,
}

fn floating_tooltip(
    title: String,
    rows: Vec<TooltipRow>,
    cursor_x: f32,
    cursor_y: f32,
    container_w: f32,
    container_h: f32,
    theme: UsageTheme,
) -> View {
    let est_w = 216.0_f32;
    let est_h = (32.0 + rows.len() as f32 * 18.0).min(container_h.max(60.0));
    let gap = 12.0;

    let left = if cursor_x + gap + est_w <= container_w - 4.0 {
        cursor_x + gap
    } else {
        (cursor_x - gap - est_w).max(4.0)
    };
    let top = (cursor_y - est_h * 0.35).clamp(4.0, (container_h - est_h - 4.0).max(4.0));

    let mut card = view()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(est_w))
        .pointer_events(PointerEvents::None)
        .flex_col()
        .gap(px(4.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border_strong)
        .child(
            text(title)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    for row in rows {
        let mut line = view()
            .flex_row()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0));

        let mut left_part = view()
            .flex_row()
            .min_w(px(0.0))
            .flex_1()
            .items_center()
            .gap(px(5.0));
        if let Some(c) = row.color {
            left_part =
                left_part.child(view().size(px(7.0)).rounded(px(2.0)).flex_shrink_0().bg(c));
        }
        left_part = left_part.child(
            text(row.label)
                .min_w(px(0.0))
                .text_size(px(10.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );

        line = line.child(left_part).child(
            text(row.value)
                .flex_shrink_0()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(theme.fg),
        );
        card = card.child(line);
    }

    card
}

// ---------------------------------------------------------------------------
// 1. Stacked Trend Bar Chart
// ---------------------------------------------------------------------------

pub fn render_trend_bar_chart(
    statistics: &AgentUsageStatistics,
    enabled_metrics: &[AgentUsageTrendMetric],
    hover_sig: Signal<Option<(usize, f32, f32)>>,
    width_sig: Signal<f32>,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let series: Arc<[TrendSeriesMeta]> = trend_series_catalog(locale, theme)
        .into_iter()
        .filter(|s| enabled_metrics.contains(&s.metric))
        .collect::<Vec<_>>()
        .into();
    let has_metrics = !series.is_empty();

    let bucket_labels: Arc<[String]> = statistics
        .trend_buckets
        .iter()
        .map(|b| b.label.clone())
        .collect::<Vec<_>>()
        .into();
    let raw_values: Arc<[Vec<Option<u64>>]> = statistics
        .trend_buckets
        .iter()
        .map(|b| {
            series
                .iter()
                .map(|s| trend_value(&b.aggregate, s.metric))
                .collect()
        })
        .collect::<Vec<_>>()
        .into();

    let has_values = raw_values
        .iter()
        .any(|vals| vals.iter().any(|v| v.is_some_and(|n| n > 0)));
    let stacked: Arc<[Vec<crate::format::StackedPoint>]> =
        stack_values(&raw_values, series.len()).into();

    let max_stack: u64 = stacked
        .last()
        .map(|pts| pts.iter().map(|p| p.y1.ceil() as u64).max().unwrap_or(0))
        .unwrap_or(0);
    let y_max = nice_axis_upper(max_stack, 1_000);
    let ticks = axis_ticks(y_max);
    let bucket_count = bucket_labels.len();
    let chart_h = USAGE_CHART_HEIGHT;

    let p_labels = bucket_labels.clone();
    let p_series = series.clone();
    let p_stacked = stacked.clone();
    let chart_canvas = canvas(move || {
        let w = width_sig.get().max(240.0);
        let plot_w = (w - TREND_AXIS_LEFT - TREND_AXIS_RIGHT).max(1.0);
        let plot_h = (chart_h - TREND_AXIS_TOP - TREND_AXIS_BOTTOM).max(1.0);
        let hovered_idx = hover_sig.get().map(|(i, _, _)| i);

        let mut p = Painter::new();

        // Gridlines & left Y-axis ticks
        p = p
            .font("10px sans-serif")
            .text_align(CanvasTextAlign::Right)
            .text_baseline(CanvasTextBaseline::Middle);

        for (tick_i, tick_val) in ticks.iter().enumerate() {
            let ratio = *tick_val as f32 / y_max.max(1) as f32;
            let y = TREND_AXIS_TOP + plot_h * (1.0 - ratio);

            p = p
                .save()
                .begin_path()
                .stroke_color(if tick_i == ticks.len() - 1 {
                    theme.border
                } else {
                    theme.chart_grid
                })
                .line_width(px(1.0));
            if tick_i != ticks.len() - 1 {
                p = p.line_dash(&[px(3.0), px(3.0)]);
            }
            p = p
                .move_to(TREND_AXIS_LEFT, y)
                .line_to(TREND_AXIS_LEFT + plot_w, y)
                .stroke()
                .restore();

            p = p.fill_color(theme.fg_muted).fill_text(
                &format_token_axis_k(*tick_val),
                TREND_AXIS_LEFT - 8.0,
                y,
            );
        }

        if bucket_count > 0 {
            let slot_w = plot_w / bucket_count as f32;
            let bar_w = (slot_w * 0.62).clamp(3.0, 28.0);
            let bar_offset = (slot_w - bar_w) * 0.5;

            // Hover column band
            if let Some(hi) = hovered_idx
                && hi < bucket_count
            {
                let band_x = TREND_AXIS_LEFT + hi as f32 * slot_w;
                p = p
                    .fill_color(with_alpha(
                        theme.primary,
                        if theme.dark { 0.10 } else { 0.08 },
                    ))
                    .begin_path()
                    .round_rect(
                        bounds(
                            point(px(band_x + 1.0), px(TREND_AXIS_TOP)),
                            size(px((slot_w - 2.0).max(2.0)), px(plot_h)),
                        ),
                        px(4.0),
                    )
                    .fill();
            }

            // Stacked bar segments
            for (series_i, meta) in p_series.iter().enumerate() {
                let Some(points) = p_stacked.get(series_i) else {
                    continue;
                };
                for (bucket_i, pt) in points.iter().enumerate() {
                    if pt.y1 <= pt.y0 {
                        continue;
                    }
                    let y_top = TREND_AXIS_TOP + plot_h * (1.0 - (pt.y1 / y_max.max(1) as f32));
                    let y_bot = TREND_AXIS_TOP + plot_h * (1.0 - (pt.y0 / y_max.max(1) as f32));
                    let seg_h = (y_bot - y_top).max(1.5);
                    let seg_x = TREND_AXIS_LEFT + bucket_i as f32 * slot_w + bar_offset;
                    let is_dimmed = hovered_idx.is_some_and(|hi| hi != bucket_i);
                    let color = if is_dimmed {
                        with_alpha(meta.color, 0.52)
                    } else {
                        meta.color
                    };

                    p = p
                        .fill_color(color)
                        .begin_path()
                        .round_rect(
                            bounds(point(px(seg_x), px(y_top)), size(px(bar_w), px(seg_h))),
                            px(2.5),
                        )
                        .fill();
                }
            }

            // X-axis thinned labels
            let step = trend_label_step(bucket_count);
            p = p
                .font("10px sans-serif")
                .text_baseline(CanvasTextBaseline::Top)
                .fill_color(theme.fg_muted);
            for (i, label) in p_labels.iter().enumerate() {
                if !trend_label_visible(i, bucket_count, step) {
                    continue;
                }
                let cx = TREND_AXIS_LEFT + i as f32 * slot_w + slot_w * 0.5;
                let align = if i == 0 {
                    CanvasTextAlign::Left
                } else if i + 1 == bucket_count {
                    CanvasTextAlign::Right
                } else {
                    CanvasTextAlign::Center
                };
                let draw_x = if i == 0 {
                    TREND_AXIS_LEFT
                } else if i + 1 == bucket_count {
                    TREND_AXIS_LEFT + plot_w
                } else {
                    cx
                };
                p = p
                    .text_align(align)
                    .fill_text(label, draw_x, TREND_AXIS_TOP + plot_h + 7.0);
            }
        }

        p
    })
    .w_full()
    .h(px(chart_h));

    let hover_move = hover_sig;
    let width_move = width_sig;
    let hover_leave = hover_sig;
    let width_layout = width_sig;

    let mut container = view()
        .relative()
        .w_full()
        .min_w(px(0.0))
        .h(px(chart_h))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (width_layout.get_untracked() - w).abs() > 0.5 {
                width_layout.set(w);
            }
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            if bucket_count == 0 {
                return;
            }
            let x = ev.position.x.0;
            let y = ev.position.y.0;
            let w = width_move.get_untracked().max(240.0);
            let plot_w = (w - TREND_AXIS_LEFT - TREND_AXIS_RIGHT).max(1.0);
            let plot_h = (chart_h - TREND_AXIS_TOP - TREND_AXIS_BOTTOM).max(1.0);
            if x >= TREND_AXIS_LEFT
                && x <= TREND_AXIS_LEFT + plot_w
                && y >= TREND_AXIS_TOP
                && y <= TREND_AXIS_TOP + plot_h
            {
                let slot_w = plot_w / bucket_count as f32;
                let idx = (((x - TREND_AXIS_LEFT) / slot_w).floor() as usize)
                    .min(bucket_count.saturating_sub(1));
                hover_move.set(Some((idx, x, y)));
            } else if hover_move.get_untracked().is_some() {
                hover_move.set(None);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if hover_leave.get_untracked().is_some() {
                hover_leave.set(None);
            }
        })
        .child(chart_canvas);

    if !has_values {
        container = container.child(
            view()
                .absolute()
                .inset(px(0.0))
                .pointer_events(PointerEvents::None)
                .items_center()
                .justify_center()
                .child(
                    text(if has_metrics {
                        locale.tr(
                            "No reported values in this range",
                            "此范围内没有已上报数值",
                            "此範圍內沒有已回報數值",
                        )
                    } else {
                        locale.tr(
                            "Select a metric to display",
                            "请选择要展示的维度",
                            "請選擇要顯示的維度",
                        )
                    })
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    // Reactive floating tooltip overlay
    let t_labels = bucket_labels;
    let t_series = series;
    let t_values = raw_values;
    container = container.child(dynamic(move || {
        let Some((idx, cx, cy)) = hover_sig.get() else {
            return view().w(px(0.0)).h(px(0.0)).into_element();
        };
        let Some(label) = t_labels.get(idx) else {
            return view().w(px(0.0)).h(px(0.0)).into_element();
        };
        let Some(vals) = t_values.get(idx) else {
            return view().w(px(0.0)).h(px(0.0)).into_element();
        };
        if t_series.is_empty() {
            return view().w(px(0.0)).h(px(0.0)).into_element();
        }
        let rows = t_series
            .iter()
            .zip(vals.iter())
            .map(|(s, v)| TooltipRow {
                color: Some(s.color),
                label: s.label.to_string(),
                value: metric_value_text(*v, locale),
            })
            .collect();
        floating_tooltip(
            label.clone(),
            rows,
            cx,
            cy,
            width_sig.get().max(240.0),
            chart_h,
            theme,
        )
        .into_element()
    }));

    container
}

// ---------------------------------------------------------------------------
// 2. Annual 365-Day Activity Heatmap (Single GPU Canvas)
// ---------------------------------------------------------------------------

pub fn render_annual_heatmap_chart(
    annual: Option<&AgentUsageAnnualProjection>,
    metric: UsageHeatmapMetric,
    viewport_width: f32,
    hover_sig: Signal<Option<(usize, f32, f32)>>,
    width_sig: Signal<f32>,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let Some(annual) = annual else {
        return centered_message(
            locale.tr(
                "Daily heatmap is unavailable",
                "每日热力图暂不可用",
                "每日熱力圖暫不可用",
            ),
            180.0,
            theme,
        );
    };
    let entries: Arc<[crate::format::UsageHeatmapEntry]> =
        usage_heatmap_entries(annual, metric).into();
    if entries.is_empty() {
        return centered_message(
            locale.tr(
                "No reported values in this range",
                "此范围内没有已上报数值",
                "此範圍內沒有已回報數值",
            ),
            180.0,
            theme,
        );
    }

    let maximum = entries.iter().filter_map(|e| e.value).max().unwrap_or(0);
    let active_days = entries
        .iter()
        .filter(|e| e.value.is_some_and(|v| v > 0))
        .count();
    let row_count = 7usize;
    let start_row = heatmap_start_row(&entries);
    let columns = (start_row + entries.len()).div_ceil(row_count).max(1);
    let cell_h = heatmap_cell_height(viewport_width, columns);
    let label_left = 30.0_f32;
    let header_top = 18.0_f32;
    let gap = USAGE_HEATMAP_GAP;
    let canvas_h = header_top + row_count as f32 * cell_h + (row_count - 1) as f32 * gap + 4.0;
    let min_w = USAGE_HEATMAP_MIN_WIDTH;

    // Precompute month header labels once per render
    let mut month_headers: Vec<(usize, String)> = Vec::new();
    let mut prev_month = None;
    let mut last_col: Option<usize> = None;
    for col in 0..columns {
        let entry_idx = col
            .checked_mul(row_count)
            .and_then(|s| s.checked_sub(start_row));
        let month = entry_idx
            .and_then(|i| entries.get(i))
            .and_then(|e| NaiveDate::parse_from_str(&e.label, "%Y-%m-%d").ok())
            .map(|d| d.month());
        if month.is_some() && month != prev_month {
            prev_month = month;
            if last_col.is_none_or(|prev| col.saturating_sub(prev) >= 3) {
                last_col = Some(col);
                if let Some(m) = month {
                    month_headers.push((col, month_label(m, locale)));
                }
            }
        }
    }
    let month_headers: Arc<[(usize, String)]> = month_headers.into();

    let p_entries = entries.clone();
    let p_months = month_headers;
    let hm_canvas = canvas(move || {
        let total_w = width_sig.get().max(min_w);
        let matrix_w = (total_w - label_left - 2.0).max(100.0);
        let cell_w =
            ((matrix_w - gap * (columns.saturating_sub(1) as f32)) / columns as f32).max(6.0);
        let hovered_entry = hover_sig.get().map(|(i, _, _)| i);

        let mut p = Painter::new();

        // Month labels
        p = p
            .font("10px sans-serif")
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Top)
            .fill_color(theme.fg_muted);
        for (col, label) in p_months.iter() {
            let x = label_left + *col as f32 * (cell_w + gap);
            p = p.fill_text(label, x, 1.0);
        }

        // Weekday labels
        p = p
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Middle)
            .fill_color(theme.fg_muted);
        for row in 0..row_count {
            let lbl = heatmap_weekday_label(row, locale);
            if !lbl.is_empty() {
                let y = header_top + row as f32 * (cell_h + gap) + cell_h * 0.5;
                p = p.fill_text(lbl, 0.0, y);
            }
        }

        // 53x7 cells
        for col in 0..columns {
            for row in 0..row_count {
                let slot = col * row_count + row;
                let Some(entry_idx) = slot.checked_sub(start_row) else {
                    continue;
                };
                let Some(entry) = p_entries.get(entry_idx) else {
                    continue;
                };
                let level = heatmap_level(entry.value, maximum);
                let x = label_left + col as f32 * (cell_w + gap);
                let y = header_top + row as f32 * (cell_h + gap);
                let rect = bounds(point(px(x), px(y)), size(px(cell_w), px(cell_h)));

                p = p
                    .fill_color(theme.heatmap_color(level))
                    .begin_path()
                    .round_rect(rect, px(3.0))
                    .fill();

                if level.is_none() {
                    p = p
                        .stroke_color(theme.border)
                        .line_width(px(1.0))
                        .begin_path()
                        .round_rect(rect, px(3.0))
                        .stroke();
                }

                if hovered_entry == Some(entry_idx) {
                    p = p
                        .stroke_color(theme.fg)
                        .line_width(px(1.5))
                        .begin_path()
                        .round_rect(rect, px(3.0))
                        .stroke();
                }
            }
        }

        p
    })
    .w_full()
    .h(px(canvas_h));

    let entry_len = entries.len();
    let h_move = hover_sig;
    let w_move = width_sig;
    let h_leave = hover_sig;
    let w_layout = width_sig;

    let canvas_host = view()
        .relative()
        .w_full()
        .min_w(px(min_w))
        .h(px(canvas_h))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (w_layout.get_untracked() - w).abs() > 0.5 {
                w_layout.set(w);
            }
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let x = ev.position.x.0;
            let y = ev.position.y.0;
            let total_w = w_move.get_untracked().max(min_w);
            let matrix_w = (total_w - label_left - 2.0).max(100.0);
            let cell_w =
                ((matrix_w - gap * (columns.saturating_sub(1) as f32)) / columns as f32).max(6.0);
            if x >= label_left && y >= header_top {
                let col = ((x - label_left) / (cell_w + gap)).floor() as usize;
                let row = ((y - header_top) / (cell_h + gap)).floor() as usize;
                if col < columns && row < row_count {
                    let slot = col * row_count + row;
                    if let Some(idx) = slot.checked_sub(start_row)
                        && idx < entry_len
                    {
                        h_move.set(Some((idx, x, y)));
                        return;
                    }
                }
            }
            if h_move.get_untracked().is_some() {
                h_move.set(None);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if h_leave.get_untracked().is_some() {
                h_leave.set(None);
            }
        })
        .child(hm_canvas)
        .child(dynamic(move || {
            let Some((idx, cx, cy)) = hover_sig.get() else {
                return view().w(px(0.0)).h(px(0.0)).into_element();
            };
            let Some(entry) = entries.get(idx) else {
                return view().w(px(0.0)).h(px(0.0)).into_element();
            };
            let unit = match metric {
                UsageHeatmapMetric::Tokens => "Token",
                UsageHeatmapMetric::Turns => locale.tr("turns", "轮次", "輪次"),
            };
            let value_str = entry
                .value
                .map(|v| format!("{} {unit}", format_full_number(v)))
                .unwrap_or_else(|| locale.tr("Unknown", "未知", "未知").to_string());
            let level = heatmap_level(entry.value, maximum);
            floating_tooltip(
                entry.label.clone(),
                vec![TooltipRow {
                    color: Some(theme.heatmap_color(level)),
                    label: match metric {
                        UsageHeatmapMetric::Tokens => {
                            locale.tr("Tokens", "Token", "Token").to_string()
                        }
                        UsageHeatmapMetric::Turns => locale.tr("Turns", "轮次", "輪次").to_string(),
                    },
                    value: value_str,
                }],
                cx,
                cy,
                width_sig.get().max(min_w),
                canvas_h,
                theme,
            )
            .into_element()
        }));

    let summary_label = match locale {
        UsageLocale::ZhCn => format!("近一年活跃 {active_days} 天"),
        UsageLocale::ZhTw => format!("近一年活躍 {active_days} 天"),
        _ => format!("{active_days} active days in the past year"),
    };

    view()
        .flex_col()
        .w_full()
        .min_h(px(USAGE_CHART_HEIGHT))
        .justify_center()
        .gap(px(10.0))
        .child(scroll().horizontal().w_full().child(canvas_host))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(summary_label)
                        .text_size(px(10.5))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                )
                .child(render_heatmap_legend(locale, theme)),
        )
}

pub fn render_heatmap_legend(locale: UsageLocale, theme: UsageTheme) -> View {
    let mut swatches = view().flex_row().items_center().gap(px(3.0));
    for level in 0..=4 {
        swatches = swatches.child(
            view()
                .size(px(11.0))
                .rounded(px(2.5))
                .bg(theme.heatmap_color(Some(level))),
        );
    }
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(locale.tr("Less", "少", "少"))
                .text_size(px(10.0))
                .text_color(theme.fg_muted),
        )
        .child(swatches)
        .child(
            text(locale.tr("More", "多", "多"))
                .text_size(px(10.0))
                .text_color(theme.fg_muted),
        )
}

// ---------------------------------------------------------------------------
// 3. Trailing 30-Day 100%-Stacked Model Share Chart
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ModelCategoryRender {
    label: String,
    color: Hsla,
}

#[derive(Clone)]
struct ModelDayRender {
    label: String,
    axis_label: Option<String>,
    values: Vec<Option<u64>>,
    shares: Vec<f32>,
}

pub fn render_model_share_chart(
    annual: Option<&AgentUsageAnnualProjection>,
    metric: UsageModelMetric,
    hover_sig: Signal<Option<(usize, f32, f32)>>,
    highlight_cat: Signal<Option<usize>>,
    width_sig: Signal<f32>,
    locale: UsageLocale,
    theme: UsageTheme,
) -> View {
    let Some(annual) = annual else {
        return centered_message(
            locale.tr(
                "Model usage is unavailable",
                "模型用量暂不可用",
                "模型用量暫不可用",
            ),
            180.0,
            theme,
        );
    };
    let recent_days = recent_model_days(annual);
    let identities = ranked_model_identities_for_days(recent_days, locale);
    if recent_days.is_empty() || identities.is_empty() {
        return centered_message(
            locale.tr(
                "No model usage in the last 30 days",
                "最近 30 天暂无模型用量",
                "最近 30 天暫無模型用量",
            ),
            180.0,
            theme,
        );
    }

    let visible_ids: BTreeSet<String> = identities
        .iter()
        .filter(|c| !c.other)
        .map(|c| c.id.clone())
        .collect();
    let categories: Arc<[ModelCategoryRender]> = identities
        .iter()
        .enumerate()
        .map(|(i, id)| ModelCategoryRender {
            label: id.label.clone(),
            color: theme.category_color(i),
        })
        .collect::<Vec<_>>()
        .into();

    let total_days = recent_days.len();
    let days: Arc<[ModelDayRender]> = recent_days
        .iter()
        .enumerate()
        .map(|(idx, day)| {
            let values: Vec<Option<u64>> = identities
                .iter()
                .map(|cat| model_day_value(day, cat, metric, &visible_ids))
                .collect();
            let shares = normalized_shares(&values);
            ModelDayRender {
                label: day.label.clone(),
                axis_label: model_axis_tick_label(idx, total_days, &day.label),
                values,
                shares,
            }
        })
        .collect::<Vec<_>>()
        .into();

    let chart_h = USAGE_CHART_HEIGHT;
    let min_w = USAGE_MODEL_CHART_MIN_WIDTH;

    let p_days = days.clone();
    let p_cats = categories.clone();
    let model_canvas = canvas(move || {
        let w = width_sig.get().max(min_w);
        let plot_w = (w - MODEL_AXIS_LEFT - TREND_AXIS_RIGHT).max(1.0);
        let plot_h = (chart_h - TREND_AXIS_TOP - TREND_AXIS_BOTTOM).max(1.0);
        let hovered_day = hover_sig.get().map(|(i, _, _)| i);
        let focused_cat = highlight_cat.get();

        let mut p = Painter::new();

        // Percentage Y-axis ticks (100%, 50%, 0%)
        p = p
            .font("10px sans-serif")
            .text_align(CanvasTextAlign::Right)
            .text_baseline(CanvasTextBaseline::Middle);

        for &(ratio, lbl) in &[(1.0_f32, "100%"), (0.5_f32, "50%"), (0.0_f32, "0%")] {
            let y = TREND_AXIS_TOP + plot_h * (1.0 - ratio);
            p = p
                .save()
                .begin_path()
                .stroke_color(if ratio == 0.0 {
                    theme.border
                } else {
                    theme.chart_grid
                })
                .line_width(px(1.0));
            if ratio > 0.0 {
                p = p.line_dash(&[px(3.0), px(3.0)]);
            }
            p = p
                .move_to(MODEL_AXIS_LEFT, y)
                .line_to(MODEL_AXIS_LEFT + plot_w, y)
                .stroke()
                .restore()
                .fill_color(theme.fg_muted)
                .fill_text(lbl, MODEL_AXIS_LEFT - 7.0, y);
        }

        let slot_w = plot_w / total_days.max(1) as f32;
        let bar_w = (slot_w * 0.72).clamp(4.0, 26.0);
        let bar_offset = (slot_w - bar_w) * 0.5;

        // Hover column band
        if let Some(hd) = hovered_day
            && hd < total_days
        {
            let bx = MODEL_AXIS_LEFT + hd as f32 * slot_w;
            p = p
                .fill_color(with_alpha(
                    theme.primary,
                    if theme.dark { 0.10 } else { 0.08 },
                ))
                .begin_path()
                .round_rect(
                    bounds(
                        point(px(bx + 1.0), px(TREND_AXIS_TOP)),
                        size(px((slot_w - 2.0).max(2.0)), px(plot_h)),
                    ),
                    px(4.0),
                )
                .fill();
        }

        // 100%-stacked segments per day
        for (day_i, day) in p_days.iter().enumerate() {
            let mut acc = 0.0_f32;
            let bar_x = MODEL_AXIS_LEFT + day_i as f32 * slot_w + bar_offset;
            for (cat_i, cat) in p_cats.iter().enumerate() {
                let share = day.shares.get(cat_i).copied().unwrap_or(0.0);
                if share <= 0.0 {
                    continue;
                }
                let y0 = acc;
                let y1 = (acc + share).min(1.0);
                acc = y1;

                let y_top = TREND_AXIS_TOP + plot_h * (1.0 - y1);
                let y_bot = TREND_AXIS_TOP + plot_h * (1.0 - y0);
                let seg_h = (y_bot - y_top).max(1.5);

                let dimmed_by_cat = focused_cat.is_some_and(|fc| fc != cat_i);
                let dimmed_by_day = hovered_day.is_some_and(|hd| hd != day_i);
                let color = if dimmed_by_cat {
                    with_alpha(cat.color, 0.22)
                } else if dimmed_by_day {
                    with_alpha(cat.color, 0.58)
                } else {
                    cat.color
                };

                p = p
                    .fill_color(color)
                    .begin_path()
                    .round_rect(
                        bounds(point(px(bar_x), px(y_top)), size(px(bar_w), px(seg_h))),
                        px(2.0),
                    )
                    .fill();
            }

            if let Some(axis_lbl) = day.axis_label.as_deref() {
                let cx = MODEL_AXIS_LEFT + day_i as f32 * slot_w + slot_w * 0.5;
                let align = if day_i == 0 {
                    CanvasTextAlign::Left
                } else if day_i + 1 == total_days {
                    CanvasTextAlign::Right
                } else {
                    CanvasTextAlign::Center
                };
                let draw_x = if day_i == 0 {
                    MODEL_AXIS_LEFT
                } else if day_i + 1 == total_days {
                    MODEL_AXIS_LEFT + plot_w
                } else {
                    cx
                };
                p = p
                    .font("10px sans-serif")
                    .text_align(align)
                    .text_baseline(CanvasTextBaseline::Top)
                    .fill_color(theme.fg_muted)
                    .fill_text(axis_lbl, draw_x, TREND_AXIS_TOP + plot_h + 7.0);
            }
        }

        p
    })
    .w_full()
    .h(px(chart_h));

    let h_move = hover_sig;
    let w_move = width_sig;
    let h_leave = hover_sig;
    let w_layout = width_sig;
    let metric_title = model_metric_label(metric, locale);

    let t_days = days;
    let t_cats = categories.clone();

    let chart_host = view()
        .relative()
        .w_full()
        .min_w(px(min_w))
        .h(px(chart_h))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (w_layout.get_untracked() - w).abs() > 0.5 {
                w_layout.set(w);
            }
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let x = ev.position.x.0;
            let y = ev.position.y.0;
            let w = w_move.get_untracked().max(min_w);
            let plot_w = (w - MODEL_AXIS_LEFT - TREND_AXIS_RIGHT).max(1.0);
            let plot_h = (chart_h - TREND_AXIS_TOP - TREND_AXIS_BOTTOM).max(1.0);
            if x >= MODEL_AXIS_LEFT
                && x <= MODEL_AXIS_LEFT + plot_w
                && y >= TREND_AXIS_TOP
                && y <= TREND_AXIS_TOP + plot_h
            {
                let slot_w = plot_w / total_days.max(1) as f32;
                let idx = (((x - MODEL_AXIS_LEFT) / slot_w).floor() as usize)
                    .min(total_days.saturating_sub(1));
                h_move.set(Some((idx, x, y)));
            } else if h_move.get_untracked().is_some() {
                h_move.set(None);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if h_leave.get_untracked().is_some() {
                h_leave.set(None);
            }
        })
        .child(model_canvas)
        .child(dynamic(move || {
            let Some((idx, cx, cy)) = hover_sig.get() else {
                return view().w(px(0.0)).h(px(0.0)).into_element();
            };
            let Some(day) = t_days.get(idx) else {
                return view().w(px(0.0)).h(px(0.0)).into_element();
            };
            let rows = t_cats
                .iter()
                .zip(day.values.iter())
                .zip(day.shares.iter())
                .filter(|((_, val), _)| val.is_none_or(|n| n > 0))
                .map(|((cat, val), share)| TooltipRow {
                    color: Some(cat.color),
                    label: cat.label.clone(),
                    value: val.map_or_else(
                        || locale.tr("Unknown", "未知", "未知").to_string(),
                        |n| format!("{} · {:.1}%", format_full_number(n), share * 100.0),
                    ),
                })
                .collect::<Vec<_>>();
            let rows = if rows.is_empty() {
                vec![TooltipRow {
                    color: None,
                    label: locale.tr("No activity", "无活动", "無活動").to_string(),
                    value: "0".to_string(),
                }]
            } else {
                rows
            };
            floating_tooltip(
                format!("{} · {metric_title}", day.label),
                rows,
                cx,
                cy,
                width_sig.get().max(min_w),
                chart_h,
                theme,
            )
            .into_element()
        }));

    // Interactive category legend (hovering highlights that model across all 30 days)
    let mut legend = view()
        .flex_row()
        .flex_wrap()
        .w_full()
        .items_center()
        .gap(px(8.0));
    for (idx, cat) in categories.iter().enumerate() {
        let enter_sig = highlight_cat;
        let leave_sig = highlight_cat;
        let active_sig = highlight_cat;
        let color = cat.color;
        let label = cat.label.clone();

        legend = legend.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(6.0))
                .py(px(2.5))
                .rounded(px(5.0))
                .bg(move || {
                    if active_sig.get() == Some(idx) {
                        theme.surface_hover
                    } else {
                        rgba(0x00000000).into()
                    }
                })
                .opacity(move || {
                    if active_sig.get().is_some_and(|fc| fc != idx) {
                        0.45_f32
                    } else {
                        1.0_f32
                    }
                })
                .on_mouse_enter(move |_: &MouseEvent| enter_sig.set(Some(idx)))
                .on_mouse_leave(move |_: &MouseEvent| {
                    if leave_sig.get_untracked() == Some(idx) {
                        leave_sig.set(None);
                    }
                })
                .child(view().size(px(8.0)).rounded(px(2.0)).bg(color))
                .child(
                    text(label)
                        .text_size(px(11.0))
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    view()
        .flex_col()
        .w_full()
        .gap(px(10.0))
        .child(scroll().horizontal().w_full().child(chart_host))
        .child(legend)
}

// ---------------------------------------------------------------------------
// 4. Token Composition Donut Chart (Interactive Polar Hit-Testing)
// ---------------------------------------------------------------------------

pub fn render_token_composition_donut(
    slices: Arc<[DonutSlice]>,
    center_primary: String,
    center_secondary: &'static str,
    hovered_row: Signal<Option<usize>>,
    theme: UsageTheme,
) -> View {
    let chart_size = 138.0_f32;
    let center = chart_size * 0.5;
    let outer_r = 56.0_f32;
    let inner_r = 37.0_f32;
    let total: u64 = slices
        .iter()
        .map(|s| s.value)
        .fold(0_u64, u64::saturating_add);

    // Precompute start/end angles clockwise from 12 o'clock (-PI/2)
    let pad = if slices.len() > 1 { 0.035_f32 } else { 0.0 };
    let mut arcs: Vec<(DonutSlice, f32, f32)> = Vec::with_capacity(slices.len());
    if total > 0 {
        let mut angle = -FRAC_PI_2;
        for slice in slices.iter() {
            let sweep = (slice.value as f64 / total as f64) as f32 * TAU;
            let a0 = angle + pad * 0.5;
            let a1 = (angle + sweep - pad * 0.5).max(a0 + 0.01);
            arcs.push((slice.clone(), a0, a1));
            angle += sweep;
        }
    }
    let arcs: Arc<[(DonutSlice, f32, f32)]> = arcs.into();

    let p_arcs = arcs.clone();
    let donut_canvas = canvas(move || {
        let active_row = hovered_row.get();
        let mut p = Painter::new();

        if p_arcs.is_empty() {
            p = p
                .stroke_color(theme.surface_subtle)
                .line_width(px(outer_r - inner_r))
                .begin_path()
                .arc(center, center, (outer_r + inner_r) * 0.5, 0.0, TAU)
                .stroke();
            return p;
        }

        for (slice, a0, a1) in p_arcs.iter() {
            let is_hovered = active_row == Some(slice.row_index);
            let is_dimmed = active_row.is_some() && !is_hovered;
            let r_out = if is_hovered { outer_r + 3.5 } else { outer_r };
            let r_in = inner_r;
            let color = if is_dimmed {
                with_alpha(slice.color, 0.42)
            } else {
                slice.color
            };

            let x_out_start = center + r_out * a0.cos();
            let y_out_start = center + r_out * a0.sin();
            let x_in_end = center + r_in * a1.cos();
            let y_in_end = center + r_in * a1.sin();

            p = p
                .fill_color(color)
                .begin_path()
                .move_to(x_out_start, y_out_start)
                .arc(center, center, r_out, *a0, *a1)
                .line_to(x_in_end, y_in_end)
                .arc_counterclockwise(center, center, r_in, *a1, *a0)
                .close_path()
                .fill();
        }

        p
    })
    .size(px(chart_size));

    let hit_arcs = arcs.clone();
    let h_move = hovered_row;
    let h_leave = hovered_row;
    let label_arcs = arcs;

    view()
        .relative()
        .flex_shrink_0()
        .size(px(chart_size))
        .on_mouse_move(move |ev: &MouseEvent| {
            let dx = ev.position.x.0 - center;
            let dy = ev.position.y.0 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist >= inner_r - 2.0 && dist <= outer_r + 6.0 && !hit_arcs.is_empty() {
                let mut angle = dy.atan2(dx);
                if angle < -FRAC_PI_2 {
                    angle += TAU;
                }
                let found = hit_arcs
                    .iter()
                    .find(|(_, a0, a1)| angle >= *a0 && angle <= *a1)
                    .map(|(s, _, _)| s.row_index);
                if h_move.get_untracked() != found {
                    h_move.set(found);
                }
            } else if h_move.get_untracked().is_some() {
                h_move.set(None);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if h_leave.get_untracked().is_some() {
                h_leave.set(None);
            }
        })
        .child(donut_canvas)
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .pointer_events(PointerEvents::None)
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.0))
                .child(dynamic(move || {
                    let hovered = hovered_row.get().and_then(|ri| {
                        label_arcs
                            .iter()
                            .find(|(s, _, _)| s.row_index == ri)
                            .map(|(s, _, _)| s)
                    });
                    let (pri, sec) = if let Some(s) = hovered {
                        let pct = if total > 0 {
                            format!("{:.1}%", s.value as f64 / total as f64 * 100.0)
                        } else {
                            "—".to_string()
                        };
                        (pct, s.label)
                    } else {
                        (center_primary.clone(), center_secondary)
                    };
                    view()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .max_w(px(68.0))
                        .child(
                            text(pri)
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(sec)
                                .text_size(px(9.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        )
                        .into_element()
                })),
        )
}

// ---------------------------------------------------------------------------
// 5. Weekday × Hour Activity Heatmap (Single GPU Canvas)
// ---------------------------------------------------------------------------

pub fn render_weekday_hour_heatmap(
    breakdowns: &AgentUsageBreakdowns,
    hover_sig: Signal<Option<(usize, usize, f32, f32)>>,
    width_sig: Signal<f32>,
    locale: UsageLocale,
    theme: UsageTheme,
) -> Option<View> {
    let cells = &breakdowns.weekday_hours;
    if cells.is_empty() {
        return None;
    }
    let max_tokens = cells.iter().map(|c| c.total_tokens).max().unwrap_or(0);
    let max_requests = cells.iter().map(|c| c.requests).max().unwrap_or(0);
    if max_tokens == 0 && max_requests == 0 {
        return None;
    }
    let use_tokens = max_tokens > 0;
    let maximum = if use_tokens { max_tokens } else { max_requests };

    let mut grid_data = [[Option::<(u64, u64)>::None; 24]; 7];
    let mut peak: Option<(u8, u8, u64)> = None;
    for cell in cells {
        let day = (cell.weekday as usize).min(6);
        let hour = (cell.hour as usize).min(23);
        grid_data[day][hour] = Some((cell.total_tokens, cell.requests));
        let score = if use_tokens {
            cell.total_tokens
        } else {
            cell.requests
        };
        if score > 0 && peak.is_none_or(|(_, _, best)| score > best) {
            peak = Some((cell.weekday, cell.hour, score));
        }
    }
    let _ = std::marker::PhantomData::<AgentUsageWeekdayHourCell>;

    let peak_badge = peak.map(|(weekday, hour, _)| {
        let day_name = full_weekday_label(weekday as usize, locale);
        format!(
            "{}: {day_name} {:02}:00",
            locale.tr("Peak", "最忙", "最忙"),
            hour
        )
    });

    let label_left = 36.0_f32;
    let row_h = 14.0_f32;
    let gap = 3.0_f32;
    let axis_bottom = 18.0_f32;
    let canvas_h = 7.0 * row_h + 6.0 * gap + axis_bottom;

    let hm_canvas = canvas(move || {
        let w = width_sig.get().max(320.0);
        let matrix_w = (w - label_left - 2.0).max(120.0);
        let cell_w = ((matrix_w - 23.0 * gap) / 24.0).max(4.0);
        let hovered = hover_sig.get().map(|(d, h, _, _)| (d, h));

        let mut p = Painter::new();

        p = p
            .font("10.5px sans-serif")
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Middle);

        for (day_i, day_row) in grid_data.iter().enumerate() {
            let y = day_i as f32 * (row_h + gap);
            p = p.fill_color(theme.fg_muted).fill_text(
                full_weekday_label(day_i, locale),
                0.0,
                y + row_h * 0.5,
            );

            for (hour_i, cell_opt) in day_row.iter().enumerate() {
                let score = cell_opt.map(|(tok, req)| if use_tokens { tok } else { req });
                let level = heatmap_level(Some(score.unwrap_or(0)), maximum);
                let x = label_left + hour_i as f32 * (cell_w + gap);
                let rect = bounds(point(px(x), px(y)), size(px(cell_w), px(row_h)));

                p = p
                    .fill_color(theme.heatmap_color(level))
                    .begin_path()
                    .round_rect(rect, px(3.0))
                    .fill();

                if hovered == Some((day_i, hour_i)) {
                    p = p
                        .stroke_color(theme.fg)
                        .line_width(px(1.5))
                        .begin_path()
                        .round_rect(rect, px(3.0))
                        .stroke();
                }
            }
        }

        // Hour axis ticks: 00, 06, 12, 18
        let axis_y = 7.0 * row_h + 6.0 * gap + 4.0;
        p = p
            .font("10px sans-serif")
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Top)
            .fill_color(theme.fg_muted);
        for hour_i in (0..24).step_by(6) {
            let x = label_left + hour_i as f32 * (cell_w + gap);
            p = p.fill_text(&format!("{hour_i:02}"), x, axis_y);
        }

        p
    })
    .w_full()
    .h(px(canvas_h));

    let h_move = hover_sig;
    let w_move = width_sig;
    let h_leave = hover_sig;
    let w_layout = width_sig;

    let canvas_host = view()
        .relative()
        .w_full()
        .h(px(canvas_h))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (w_layout.get_untracked() - w).abs() > 0.5 {
                w_layout.set(w);
            }
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let x = ev.position.x.0;
            let y = ev.position.y.0;
            let w = w_move.get_untracked().max(320.0);
            let matrix_w = (w - label_left - 2.0).max(120.0);
            let cell_w = ((matrix_w - 23.0 * gap) / 24.0).max(4.0);
            if x >= label_left && y >= 0.0 && y < 7.0 * row_h + 6.0 * gap {
                let hour = ((x - label_left) / (cell_w + gap)).floor() as usize;
                let day = (y / (row_h + gap)).floor() as usize;
                if day < 7 && hour < 24 {
                    h_move.set(Some((day, hour, x, y)));
                    return;
                }
            }
            if h_move.get_untracked().is_some() {
                h_move.set(None);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if h_leave.get_untracked().is_some() {
                h_leave.set(None);
            }
        })
        .child(hm_canvas)
        .child(dynamic(move || {
            let Some((day_i, hour_i, cx, cy)) = hover_sig.get() else {
                return view().w(px(0.0)).h(px(0.0)).into_element();
            };
            let day_name = full_weekday_label(day_i, locale);
            let title = format!("{day_name} {:02}:00", hour_i);
            let rows = match grid_data[day_i][hour_i] {
                Some((tokens, requests)) => vec![
                    TooltipRow {
                        color: Some(theme.chart_1()),
                        label: locale.tr("Tokens", "Token", "Token").to_string(),
                        value: format_full_number(tokens),
                    },
                    TooltipRow {
                        color: Some(theme.chart_2()),
                        label: locale.tr("Turns", "轮次", "輪次").to_string(),
                        value: format_full_number(requests),
                    },
                ],
                None => vec![TooltipRow {
                    color: None,
                    label: locale.tr("Activity", "活动", "活動").to_string(),
                    value: locale.tr("No activity", "无活动", "無活動").to_string(),
                }],
            };
            floating_tooltip(
                title,
                rows,
                cx,
                cy,
                width_sig.get().max(320.0),
                canvas_h,
                theme,
            )
            .into_element()
        }));

    let mut header = view()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Activity by hour of week",
                "按时段活跃分布",
                "按時段活躍分佈",
            ))
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg),
        );
    if let Some(peak_txt) = peak_badge {
        header = header.child(
            text(peak_txt)
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted),
        );
    }

    Some(
        usage_card(theme)
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(header)
            .child(canvas_host)
            .child(
                view()
                    .flex_row()
                    .w_full()
                    .justify_end()
                    .child(render_heatmap_legend(locale, theme)),
            ),
    )
}
