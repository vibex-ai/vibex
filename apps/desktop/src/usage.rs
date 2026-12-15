use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use chrono::{Datelike as _, NaiveDate};
use gpui::{
    AnimationExt as _, AnyElement, App, Bounds, Context, Edges, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement, Pixels, Render, SharedString, Styled as _, Task,
    WeakEntity, Window, div, point, prelude::*, px, relative, size, transparent_black,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, FocusableExt as _, Icon, IconName,
    Selectable as _, Sizable as _, Size, StyledExt as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    empty::{Empty as EmptyState, EmptyDescription, EmptyHeader, EmptyMedia},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    tooltip::Tooltip,
    v_flex,
};
use vibex_backend::BackendFacade;
use vibex_core::{
    AgentId, AgentQuotaStatus, AgentSubscriptionQuota, AgentUsageAggregate,
    AgentUsageAnnualProjection, AgentUsageBreakdowns, AgentUsageDailyModelUsage,
    AgentUsageDimension, AgentUsageDimensionRow, AgentUsageFilterOption, AgentUsageMetricCoverage,
    AgentUsageMetricValue, AgentUsageRange, AgentUsageRankedEntry, AgentUsageSortDirection,
    AgentUsageSortMetric, AgentUsageStatistics, AgentUsageStatisticsRequest, AgentUsageTrendMetric,
    AgentUsageWeekdayHourCell, ProjectId, VibexSessionId,
};

use crate::{
    gpui_ext::button_with_aria_label,
    locale, motion, skeleton, theme,
    usage_charts::{
        ModelChart, ModelChartCategory, ModelChartDay, TokenCompositionSlice, TrendChart,
        TrendChartBucket, TrendChartSeries, render_token_composition_donut,
    },
    usage_hover::{
        format_balance_amount, quota_status_color, quota_status_label,
        render_compact_quota_bar_row, render_status_badge,
    },
};

const USAGE_CHART_HEIGHT: f32 = 188.0;
const USAGE_HEATMAP_CELL_MIN_HEIGHT: f32 = 12.0;
const USAGE_HEATMAP_CELL_MAX_HEIGHT: f32 = 20.0;
const USAGE_HEATMAP_GAP: f32 = 3.0;
const USAGE_HEATMAP_MIN_WIDTH: f32 = 840.0;
const USAGE_MODEL_CHART_MIN_WIDTH: f32 = 520.0;
const USAGE_MODEL_WINDOW_DAYS: usize = 30;
const USAGE_SESSION_FILTER_MENU_WIDTH: f32 = 420.0;
const USAGE_SESSION_FILTER_LABEL_MAX_WIDTH_UNITS: usize = 48;
/// One toolbar control: the range shell's segment plus its inset on both edges.
const USAGE_TOOLBAR_CONTROL_HEIGHT: f32 = USAGE_RANGE_SEGMENT_HEIGHT + USAGE_RANGE_INSET * 2.0;
/// One summary tile: `py_3` + a 20px label row + `gap_2` + the `text_xl` value
/// line at `relative(1.2)` + `py_3`. The loading placeholder uses the same
/// figure so the grid does not resize when the numbers land.
const USAGE_SUMMARY_TILE_HEIGHT: f32 = 76.0;
/// Tiles `render_summary` builds. The placeholder grid must stay on the same
/// row count or the page reflows when the statistics arrive.
const USAGE_SUMMARY_METRIC_COUNT: usize = 6;
/// Rows the placeholder stands in for in the dimension table. The real count is
/// only known once the statistics arrive, so the placeholder shows a typical
/// breakdown instead of guessing it.
const USAGE_LOADING_TABLE_ROWS: usize = 5;
const USAGE_MODEL_LIMIT: usize = 10;
const USAGE_OTHER_MODEL_ID: &str = "__vibex_other_models__";
const USAGE_AGENT_DEFAULT_MODEL_ID: &str = "__vibex_agent_default_model__";

/// The time ranges the toolbar offers, in the order the slider lays them out.
/// The segment list and the thumb's slots both read this one order, so the pill
/// always lands on the segment it belongs to.
const USAGE_RANGES: [AgentUsageRange; 4] = [
    AgentUsageRange::Today,
    AgentUsageRange::Last7Days,
    AgentUsageRange::Last30Days,
    AgentUsageRange::AllTime,
];

/// The shell's padding, the inset that keeps the thumb clear of the segment it
/// sits on, and the amount by which the thumb's radius steps down from the
/// shell's so the two curves stay concentric.
const USAGE_RANGE_INSET: f32 = 2.0;

/// Height of one segment. The shell adds [`USAGE_RANGE_INSET`] on both edges,
/// which lands the slider on the height of the toolbar's outline controls
/// beside it.
const USAGE_RANGE_SEGMENT_HEIGHT: f32 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageFilterKind {
    Agent,
    Project,
    ModelSource,
    Model,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageContentState {
    Loading,
    Empty,
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageTrendView {
    Bars,
    Heatmap,
    Models,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageModelMetric {
    Requests,
    TotalTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageHeatmapMetric {
    Tokens,
    Turns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageRankedTab {
    Models,
    Agents,
    Projects,
    Sessions,
}

#[derive(Debug, Clone, Copy)]
struct UsageTrendSeries {
    metric: AgentUsageTrendMetric,
    label: &'static str,
    color: Hsla,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UsageHeatmapEntry {
    label: String,
    value: Option<u64>,
}

pub struct UsageView {
    backend: Option<BackendFacade>,
    request: AgentUsageStatisticsRequest,
    statistics: Option<AgentUsageStatistics>,
    loading: bool,
    stale: bool,
    error: Option<(String, String)>,
    trend_view: UsageTrendView,
    enabled_trend_metrics: Vec<AgentUsageTrendMetric>,
    model_metric: UsageModelMetric,
    heatmap_metric: UsageHeatmapMetric,
    ranked_tab: UsageRankedTab,
    subscription_quotas: Vec<AgentSubscriptionQuota>,
    quotas_loading: bool,
    quotas_loaded: bool,
    quotas_error: Option<String>,
    quotas_show_all: bool,
    quota_generation: u64,
    quota_task: Option<Task<()>>,
    /// Segment the range slider's thumb travels from on the next paint: the
    /// range that was selected before the latest switch. Registered when the
    /// range changes so a switch reads as one move instead of a jump.
    range_thumb_from: usize,
    show_subscription_quotas: bool,
    table: Option<Entity<TableState<UsageTableDelegate>>>,
    generation: u64,
    refresh_task: Option<Task<()>>,
}

impl Default for UsageView {
    fn default() -> Self {
        Self::new()
    }
}

impl UsageView {
    pub fn new() -> Self {
        let request = AgentUsageStatisticsRequest::default();
        Self {
            backend: None,
            range_thumb_from: usage_range_index(request.range),
            show_subscription_quotas: false,
            request,
            statistics: None,
            loading: false,
            stale: false,
            error: None,
            trend_view: UsageTrendView::Bars,
            enabled_trend_metrics: vec![
                AgentUsageTrendMetric::InputTokens,
                AgentUsageTrendMetric::OutputTokens,
                AgentUsageTrendMetric::CachedTokens,
            ],
            model_metric: UsageModelMetric::TotalTokens,
            heatmap_metric: UsageHeatmapMetric::Tokens,
            ranked_tab: UsageRankedTab::Models,
            subscription_quotas: Vec::new(),
            quotas_loading: false,
            quotas_loaded: false,
            quotas_error: None,
            quotas_show_all: false,
            quota_generation: 0,
            quota_task: None,
            table: None,
            generation: 0,
            refresh_task: None,
        }
    }

    pub fn set_backend(&mut self, backend: BackendFacade, cx: &mut Context<Self>) {
        self.backend = Some(backend);
        self.subscription_quotas.clear();
        self.quotas_loaded = false;
        self.quotas_error = None;
        self.refresh(cx);
        self.refresh_quotas(false, cx);
    }

    pub fn clear_backend(&mut self, cx: &mut Context<Self>) {
        self.backend = None;
        self.statistics = None;
        self.loading = false;
        self.stale = false;
        self.error = None;
        self.subscription_quotas.clear();
        self.quotas_loading = false;
        self.quotas_loaded = false;
        self.quotas_error = None;
        self.quota_generation = self.quota_generation.saturating_add(1);
        self.quota_task = None;
        self.generation = self.generation.saturating_add(1);
        self.refresh_task = None;
        cx.notify();
    }

    pub fn activate(&mut self, session_filter: Option<VibexSessionId>, cx: &mut Context<Self>) {
        let next_sessions = session_filter.into_iter().collect::<Vec<_>>();
        let filter_changed = self.request.session_ids != next_sessions;
        if filter_changed {
            self.request.session_ids = next_sessions;
        }
        if filter_changed || self.statistics.is_none() || self.stale {
            self.refresh(cx);
        } else {
            cx.notify();
        }
        if !self.quotas_loaded && !self.quotas_loading {
            self.refresh_quotas(false, cx);
        }
    }

    pub fn invalidate(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.stale = true;
        if visible {
            self.refresh(cx);
        } else {
            cx.notify();
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn refresh_quotas(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.quota_generation = self.quota_generation.saturating_add(1);
        let generation = self.quota_generation;
        self.quotas_loading = true;
        self.quotas_error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .list_agent_subscription_quotas(force_refresh)
                .await
        });
        self.quota_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.quota_generation != generation {
                    return;
                }
                this.quotas_loading = false;
                match outcome {
                    Ok(Ok(list)) => {
                        this.subscription_quotas = list.items;
                        this.quotas_loaded = true;
                        this.quotas_error = None;
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            error_message = %error.message,
                            "failed to fetch agent subscription quotas"
                        );
                        this.quotas_error = Some(locale::localize_error_message(&format!(
                            "{}: {}",
                            error.code, error.message
                        )));
                    }
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error = %error,
                            "subscription quota refresh task failed"
                        );
                        this.quotas_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // The caller has usually written the request or the loading flag by now,
        // and a retained tree only sees a write it was told about. Notify before
        // the backend check so a state-only refresh still draws.
        cx.notify();
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.loading = true;
        self.stale = self.statistics.is_some();
        self.error = None;
        let request = self.request.clone();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().usage_statistics(request).await
        });
        self.refresh_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match outcome {
                    Ok(Ok(statistics)) => {
                        this.statistics = Some(statistics);
                        this.stale = false;
                        this.error = None;
                    }
                    Ok(Err(error)) => {
                        this.error = Some((error.code, error.message));
                        this.stale = this.statistics.is_some();
                    }
                    Err(error) => {
                        this.error = Some((
                            "agent_usage_refresh_task_failed".to_string(),
                            error.to_string(),
                        ));
                        this.stale = this.statistics.is_some();
                    }
                }
                this.sync_table_delegate(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn choose_range(&mut self, range: AgentUsageRange, cx: &mut Context<Self>) {
        if self.request.range != range {
            // The slider's thumb starts its travel where the old selection sat.
            self.range_thumb_from = usage_range_index(self.request.range);
            self.request.range = range;
            self.refresh(cx);
        }
    }

    fn choose_dimension(&mut self, dimension: AgentUsageDimension, cx: &mut Context<Self>) {
        if self.request.dimension != dimension {
            self.request.dimension = dimension;
            // The leading table column is named after the dimension, so the
            // stored column groups must re-derive before the next paint.
            self.sync_table_delegate(cx);
            self.refresh(cx);
        }
    }

    fn choose_trend_view(&mut self, view: UsageTrendView, cx: &mut Context<Self>) {
        if self.trend_view != view {
            self.trend_view = view;
            cx.notify();
        }
    }

    fn toggle_trend_metric(&mut self, metric: AgentUsageTrendMetric, cx: &mut Context<Self>) {
        if metric == AgentUsageTrendMetric::TotalTokens {
            if self.enabled_trend_metrics.contains(&metric) {
                self.enabled_trend_metrics.clear();
            } else {
                self.enabled_trend_metrics.clear();
                self.enabled_trend_metrics.push(metric);
            }
        } else {
            self.enabled_trend_metrics
                .retain(|current| *current != AgentUsageTrendMetric::TotalTokens);
            toggle_typed(&mut self.enabled_trend_metrics, metric);
        }
        cx.notify();
    }

    fn choose_model_metric(&mut self, metric: UsageModelMetric, cx: &mut Context<Self>) {
        if self.model_metric != metric {
            self.model_metric = metric;
            cx.notify();
        }
    }

    fn choose_heatmap_metric(&mut self, metric: UsageHeatmapMetric, cx: &mut Context<Self>) {
        if self.heatmap_metric != metric {
            self.heatmap_metric = metric;
            cx.notify();
        }
    }

    fn choose_ranked_tab(&mut self, tab: UsageRankedTab, cx: &mut Context<Self>) {
        if self.ranked_tab != tab {
            self.ranked_tab = tab;
            cx.notify();
        }
    }

    fn set_quotas_show_all(&mut self, show_all: bool, cx: &mut Context<Self>) {
        if self.quotas_show_all != show_all {
            self.quotas_show_all = show_all;
            cx.notify();
        }
    }

    fn apply_table_sort(
        &mut self,
        metric: AgentUsageSortMetric,
        direction: AgentUsageSortDirection,
        cx: &mut Context<Self>,
    ) {
        if self.request.sort_metric != metric || self.request.sort_direction != direction {
            self.request.sort_metric = metric;
            self.request.sort_direction = direction;
            self.refresh(cx);
        }
    }

    fn clear_filter(&mut self, kind: UsageFilterKind, cx: &mut Context<Self>) {
        match kind {
            UsageFilterKind::Agent => self.request.agent_ids.clear(),
            UsageFilterKind::Project => self.request.project_ids.clear(),
            UsageFilterKind::ModelSource => self.request.auth_source_ids.clear(),
            UsageFilterKind::Model => self.request.model_ids.clear(),
            UsageFilterKind::Session => self.request.session_ids.clear(),
        }
        self.refresh(cx);
    }

    fn toggle_filter(&mut self, kind: UsageFilterKind, id: String, cx: &mut Context<Self>) {
        match kind {
            UsageFilterKind::Agent => {
                if let Ok(id) = AgentId::parse(id) {
                    toggle_typed(&mut self.request.agent_ids, id);
                }
            }
            UsageFilterKind::Project => {
                if let Ok(id) = ProjectId::parse(id) {
                    toggle_typed(&mut self.request.project_ids, id);
                }
            }
            UsageFilterKind::ModelSource => toggle_typed(&mut self.request.auth_source_ids, id),
            UsageFilterKind::Model => toggle_typed(&mut self.request.model_ids, id),
            UsageFilterKind::Session => {
                if let Ok(id) = VibexSessionId::parse(id) {
                    toggle_typed(&mut self.request.session_ids, id);
                }
            }
        }
        self.refresh(cx);
    }

    fn render_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let range_control = self.render_range_slider(window, cx);

        let options = self
            .statistics
            .as_ref()
            .map(|statistics| statistics.filter_options.clone())
            .unwrap_or_default();
        // Scope first, cross-filters second: the range control owns the leading
        // edge and the filters trail the row as one group, so the toolbar reads
        // as two decisions instead of six peer buttons. Both groups wrap, and a
        // wrapped group starts at the leading edge rather than overlapping.
        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(range_control)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        self.render_filter_button(
                            UsageFilterKind::Agent,
                            locale::text("Agent", "Agent", "Agent"),
                            options.agents,
                            self.request
                                .agent_ids
                                .iter()
                                .map(|id| id.as_str().to_string())
                                .collect(),
                            cx,
                        ),
                    )
                    .child(self.render_filter_button(
                        UsageFilterKind::ModelSource,
                        locale::text("Model source", "模型来源", "模型來源"),
                        options.auth_sources,
                        self.request.auth_source_ids.clone(),
                        cx,
                    ))
                    .child(self.render_filter_button(
                        UsageFilterKind::Model,
                        locale::text("Model", "模型", "模型"),
                        options.models,
                        self.request.model_ids.clone(),
                        cx,
                    ))
                    .child(
                        self.render_filter_button(
                            UsageFilterKind::Project,
                            locale::text("Project", "项目", "專案"),
                            options.projects,
                            self.request
                                .project_ids
                                .iter()
                                .map(|id| id.as_str().to_string())
                                .collect(),
                            cx,
                        ),
                    )
                    .child(
                        self.render_filter_button(
                            UsageFilterKind::Session,
                            locale::text("Session", "会话", "工作階段"),
                            options.sessions,
                            self.request
                                .session_ids
                                .iter()
                                .map(|id| id.as_str().to_string())
                                .collect(),
                            cx,
                        ),
                    )
                    .child(button_with_aria_label(
                        Button::new("usage-toolbar-refresh")
                            .small()
                            .secondary()
                            .compact()
                            .icon(crate::theme::refresh_icon())
                            .disabled(self.loading && self.quotas_loading)
                            .tooltip(locale::text(
                                "Refresh usage and quotas",
                                "刷新用量与订阅额度",
                                "重新整理用量與訂閱額度",
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh(cx);
                                this.refresh_quotas(true, cx);
                            })),
                        locale::text(
                            "Refresh usage and quotas",
                            "刷新用量与订阅额度",
                            "重新整理用量與訂閱額度",
                        ),
                    )),
            )
            .into_any_element()
    }

    /// The time-range slider: one shell, one thumb that travels between the
    /// four range segments.
    ///
    /// The ranges are a single choice, so only the selected one carries a fill.
    /// The segments stay real [`Button`]s — focus, keyboard activation, and the
    /// announced selected and pressed states remain the component's — and take
    /// the width their label needs, so a locale that spells "30 days" wider
    /// gets a wider segment instead of a clipped one. The thumb is paint behind
    /// them: it reads where the segments landed and travels to the newly
    /// selected one over the app's movement spec. Shell and pill carry the
    /// segmented-bar treatment the settings and management pages use — a filled
    /// track with a raised page-coloured pill and no outlines — so the three
    /// read as one control family.
    fn render_range_slider(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.request.range;
        let selected_index = usage_range_index(selected);
        let thumb_from = self.range_thumb_from;
        // Segment boxes are measured during prepaint, so the thumb can only be
        // placed on the frame after the first layout. Bumping this state is
        // what asks the window for that frame; until it arrives the selected
        // segment keeps the component's own fill so the choice stays visible.
        let slots = window
            .use_keyed_state("usage-range-slots", cx, |_, _| {
                Rc::new(RefCell::new(UsageRangeSlots::default()))
            })
            .read(cx)
            .clone();
        let measured = window.use_keyed_state("usage-range-measured", cx, |_, _| false);
        let thumb_boxes = slots.borrow().thumb(thumb_from, selected_index);
        if thumb_boxes.is_none() && !*measured.read(cx) {
            measured.update(cx, |value, _| *value = true);
        }
        // The pill steps its radius down from the shell's, so the two curves
        // stay concentric at the inset the shell pads by.
        let thumb_radius = (cx.theme().radius - px(USAGE_RANGE_INSET)).max(px(0.0));
        let foreground = cx.theme().foreground;
        let muted_foreground = cx.theme().muted_foreground;
        // Every switch gets its own animation element: a new id starts the
        // travel from the segment the range came from rather than resuming a
        // finished slide, and the element the switch replaced drops its state.
        let thumb_id =
            SharedString::from(format!("usage-range-thumb-{thumb_from}-{selected_index}"));
        let thumb = thumb_boxes.map(|(from, to)| {
            let travel = move |progress: f32| {
                (
                    motion::lerp(f32::from(from.origin.x), f32::from(to.origin.x), progress),
                    motion::lerp(
                        f32::from(from.size.width),
                        f32::from(to.size.width),
                        progress,
                    ),
                )
            };
            div()
                .debug_selector(|| "usage-range-thumb".to_string())
                .absolute()
                .top_0()
                .bottom_0()
                .with_animation(
                    thumb_id,
                    motion::SEGMENT_SLIDE.animation(),
                    move |thumb, progress| {
                        let (left, width) = travel(progress);
                        thumb.left(px(left)).w(px(width))
                    },
                )
                .child(
                    div()
                        .size_full()
                        .rounded(thumb_radius)
                        // The segmented bar's active pill: the page surface
                        // raised out of the track, so the range control matches
                        // the settings and management segmented controls.
                        .bg(cx.theme().background)
                        .shadow_xs(),
                )
                .into_any_element()
        });
        let thumb_ready = thumb.is_some();
        let segments = h_flex().children(USAGE_RANGES.iter().enumerate().map(|(index, range)| {
            let is_selected = *range == selected;
            let segment_slots = slots.clone();
            // A measuring wrapper, because it is the segment's own box the
            // thumb has to land on.
            div()
                .flex_shrink_0()
                .debug_selector(move || format!("usage-range-segment-{index}"))
                .on_prepaint(move |bounds, _, _| {
                    segment_slots.borrow_mut().set_segment(index, bounds);
                })
                .child(
                    Button::new(SharedString::from(format!("usage-range-{range:?}")))
                        // A segment is a cell of the track, not an outlined
                        // control: the travelling pill marks the choice, so the
                        // button keeps no border of its own.
                        .ghost()
                        .accessibility_label(usage_range_label(*range))
                        // The label is a plain nowrap child rather than the
                        // button's own label slot: it must never ellipsize,
                        // because the segment is sized from it.
                        .child(
                            div()
                                .debug_selector(move || format!("usage-range-label-{index}"))
                                .whitespace_nowrap()
                                .child(usage_range_label(*range)),
                        )
                        .selected(is_selected)
                        .toggled(is_selected)
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_range(*range, cx)))
                        .h(px(USAGE_RANGE_SEGMENT_HEIGHT))
                        .rounded(thumb_radius)
                        // The thumb owns the selected fill once it is placed; a
                        // button background would double it.
                        .when(thumb_ready || !is_selected, |button| {
                            button.bg(transparent_black())
                        })
                        .text_color(if is_selected {
                            foreground
                        } else {
                            muted_foreground
                        }),
                )
        }));
        div()
            .debug_selector(|| "usage-range-slider".to_string())
            .rounded(cx.theme().radius)
            // The shell: a filled track with no outline, matching the
            // segmented bars. The pill is the only raised surface in it.
            .bg(cx.theme().secondary)
            .p(px(USAGE_RANGE_INSET))
            .child(
                h_flex()
                    .relative()
                    .on_prepaint({
                        let slots = slots.clone();
                        move |bounds, _, _| slots.borrow_mut().set_track(bounds)
                    })
                    .children(thumb)
                    .child(segments),
            )
            .into_any_element()
    }

    fn render_filter_button(
        &self,
        kind: UsageFilterKind,
        label: &'static str,
        options: Vec<AgentUsageFilterOption>,
        selected: Vec<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_count = selected.len();
        // The trigger names the applied value, so an active filter is readable
        // without opening its menu; the dimension name moves into the
        // accessibility label once a value replaces it on the button.
        let trigger_label =
            usage_filter_trigger_label(label, options.as_slice(), selected.as_slice());
        let accessibility_label = if selected_count == 0 {
            trigger_label.clone()
        } else {
            format!("{label}: {trigger_label}")
        };
        let all_label = match locale::current_locale() {
            locale::ResolvedLocale::En => format!("All {label}"),
            locale::ResolvedLocale::ZhCn => format!("全部{label}"),
            locale::ResolvedLocale::ZhTw => format!("全部{label}"),
            _ => format!("All {label}"),
        };
        let entity = cx.weak_entity();
        Button::new(SharedString::from(format!("usage-filter-{kind:?}")))
            .small()
            .secondary()
            .selected(selected_count > 0)
            .debug_selector(move || format!("usage-filter-{kind:?}"))
            // The trigger is a labeled menu, so it takes the component's own
            // icon slot and caret instead of ad-hoc children: both scale with
            // the control size and follow its hover, pressed, and selected
            // states.
            .icon(usage_filter_icon(kind).opacity(0.72))
            .dropdown_caret(true)
            // The visible content is the applied value, so the announced name
            // states the dimension it filters.
            .accessibility_label(accessibility_label)
            .child(
                div()
                    .min_w_0()
                    .max_w(px(150.0))
                    .truncate()
                    .child(trigger_label),
            )
            .disabled(options.is_empty() && selected.is_empty())
            .dropdown_menu(move |menu, _, _| {
                let clear_entity = entity.clone();
                let mut menu = menu
                    .when(kind == UsageFilterKind::Session, |menu| {
                        menu.min_w(px(USAGE_SESSION_FILTER_MENU_WIDTH))
                            .max_w(px(USAGE_SESSION_FILTER_MENU_WIDTH))
                    })
                    .item(
                        PopupMenuItem::new(all_label.clone())
                            .checked(selected.is_empty())
                            .on_click(move |_, _, cx| {
                                let _ =
                                    clear_entity.update(cx, |this, cx| this.clear_filter(kind, cx));
                            }),
                    );
                for option in options.iter().cloned() {
                    let checked = selected.contains(&option.id);
                    let id = option.id;
                    let option_entity = entity.clone();
                    let item_element_id =
                        SharedString::from(format!("usage-filter-{kind:?}-option-{id}"));
                    let label = option.label;
                    let item = if kind == UsageFilterKind::Session {
                        let display_label = bounded_usage_session_filter_label(&label);
                        let tooltip_label = label.clone();
                        PopupMenuItem::element(move |_, _| {
                            let tooltip_label = tooltip_label.clone();
                            div()
                                .id(item_element_id.clone())
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .aria_label(label.clone())
                                .child(display_label.clone())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tooltip_label.clone()).build(window, cx)
                                })
                        })
                    } else {
                        PopupMenuItem::new(label)
                    };
                    let item = item.checked(checked).on_click(move |_, _, cx| {
                        let id = id.clone();
                        let _ =
                            option_entity.update(cx, |this, cx| this.toggle_filter(kind, id, cx));
                    });
                    menu = menu.item(item);
                }
                menu
            })
            .into_any_element()
    }

    fn render_summary(
        &self,
        aggregate: &AgentUsageAggregate,
        trend_buckets: &[vibex_core::AgentUsageTrendBucket],
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let columns = summary_columns(viewport_width);
        let is_dark = cx.theme().is_dark();
        let period_delta = compute_period_trend_delta(trend_buckets);
        // Turns and API requests differ by two orders of magnitude on agentic
        // adapters, so the tile names whichever it shows. A per-request sum
        // covering only the turns of the adapters that report one would
        // understate the work behind the rest, so the turn count stands in for
        // it until every turn in the selection reported API requests.
        let (request_label, request_value, request_subtext) =
            if aggregate.api_requests_are_complete() {
                (
                    locale::text("API requests", "API 请求数", "API 請求數"),
                    aggregate.api_requests.unwrap_or(aggregate.requests),
                    format!(
                        "{} {}",
                        format_compact_number(aggregate.requests),
                        locale::text("turns", "轮次", "輪次")
                    ),
                )
            } else {
                let sub = if aggregate.api_requests_reported_turns > 0 {
                    format!(
                        "{} {}",
                        format_compact_number(aggregate.api_requests.unwrap_or(0)),
                        locale::text("reported reqs", "已报请求", "已報請求")
                    )
                } else {
                    format!(
                        "{}/{} {}",
                        aggregate.coverage.complete_requests,
                        aggregate.coverage.total_requests,
                        locale::text("complete", "完整统计", "完整統計")
                    )
                };
                (
                    locale::text("Turns", "对话轮次", "對話輪次"),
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
                    locale::text("of total", "占比", "佔比")
                )
            })
            .unwrap_or_else(|| metric_coverage_label(aggregate.input_tokens.coverage).to_string());
        let output_share = aggregate
            .output_tokens
            .value
            .filter(|_| total_val > 0)
            .map(|v| {
                format!(
                    "{:.1}% {}",
                    v as f64 / total_val as f64 * 100.0,
                    locale::text("of total", "占比", "佔比")
                )
            })
            .unwrap_or_else(|| metric_coverage_label(aggregate.output_tokens.coverage).to_string());
        let cached_subtext = if aggregate.cached_write_tokens.value.unwrap_or(0) > 0 {
            format!(
                "+{} {}",
                format_compact_number(aggregate.cached_write_tokens.value.unwrap_or(0)),
                locale::text("write", "写入", "寫入")
            )
        } else {
            metric_coverage_label(aggregate.cached_tokens.coverage).to_string()
        };
        let cache_hit_subtext = if aggregate.cache_hit_rate.denominator_tokens > 0 {
            format!(
                "{} / {}",
                format_compact_number(aggregate.cache_hit_rate.cached_read_tokens),
                format_compact_number(aggregate.cache_hit_rate.denominator_tokens)
            )
        } else {
            metric_coverage_label(aggregate.cache_hit_rate.coverage).to_string()
        };
        let total_subtext = if aggregate.thought_tokens.value.unwrap_or(0) > 0 {
            format!(
                "{} {}",
                format_compact_number(aggregate.thought_tokens.value.unwrap_or(0)),
                locale::text("thought", "思考", "思考")
            )
        } else {
            metric_coverage_label(aggregate.total_tokens.coverage).to_string()
        };

        div()
            .grid()
            .grid_cols(columns)
            .w_full()
            .gap_3()
            .children([
                summary_metric_value(
                    "total",
                    locale::text("Total tokens", "总 Token", "總 Token"),
                    theme::semantic_color("chart-1", is_dark),
                    &aggregate.total_tokens,
                    total_subtext,
                    period_delta,
                    true,
                    cx,
                ),
                summary_metric(
                    "requests",
                    request_label,
                    theme::semantic_color("chart-2", is_dark),
                    format_compact_number(request_value),
                    request_subtext,
                    Some(format!(
                        "{request_label}: {}",
                        format_full_number(request_value)
                    )),
                    false,
                    None,
                    false,
                    cx,
                ),
                summary_metric_value(
                    "input",
                    locale::text("Input", "输入", "輸入"),
                    theme::semantic_color("chart-3", is_dark),
                    &aggregate.input_tokens,
                    input_share,
                    None,
                    false,
                    cx,
                ),
                summary_metric_value(
                    "output",
                    locale::text("Output", "输出", "輸出"),
                    theme::semantic_color("chart-4", is_dark),
                    &aggregate.output_tokens,
                    output_share,
                    None,
                    false,
                    cx,
                ),
                summary_metric_value(
                    "cached",
                    locale::text("Cached read", "缓存读取", "快取讀取"),
                    theme::semantic_color("chart-5", is_dark),
                    &aggregate.cached_tokens,
                    cached_subtext,
                    None,
                    false,
                    cx,
                ),
                summary_metric(
                    "cache-hit",
                    locale::text("Cache hit rate", "缓存命中率", "快取命中率"),
                    cx.theme().success,
                    format_basis_points(aggregate.cache_hit_rate.basis_points),
                    cache_hit_subtext,
                    aggregate.cache_hit_rate.basis_points.map(|bp| {
                        format!(
                            "{}: {} ({}/{})",
                            locale::text("Cache hit rate", "缓存命中率", "快取命中率"),
                            format_basis_points(Some(bp)),
                            format_full_number(aggregate.cache_hit_rate.cached_read_tokens),
                            format_full_number(aggregate.cache_hit_rate.denominator_tokens),
                        )
                    }),
                    aggregate.cache_hit_rate.basis_points.is_none(),
                    None,
                    true,
                    cx,
                ),
            ])
            .into_any_element()
    }

    fn render_trend(
        &mut self,
        statistics: &AgentUsageStatistics,
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let trend_view = self.trend_view;
        let chart = match trend_view {
            UsageTrendView::Bars => {
                render_stacked_trend(statistics, self.enabled_trend_metrics.as_slice(), cx)
            }
            UsageTrendView::Heatmap => render_usage_heatmap(
                statistics.annual.as_ref(),
                self.heatmap_metric,
                viewport_width,
                cx,
            ),
            UsageTrendView::Models => {
                render_model_usage(statistics.annual.as_ref(), self.model_metric, cx)
            }
        };
        let trailing_control = match trend_view {
            UsageTrendView::Bars => Some(self.render_trend_legend(cx)),
            UsageTrendView::Models => Some(self.render_model_metric_control(cx)),
            UsageTrendView::Heatmap => Some(self.render_heatmap_metric_control(cx)),
        };
        let section_title = match trend_view {
            UsageTrendView::Bars => locale::text("Usage trend", "用量趋势", "用量趨勢"),
            UsageTrendView::Heatmap => locale::text(
                "Annual activity heatmap",
                "年度用量热力图",
                "年度用量熱力圖",
            ),
            UsageTrendView::Models => locale::text(
                "Daily model share (30d)",
                "每日模型占比（近 30 天）",
                "每日模型佔比（近 30 天）",
            ),
        };
        usage_card(cx)
            .gap_3()
            .px_4()
            .py_3p5()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2p5()
                            .child(div().text_sm().font_semibold().child(section_title))
                            .child(
                                ButtonGroup::new("usage-trend-view-toggle")
                                    .small()
                                    .secondary()
                                    .child(
                                        usage_outline_option(
                                            "usage-trend-view-bars",
                                            trend_view == UsageTrendView::Bars,
                                            cx,
                                        )
                                        .icon(IconName::ChartPie)
                                        .label(locale::text("Trend", "趋势", "趨勢")),
                                    )
                                    .child(
                                        usage_outline_option(
                                            "usage-trend-view-heatmap",
                                            trend_view == UsageTrendView::Heatmap,
                                            cx,
                                        )
                                        .icon(IconName::LayoutDashboard)
                                        .label(locale::text("Heatmap", "热力图", "熱力圖")),
                                    )
                                    .child(
                                        usage_outline_option(
                                            "usage-trend-view-models",
                                            trend_view == UsageTrendView::Models,
                                            cx,
                                        )
                                        .icon(IconName::ChartPie)
                                        .label(locale::text("Models", "模型占比", "模型佔比")),
                                    )
                                    .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                                        if selected.contains(&0) {
                                            this.choose_trend_view(UsageTrendView::Bars, cx);
                                        } else if selected.contains(&1) {
                                            this.choose_trend_view(UsageTrendView::Heatmap, cx);
                                        } else if selected.contains(&2) {
                                            this.choose_trend_view(UsageTrendView::Models, cx);
                                        }
                                    })),
                            ),
                    )
                    .children(trailing_control),
            )
            .child(chart)
            .into_any_element()
    }

    fn render_trend_legend(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut legend = h_flex().flex_wrap().items_center().justify_end().gap_1();
        for series in usage_trend_series(cx) {
            let active = self.enabled_trend_metrics.contains(&series.metric);
            let metric = series.metric;
            let label = series.label;
            let button = Button::new(SharedString::from(format!(
                "usage-trend-series-{:?}",
                series.metric
            )))
            .xsmall()
            .ghost()
            .compact()
            .selected(active)
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(7.0)).rounded_full().bg(series.color))
                    .child(label),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_trend_metric(metric, cx)));
            legend = legend.child(button_with_aria_label(button, label));
        }
        legend.into_any_element()
    }

    fn render_model_metric_control(&mut self, cx: &mut Context<Self>) -> AnyElement {
        ButtonGroup::new("usage-model-metric")
            .small()
            .secondary()
            .child(
                usage_outline_option(
                    "usage-model-metric-requests",
                    self.model_metric == UsageModelMetric::Requests,
                    cx,
                )
                .label(locale::text("Turns", "对话轮次", "對話輪次")),
            )
            .child(
                usage_outline_option(
                    "usage-model-metric-tokens",
                    self.model_metric == UsageModelMetric::TotalTokens,
                    cx,
                )
                .label(locale::text("Total tokens", "总 Token", "總 Token")),
            )
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if selected.contains(&0) {
                    this.choose_model_metric(UsageModelMetric::Requests, cx);
                } else if selected.contains(&1) {
                    this.choose_model_metric(UsageModelMetric::TotalTokens, cx);
                }
            }))
            .into_any_element()
    }

    fn render_heatmap_metric_control(&mut self, cx: &mut Context<Self>) -> AnyElement {
        ButtonGroup::new("usage-heatmap-metric")
            .small()
            .secondary()
            .child(
                usage_outline_option(
                    "usage-heatmap-metric-tokens",
                    self.heatmap_metric == UsageHeatmapMetric::Tokens,
                    cx,
                )
                .label(locale::text("Tokens", "Token", "Token")),
            )
            .child(
                usage_outline_option(
                    "usage-heatmap-metric-turns",
                    self.heatmap_metric == UsageHeatmapMetric::Turns,
                    cx,
                )
                .label(locale::text("Turns", "轮次", "輪次")),
            )
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if selected.contains(&0) {
                    this.choose_heatmap_metric(UsageHeatmapMetric::Tokens, cx);
                } else if selected.contains(&1) {
                    this.choose_heatmap_metric(UsageHeatmapMetric::Turns, cx);
                }
            }))
            .into_any_element()
    }

    fn render_subscription_quotas(
        &self,
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.backend.is_none() && self.subscription_quotas.is_empty() {
            return None;
        }
        let current_locale = locale::current_locale();
        let active_count = self
            .subscription_quotas
            .iter()
            .filter(|q| quota_is_active(q))
            .count();
        let total_count = self.subscription_quotas.len();
        let visible_quotas = sorted_visible_quotas(&self.subscription_quotas, self.quotas_show_all);
        let columns = quota_grid_columns(viewport_width);

        let active_pill_label = match current_locale {
            locale::ResolvedLocale::ZhCn => format!("{active_count} 个已接入"),
            locale::ResolvedLocale::ZhTw => format!("{active_count} 個已接入"),
            _ => format!("{active_count} active"),
        };
        let all_label = match current_locale {
            locale::ResolvedLocale::ZhCn => format!("全部 ({total_count})"),
            locale::ResolvedLocale::ZhTw => format!("全部 ({total_count})"),
            _ => format!("All ({total_count})"),
        };

        let expanded = self.show_subscription_quotas;
        let toggle_label = if expanded {
            locale::text("Hide", "收起", "收合")
        } else {
            locale::text("Show quotas", "展开订阅额度", "展開訂閱額度")
        };

        let header = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(locale::text(
                        "Subscription accounts & quotas",
                        "订阅账户与额度",
                        "訂閱帳戶與額度",
                    )))
                    .when(total_count > 0, |row| {
                        row.child(
                            div()
                                .px_2()
                                .py(px(1.5))
                                .rounded_full()
                                .bg(cx.theme().primary.opacity(0.12))
                                .text_size(px(11.0))
                                .font_medium()
                                .font_features(crate::typography::tabular_numerals())
                                .text_color(cx.theme().primary)
                                .child(active_pill_label),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when(expanded, |controls| {
                        controls
                            .child(
                                ButtonGroup::new("usage-quota-scope-toggle")
                                    .small()
                                    .secondary()
                                    .child(
                                        usage_outline_option(
                                            "usage-quota-scope-active",
                                            !self.quotas_show_all,
                                            cx,
                                        )
                                        .label(locale::text("Active", "已登录", "已登入")),
                                    )
                                    .child(
                                        usage_outline_option(
                                            "usage-quota-scope-all",
                                            self.quotas_show_all,
                                            cx,
                                        )
                                        .label(
                                            if total_count > 0 {
                                                all_label
                                            } else {
                                                locale::text("All 16", "全部 16 个", "全部 16 個")
                                                    .to_string()
                                            },
                                        ),
                                    )
                                    .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                                        if selected.contains(&0) {
                                            this.set_quotas_show_all(false, cx);
                                        } else if selected.contains(&1) {
                                            this.set_quotas_show_all(true, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("usage-quota-refresh")
                                    .small()
                                    .secondary()
                                    .icon(crate::theme::refresh_icon())
                                    .label(if self.quotas_loading {
                                        locale::text("Checking...", "查询中...", "查詢中...")
                                    } else {
                                        locale::text("Refresh", "刷新", "重新整理")
                                    })
                                    .disabled(self.quotas_loading)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.refresh_quotas(true, cx)),
                                    ),
                            )
                    })
                    .child(
                        Button::new("usage-toggle-subscription-quotas")
                            .xsmall()
                            .ghost()
                            .label(toggle_label)
                            .icon(if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_subscription_quotas = !this.show_subscription_quotas;
                                cx.notify();
                            })),
                    ),
            );

        let body = expanded.then(|| {
            if self.quotas_loading && self.subscription_quotas.is_empty() {
                div()
                    .grid()
                    .grid_cols(columns)
                    .w_full()
                    .gap_3()
                    .children((0..3).map(|_| skeleton::skeleton_bar(116.0, 1.0, cx)))
                    .into_any_element()
            } else if visible_quotas.is_empty()
                && let Some(error_detail) = self.quotas_error.as_ref()
            {
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3p5()
                    .py_3()
                    .rounded_md()
                    .bg(cx.theme().danger.opacity(0.08))
                    .border_1()
                    .border_color(cx.theme().danger.opacity(0.35))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(locale::text(
                                        "Failed to load native agent subscription quotas",
                                        "获取原生 Agent 订阅额度失败",
                                        "取得原生 Agent 訂閱額度失敗",
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(error_detail.clone()),
                            ),
                    )
                    .child(
                        Button::new("usage-quota-retry-cta")
                            .small()
                            .secondary()
                            .label(locale::text("Retry", "重试", "重試"))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_quotas(true, cx))),
                    )
                    .into_any_element()
            } else if visible_quotas.is_empty() {
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3p5()
                    .py_3()
                    .rounded_md()
                    .bg(cx.theme().muted.opacity(0.35))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.65))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(locale::text(
                                        "No active native agent subscriptions detected",
                                        "暂未检测到已登录的原生 Agent 订阅账号",
                                        "暫未偵測到已登入的原生 Agent 訂閱帳號",
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale::text(
                                        "Sign in through an Agent CLI or switch to All to inspect detection status for all 16 Agents.",
                                        "在对应 Agent CLI 登录账号即可自动采集实时额度，或切换到「全部」查看 16 个 Agent 的检测状态。",
                                        "在對應 Agent CLI 登入帳號即可自動採集即時額度，或切換至「全部」檢視 16 個 Agent 的偵測狀態。",
                                    )),
                            ),
                    )
                    .child(
                        Button::new("usage-quota-show-all-cta")
                            .small()
                            .secondary()
                            .label(locale::text("Show all 16", "查看全部 16 个", "檢視全部 16 個"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_quotas_show_all(true, cx)),
                            ),
                    )
                    .into_any_element()
            } else {
                div()
                    .grid()
                    .grid_cols(columns)
                    .w_full()
                    .gap_3()
                    .children(
                        visible_quotas
                            .into_iter()
                            .map(|quota| render_agent_quota_card(quota, current_locale, cx)),
                    )
                    .into_any_element()
            }
        });

        Some(
            usage_card(cx)
                .gap_3()
                .px_4()
                .py_3p5()
                .child(header)
                .children(body)
                .into_any_element(),
        )
    }

    fn render_insights_grid(
        &self,
        statistics: &AgentUsageStatistics,
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let columns: u16 = if viewport_width >= 960.0 { 2 } else { 1 };
        let composition_card = render_token_composition_card(&statistics.totals, cx);
        let ranking_card = self.render_ranked_breakdown_card(statistics, cx);

        div()
            .grid()
            .grid_cols(columns)
            .w_full()
            .gap_3()
            .child(composition_card)
            .child(ranking_card)
            .into_any_element()
    }

    fn render_ranked_breakdown_card(
        &self,
        statistics: &AgentUsageStatistics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_tab = self.ranked_tab;
        let entries: &[AgentUsageRankedEntry] = statistics
            .breakdowns
            .as_ref()
            .map(|breakdowns| match active_tab {
                UsageRankedTab::Models => breakdowns.models.as_slice(),
                UsageRankedTab::Agents => breakdowns.agents.as_slice(),
                UsageRankedTab::Projects => breakdowns.projects.as_slice(),
                UsageRankedTab::Sessions => breakdowns.sessions.as_slice(),
            })
            .unwrap_or(&[]);

        let tab_selector = ButtonGroup::new("usage-ranked-tab-toggle")
            .xsmall()
            .secondary()
            .child(
                usage_outline_option(
                    "usage-ranked-tab-models",
                    active_tab == UsageRankedTab::Models,
                    cx,
                )
                .label(locale::text("Models", "模型", "模型")),
            )
            .child(
                usage_outline_option(
                    "usage-ranked-tab-agents",
                    active_tab == UsageRankedTab::Agents,
                    cx,
                )
                .label(locale::text("Agents", "Agent", "Agent")),
            )
            .child(
                usage_outline_option(
                    "usage-ranked-tab-projects",
                    active_tab == UsageRankedTab::Projects,
                    cx,
                )
                .label(locale::text("Projects", "项目", "專案")),
            )
            .child(
                usage_outline_option(
                    "usage-ranked-tab-sessions",
                    active_tab == UsageRankedTab::Sessions,
                    cx,
                )
                .label(locale::text("Sessions", "会话", "會話")),
            )
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if selected.contains(&0) {
                    this.choose_ranked_tab(UsageRankedTab::Models, cx);
                } else if selected.contains(&1) {
                    this.choose_ranked_tab(UsageRankedTab::Agents, cx);
                } else if selected.contains(&2) {
                    this.choose_ranked_tab(UsageRankedTab::Projects, cx);
                } else if selected.contains(&3) {
                    this.choose_ranked_tab(UsageRankedTab::Sessions, cx);
                }
            }));

        let max_tokens = entries
            .iter()
            .map(|entry| entry.total_tokens)
            .max()
            .unwrap_or(0);
        let max_requests = entries
            .iter()
            .map(|entry| entry.requests)
            .max()
            .unwrap_or(0);
        let sum_tokens: u64 = entries
            .iter()
            .map(|entry| entry.total_tokens)
            .fold(0_u64, |acc, v| acc.saturating_add(v));

        let rows = if entries.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .min_h(px(140.0))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "No breakdown data in this range",
                    "当前范围内暂无排行数据",
                    "目前範圍內暫無排行資料",
                ))
                .into_any_element()
        } else {
            let mut list = v_flex().w_full().gap_2p5();
            let bar_color = cx.theme().primary;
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
                        locale::text("turns", "轮", "輪")
                    )
                };
                let tooltip_text = format!(
                    "{}{} · {} {} · {} {}",
                    entry.label,
                    entry
                        .secondary_label
                        .as_deref()
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default(),
                    format_full_number(entry.total_tokens),
                    locale::text("tokens", "Token", "Token"),
                    format_full_number(entry.requests),
                    locale::text("turns", "轮次", "輪次"),
                );

                list =
                    list.child(
                        v_flex()
                            .id(SharedString::from(format!(
                                "usage-ranked-row-{active_tab:?}-{index}"
                            )))
                            .w_full()
                            .gap(px(4.0))
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip_text.clone()).build(window, cx)
                            })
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
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_medium()
                                                    .text_color(cx.theme().foreground)
                                                    .child(entry.label.clone()),
                                            )
                                            .children(entry.secondary_label.as_ref().map(|sub| {
                                                div()
                                                    .flex_none()
                                                    .max_w(px(110.0))
                                                    .truncate()
                                                    .text_size(px(10.5))
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(sub.clone())
                                            })),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_none()
                                            .items_center()
                                            .gap_2()
                                            .children(share_text.map(|s| {
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(s)
                                            }))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(cx.theme().foreground)
                                                    .child(primary_value),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(5.0))
                                    .rounded_full()
                                    .bg(cx.theme().muted.opacity(0.55))
                                    .overflow_hidden()
                                    .child(div().h_full().w(relative(ratio)).rounded_full().bg(
                                        bar_color.opacity(if index == 0 { 0.92 } else { 0.65 }),
                                    )),
                            ),
                    );
            }
            list.into_any_element()
        };

        usage_card(cx)
            .gap_3()
            .px_4()
            .py_3p5()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(locale::text(
                        "Top usage",
                        "用量排行",
                        "用量排行",
                    )))
                    .child(tab_selector),
            )
            .child(rows)
            .into_any_element()
    }

    fn render_weekday_hour_heatmap(
        &self,
        breakdowns: &AgentUsageBreakdowns,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cells = &breakdowns.weekday_hours;
        if cells.is_empty() {
            return None;
        }
        let max_tokens = cells
            .iter()
            .map(|cell| cell.total_tokens)
            .max()
            .unwrap_or(0);
        let max_requests = cells.iter().map(|cell| cell.requests).max().unwrap_or(0);
        if max_tokens == 0 && max_requests == 0 {
            return None;
        }
        let use_tokens = max_tokens > 0;
        let maximum = if use_tokens { max_tokens } else { max_requests };

        let mut grid = [[Option::<&AgentUsageWeekdayHourCell>::None; 24]; 7];
        let mut peak: Option<(u8, u8, u64)> = None;
        for cell in cells {
            let day = (cell.weekday as usize).min(6);
            let hour = (cell.hour as usize).min(23);
            grid[day][hour] = Some(cell);
            let score = if use_tokens {
                cell.total_tokens
            } else {
                cell.requests
            };
            if score > 0 && peak.is_none_or(|(_, _, best)| score > best) {
                peak = Some((cell.weekday, cell.hour, score));
            }
        }

        let peak_badge = peak.map(|(weekday, hour, _)| {
            let day_name = full_weekday_label(weekday as usize);
            format!(
                "{}: {day_name} {:02}:00",
                locale::text("Peak", "最忙", "最忙"),
                hour
            )
        });

        let mut rows = v_flex().w_full().gap(px(3.0));
        for (day_idx, day_cells) in grid.iter().enumerate() {
            let mut row = h_flex().w_full().items_center().gap(px(3.0)).child(
                div()
                    .w(px(32.0))
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(full_weekday_label(day_idx)),
            );
            for (hour_idx, cell_opt) in day_cells.iter().enumerate() {
                let value = cell_opt.map(|cell| {
                    if use_tokens {
                        cell.total_tokens
                    } else {
                        cell.requests
                    }
                });
                let level = heatmap_level(Some(value.unwrap_or(0)), maximum);
                let day_name = full_weekday_label(day_idx);
                let tooltip = match cell_opt {
                    Some(cell) => format!(
                        "{day_name} {:02}:00 · {} {} · {} {}",
                        hour_idx,
                        format_full_number(cell.total_tokens),
                        locale::text("tokens", "Token", "Token"),
                        format_full_number(cell.requests),
                        locale::text("turns", "轮次", "輪次"),
                    ),
                    None => format!(
                        "{day_name} {:02}:00 · {}",
                        hour_idx,
                        locale::text("No activity", "无活动", "無活動")
                    ),
                };
                row = row.child(
                    div()
                        .id(SharedString::from(format!(
                            "usage-hour-cell-{day_idx}-{hour_idx}"
                        )))
                        .flex_1()
                        .h(px(14.0))
                        .rounded(px(3.0))
                        .bg(heatmap_color(level, cx))
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
                );
            }
            rows = rows.child(row);
        }

        let mut hour_axis = h_flex()
            .w_full()
            .items_center()
            .gap(px(3.0))
            .child(div().w(px(32.0)).flex_none());
        for hour_idx in 0..24 {
            let label = if hour_idx % 6 == 0 {
                format!("{hour_idx:02}")
            } else {
                String::new()
            };
            hour_axis = hour_axis.child(
                div()
                    .flex_1()
                    .text_size(px(10.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            );
        }

        Some(
            usage_card(cx)
                .gap_2p5()
                .px_4()
                .py_3()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_sm().font_semibold().child(locale::text(
                            "Activity by hour of week",
                            "按时段活跃分布",
                            "按時段活躍分佈",
                        )))
                        .children(peak_badge.map(|text| {
                            div()
                                .text_xs()
                                .font_features(crate::typography::tabular_numerals())
                                .text_color(cx.theme().muted_foreground)
                                .child(text)
                        })),
                )
                .child(rows)
                .child(hour_axis)
                .child(render_heatmap_legend(cx))
                .into_any_element(),
        )
    }

    fn render_dimensions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let dimensions = [
            (
                AgentUsageDimension::Time,
                locale::text("Time", "时间", "時間"),
            ),
            (
                AgentUsageDimension::Agent,
                locale::text("Agent", "Agent", "Agent"),
            ),
            (
                AgentUsageDimension::Project,
                locale::text("Project", "项目", "專案"),
            ),
            (
                AgentUsageDimension::ModelProvider,
                locale::text("Model provider", "模型供应商", "模型供應商"),
            ),
            (
                AgentUsageDimension::Model,
                locale::text("Model", "模型", "模型"),
            ),
        ];
        let selected = self.request.dimension;
        let mut controls = h_flex().w_full().flex_wrap().gap(px(2.0));
        for (dimension, label) in dimensions {
            controls = controls.child(
                Button::new(SharedString::from(format!("usage-dimension-{dimension:?}")))
                    .small()
                    .ghost()
                    // The tab strip keeps its own row height while the control
                    // takes the standard small padding.
                    .h(px(28.0))
                    .selected(dimension == selected)
                    .label(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.choose_dimension(dimension, cx)),
                    ),
            );
        }
        usage_card(cx)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(px(2.0))
                    .px_2()
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.55))
                    .child(controls),
            )
            .child(self.render_usage_table(window, cx))
            .into_any_element()
    }

    /// Push the state the table delegate paints into the `TableState`.
    ///
    /// The delegate owns its snapshot so that neither the table's refresh nor
    /// its render has to read back into this view, which would panic while
    /// the view is leased.
    fn sync_table_delegate(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else {
            return;
        };
        let dimension = self.request.dimension;
        let sort_metric = self.request.sort_metric;
        let sort_direction = self.request.sort_direction;
        let rows = self
            .statistics
            .as_ref()
            .map(|statistics| statistics.dimension_rows.clone())
            .unwrap_or_default();
        table.update(cx, |table, cx| {
            if table
                .delegate_mut()
                .apply_snapshot(dimension, sort_metric, sort_direction, rows)
            {
                table.refresh(cx);
                cx.notify();
            }
        });
    }

    fn render_usage_table(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row_count = self
            .statistics
            .as_ref()
            .map(|statistics| statistics.dimension_rows.len())
            .unwrap_or(0);
        let table = match &self.table {
            Some(table) => table.clone(),
            None => {
                let delegate = UsageTableDelegate {
                    view: cx.weak_entity(),
                    dimension: self.request.dimension,
                    sort_metric: self.request.sort_metric,
                    sort_direction: self.request.sort_direction,
                    rows: self
                        .statistics
                        .as_ref()
                        .map(|statistics| statistics.dimension_rows.clone())
                        .unwrap_or_default(),
                };
                let table = cx.new(|cx| {
                    TableState::new(delegate, window, cx)
                        .col_movable(false)
                        .col_resizable(false)
                        .row_selectable(false)
                        .col_selectable(false)
                });
                self.table = Some(table.clone());
                table
            }
        };
        div()
            .w_full()
            .debug_selector(|| "usage-table".to_string())
            .h(px(usage_table_height(row_count)))
            .child(
                DataTable::new(&table)
                    .stripe(true)
                    .bordered(false)
                    .scrollbar_visible(false, true)
                    // A read-only statistics table: the header buttons keep
                    // their own focus treatment, and the table-level ring only
                    // draws attention away from the numbers.
                    .focus_ring(false)
                    .with_size(Size::Size(px(USAGE_TABLE_ROW_HEIGHT))),
            )
            .into_any_element()
    }

    fn render_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some((code, message)) = self.error.as_ref() {
            let unsupported = code == "agent_usage_statistics_unavailable";
            let title = if unsupported {
                locale::text(
                    "Usage statistics unavailable",
                    "用量统计不可用",
                    "用量統計不可用",
                )
            } else if self.statistics.is_some() {
                locale::text(
                    "Refresh failed; showing previous data",
                    "刷新失败，正在显示上次数据",
                    "重新整理失敗，正在顯示上次資料",
                )
            } else {
                locale::text(
                    "Usage statistics could not be loaded",
                    "无法加载用量统计",
                    "無法載入用量統計",
                )
            };
            return Some(
                h_flex()
                    .w_full()
                    .min_h(px(38.0))
                    .items_center()
                    .gap_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(cx.theme().warning.opacity(0.45))
                    .bg(cx.theme().warning.opacity(0.08))
                    .px_3()
                    .text_xs()
                    .child(Icon::new(IconName::TriangleAlert).size(px(14.0)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(format!("{title}: {message}")),
                    )
                    .into_any_element(),
            );
        }
        None
    }
}

/// Card chrome shared by the usage panels and their loading placeholders: the
/// card plate, a hairline border, and the large radius. Padding and clipping
/// stay with the caller — the trend card is inset, the dimension card clips its
/// table.
fn usage_card(cx: &App) -> gpui::Div {
    theme::grouped_card(cx)
}

impl Render for UsageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_width = f32::from(window.viewport_size().width);
        let status = self.render_status(cx);
        let statistics = self.statistics.clone();
        let state = usage_content_state(
            statistics
                .as_ref()
                .map(|statistics| statistics.totals.requests),
            self.loading,
            self.error.is_some(),
        );
        let subscription_quotas = self.render_subscription_quotas(viewport_width, cx);
        let content =
            match state {
                UsageContentState::Ready => {
                    let statistics = statistics.expect("ready usage state requires statistics");
                    let weekday_heatmap = statistics
                        .breakdowns
                        .as_ref()
                        .and_then(|breakdowns| self.render_weekday_hour_heatmap(breakdowns, cx));
                    v_flex()
                        .w_full()
                        .gap_4()
                        .children(status)
                        .child(self.render_toolbar(window, cx))
                        .child(self.render_summary(
                            &statistics.totals,
                            &statistics.trend_buckets,
                            viewport_width,
                            cx,
                        ))
                        .child(self.render_trend(&statistics, viewport_width, cx))
                        .child(self.render_insights_grid(&statistics, viewport_width, cx))
                        .children(subscription_quotas)
                        .children(weekday_heatmap)
                        .child(self.render_dimensions(window, cx))
                        .into_any_element()
                }
                UsageContentState::Loading => {
                    // Stand in for the ready layout with its own containers — the
                    // same toolbar slot, summary grid, and two cards — so the
                    // statistics land where their placeholders stood instead of
                    // reflowing the page. This is a first load only: once
                    // `statistics` is set the state is `Ready`, so a range, filter,
                    // or sort change keeps the previous numbers on screen.
                    v_flex()
                        .w_full()
                        .gap_4()
                        .children(status)
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(skeleton::skeleton_bar(
                                    USAGE_TOOLBAR_CONTROL_HEIGHT,
                                    0.22,
                                    cx,
                                ))
                                .child(skeleton::skeleton_bar(
                                    USAGE_TOOLBAR_CONTROL_HEIGHT,
                                    0.46,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .grid()
                                .grid_cols(summary_columns(viewport_width))
                                .w_full()
                                .gap_3()
                                .children((0..USAGE_SUMMARY_METRIC_COUNT).map(|_| {
                                    skeleton::skeleton_bar(USAGE_SUMMARY_TILE_HEIGHT, 1.0, cx)
                                })),
                        )
                        .child(
                            usage_card(cx)
                                .gap_3()
                                .px_4()
                                .py_3()
                                .child(skeleton::skeleton_bar(24.0, 0.34, cx))
                                .child(skeleton::skeleton_bar(USAGE_CHART_HEIGHT, 1.0, cx)),
                        )
                        .children(subscription_quotas)
                        .child(
                            usage_card(cx)
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(px(2.0))
                                        .px_2()
                                        .py(px(6.0))
                                        .border_b_1()
                                        .border_color(cx.theme().border.opacity(0.55))
                                        .child(skeleton::skeleton_bar(28.0, 0.38, cx)),
                                )
                                .child(v_flex().w_full().children(
                                    (0..USAGE_LOADING_TABLE_ROWS).map(|_| {
                                        h_flex()
                                            .w_full()
                                            .h(px(USAGE_TABLE_ROW_HEIGHT))
                                            .items_center()
                                            .px_3()
                                            .child(skeleton::skeleton_bar(12.0, 0.42, cx))
                                    }),
                                )),
                        )
                        .into_any_element()
                }
                UsageContentState::Empty => v_flex()
                    .w_full()
                    .gap_4()
                    .children(status)
                    .child(self.render_toolbar(window, cx))
                    .children(subscription_quotas)
                    .child(
                        EmptyState::new().flex_none().h(px(200.0)).gap_2().header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .mb_0()
                                        .child(Icon::new(IconName::Inbox).size(px(22.0))),
                                )
                                .description(EmptyDescription::new().child(locale::text(
                                    "Usage is recorded from the time this feature is enabled",
                                    "用量从启用此功能后开始记录",
                                    "用量從啟用此功能後開始記錄",
                                ))),
                        ),
                    )
                    .into_any_element(),
                UsageContentState::Unavailable => v_flex()
                    .w_full()
                    .gap_4()
                    .children(status)
                    .child(self.render_toolbar(window, cx))
                    .children(subscription_quotas)
                    .child(centered_message(
                        locale::text(
                            "Usage data is not available",
                            "用量数据当前不可用",
                            "用量資料目前不可用",
                        ),
                        cx,
                    ))
                    .into_any_element(),
            };
        v_flex()
            .id("usage-view")
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .p_4()
                    .pb_6()
                    .child(div().w_full().max_w(px(1240.0)).mx_auto().child(content)),
            )
    }
}

fn toggle_typed<T: PartialEq>(values: &mut Vec<T>, value: T) {
    if let Some(index) = values.iter().position(|current| current == &value) {
        values.remove(index);
    } else {
        values.push(value);
    }
}

fn bounded_usage_session_filter_label(value: &str) -> String {
    let width_units = |character: char| if character.is_ascii() { 1 } else { 2 };
    let total_width = value.chars().map(width_units).sum::<usize>();
    if total_width <= USAGE_SESSION_FILTER_LABEL_MAX_WIDTH_UNITS {
        return value.to_string();
    }

    let content_width = USAGE_SESSION_FILTER_LABEL_MAX_WIDTH_UNITS.saturating_sub(3);
    let mut current_width = 0_usize;
    let mut output = String::new();
    for character in value.chars() {
        let character_width = width_units(character);
        if current_width.saturating_add(character_width) > content_width {
            break;
        }
        output.push(character);
        current_width = current_width.saturating_add(character_width);
    }
    output.push_str("...");
    output
}

/// Where the range slider's segments landed, in the slider track's coordinates.
///
/// The segments take the width their labels need, so the thumb cannot be placed
/// by a fraction of the track: it reads the boxes the segments reported during
/// prepaint, on the render that follows.
#[derive(Default)]
struct UsageRangeSlots {
    track: Option<Bounds<Pixels>>,
    segments: [Option<Bounds<Pixels>>; USAGE_RANGES.len()],
}

impl UsageRangeSlots {
    fn set_track(&mut self, bounds: Bounds<Pixels>) {
        self.track = Some(bounds);
    }

    fn set_segment(&mut self, index: usize, bounds: Bounds<Pixels>) {
        if let Some(slot) = self.segments.get_mut(index) {
            *slot = Some(bounds);
        }
    }

    /// The thumb's travel for a switch from `from` to `to`, insetted inside the
    /// segment box so the pill keeps the shell's padding. `None` until the
    /// slider has been laid out once.
    fn thumb(&self, from: usize, to: usize) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        Some((self.segment_box(from)?, self.segment_box(to)?))
    }

    fn segment_box(&self, index: usize) -> Option<Bounds<Pixels>> {
        let track = self.track?;
        let segment = self.segments.get(index).copied().flatten()?;
        let inset = px(USAGE_RANGE_INSET);
        let width = segment.size.width - px(2.0 * USAGE_RANGE_INSET);
        if width <= px(0.0) || segment.size.height <= px(0.0) || track.size.width <= px(0.0) {
            return None;
        }
        Some(Bounds {
            origin: point(segment.origin.x - track.origin.x + inset, px(0.0)),
            size: size(width, segment.size.height),
        })
    }
}

/// One option of a page-local [`ButtonGroup`].
fn usage_outline_option(id: impl Into<ElementId>, selected: bool, _cx: &App) -> Button {
    Button::new(id).selected(selected)
}

/// Position of `range` in the slider's segment order.
///
/// Unknown values fall back to the leading segment: the slider always has a
/// thumb, and a request the toolbar cannot place is still one of the four.
fn usage_range_index(range: AgentUsageRange) -> usize {
    USAGE_RANGES
        .iter()
        .position(|candidate| *candidate == range)
        .unwrap_or(0)
}

fn usage_range_label(range: AgentUsageRange) -> &'static str {
    match range {
        AgentUsageRange::Today => locale::text("Today", "今天", "今天"),
        AgentUsageRange::Last7Days => locale::text("7 days", "7 天", "7 天"),
        AgentUsageRange::Last30Days => locale::text("30 days", "30 天", "30 天"),
        AgentUsageRange::AllTime => locale::text("All", "全部", "全部"),
    }
}

/// Leading glyph for a cross-filter trigger.
///
/// The trigger names its active value rather than the dimension, so the icon
/// carries which dimension the button filters.
fn usage_filter_icon(kind: UsageFilterKind) -> Icon {
    match kind {
        UsageFilterKind::Agent => Icon::new(IconName::Bot),
        UsageFilterKind::Project => Icon::new(IconName::Folder),
        UsageFilterKind::ModelSource => Icon::default().path("icons/vibex/database.svg"),
        UsageFilterKind::Model => Icon::default().path("icons/vibex/sparkles.svg"),
        UsageFilterKind::Session => Icon::default().path("icons/vibex/message-square.svg"),
    }
}

/// Label a cross-filter trigger shows for its current selection.
///
/// An unfiltered trigger keeps the dimension name; a filtered one names the
/// first applied value and keeps the remaining count as a `+N` suffix, so the
/// trigger stays honest about how many values are applied. A selection whose
/// value the option list cannot name yet falls back to the dimension plus the
/// count.
fn usage_filter_trigger_label(
    dimension_label: &str,
    options: &[AgentUsageFilterOption],
    selected: &[String],
) -> String {
    let mut labels = selected.iter().filter_map(|id| {
        options
            .iter()
            .find(|option| &option.id == id)
            .map(|option| option.label.as_str())
    });
    let Some(first) = labels.next() else {
        return if selected.is_empty() {
            dimension_label.to_string()
        } else {
            format!("{dimension_label} ({})", selected.len())
        };
    };
    let remaining = labels.count();
    if remaining == 0 {
        first.to_string()
    } else {
        format!("{first} +{remaining}")
    }
}

/// Compares the second half of `buckets` against the first half to compute a
/// real period-over-period percentage change in total tokens (no fake cost
/// fields). Returns `None` when fewer than 2 buckets exist or the earlier half
/// had zero tokens.
fn compute_period_trend_delta(buckets: &[vibex_core::AgentUsageTrendBucket]) -> Option<f64> {
    if buckets.len() < 2 {
        return None;
    }
    let split = buckets.len() / 2;
    let earlier: u64 = buckets[..split]
        .iter()
        .filter_map(|bucket| bucket.aggregate.total_tokens.value)
        .sum();
    let recent: u64 = buckets[split..]
        .iter()
        .filter_map(|bucket| bucket.aggregate.total_tokens.value)
        .sum();
    if earlier == 0 {
        return None;
    }
    Some(((recent as f64 - earlier as f64) / earlier as f64) * 100.0)
}

#[allow(clippy::too_many_arguments)]
fn summary_metric_value(
    id: &'static str,
    label: &'static str,
    accent: Hsla,
    metric: &AgentUsageMetricValue,
    subtext: String,
    delta_percent: Option<f64>,
    primary: bool,
    cx: &mut Context<UsageView>,
) -> AnyElement {
    let display_value = metric
        .value
        .map(|value| {
            // Partial coverage means the reported numbers cover only part of the
            // work behind these turns, so the figure is a floor, not the total.
            let formatted = format_compact_number(value);
            match metric.coverage {
                AgentUsageMetricCoverage::Partial => format!("≥ {formatted}"),
                _ => formatted,
            }
        })
        .unwrap_or_else(|| locale::text("Unknown", "未知", "未知").to_string());
    let tooltip = Some(format!(
        "{label}: {} ({})",
        metric_full_value(metric),
        metric_detail(metric)
    ));
    summary_metric(
        id,
        label,
        accent,
        display_value,
        subtext,
        tooltip,
        metric.value.is_none(),
        delta_percent,
        primary,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn summary_metric(
    id: &'static str,
    label: &'static str,
    accent: Hsla,
    value: String,
    subtext: String,
    tooltip: Option<String>,
    unknown: bool,
    delta_percent: Option<f64>,
    primary: bool,
    cx: &mut Context<UsageView>,
) -> AnyElement {
    let delta_badge = delta_percent.map(|delta| {
        let rounded = delta.round() as i64;
        let (text, color) = if rounded > 0 {
            (format!("+{rounded}%"), cx.theme().warning)
        } else if rounded < 0 {
            (format!("{rounded}%"), cx.theme().success)
        } else {
            ("0%".to_string(), cx.theme().muted_foreground)
        };
        div()
            .flex_none()
            .px_1p5()
            .py(px(1.0))
            .rounded_sm()
            .bg(color.opacity(0.14))
            .text_color(color)
            .text_size(px(10.5))
            .font_medium()
            .font_features(crate::typography::tabular_numerals())
            .child(text)
    });

    v_flex()
        .id(SharedString::from(format!("usage-summary-{id}")))
        .min_w_0()
        .justify_between()
        .gap_1p5()
        .rounded_lg()
        .border_1()
        .border_color(if primary {
            accent.opacity(0.32)
        } else {
            cx.theme().border
        })
        .bg(if primary {
            theme::module_tile_surface(cx.theme().is_dark())
        } else {
            theme::module_surface(cx.theme().is_dark())
        })
        .px_3p5()
        .py_3()
        .when_some(tooltip, |tile, tip| {
            tile.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
        .child(
            h_flex()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1p5()
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(div().size(px(7.0)).flex_none().rounded_full().bg(accent))
                        .child(div().min_w_0().truncate().child(label)),
                )
                .children(delta_badge),
        )
        .child(
            div()
                .truncate()
                .text_2xl()
                .line_height(gpui::relative(1.15))
                .font_semibold()
                .font_features(crate::typography::tabular_numerals())
                .when(unknown, |this| this.text_color(cx.theme().muted_foreground))
                .child(value),
        )
        .child(
            div()
                .truncate()
                .text_size(px(11.0))
                .font_features(crate::typography::tabular_numerals())
                .text_color(cx.theme().muted_foreground)
                .child(subtext),
        )
        .into_any_element()
}

fn quota_is_active(quota: &AgentSubscriptionQuota) -> bool {
    !matches!(
        quota.status,
        AgentQuotaStatus::Unauthenticated | AgentQuotaStatus::Unavailable
    )
}

fn quota_sort_rank(status: AgentQuotaStatus) -> u8 {
    match status {
        AgentQuotaStatus::Available => 0,
        AgentQuotaStatus::LocalOnly => 1,
        AgentQuotaStatus::ApiKeyOnly => 2,
        AgentQuotaStatus::Error => 3,
        AgentQuotaStatus::Unauthenticated => 4,
        AgentQuotaStatus::Unavailable => 5,
    }
}

fn sorted_visible_quotas(
    quotas: &[AgentSubscriptionQuota],
    show_all: bool,
) -> Vec<&AgentSubscriptionQuota> {
    let mut list = quotas
        .iter()
        .filter(|q| show_all || quota_is_active(q))
        .collect::<Vec<_>>();
    list.sort_by(|left, right| {
        quota_sort_rank(left.status)
            .cmp(&quota_sort_rank(right.status))
            .then_with(|| {
                let left_pct = left.lowest_remaining_percent().unwrap_or(101.0);
                let right_pct = right.lowest_remaining_percent().unwrap_or(101.0);
                left_pct.total_cmp(&right_pct)
            })
            .then_with(|| {
                left.agent_label
                    .to_ascii_lowercase()
                    .cmp(&right.agent_label.to_ascii_lowercase())
            })
    });
    list
}

fn quota_grid_columns(viewport_width: f32) -> u16 {
    if viewport_width >= 1180.0 {
        3
    } else if viewport_width >= 740.0 {
        2
    } else {
        1
    }
}

fn render_agent_quota_card(
    quota: &AgentSubscriptionQuota,
    current_locale: locale::ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let status_color = quota_status_color(quota, cx);
    let status_label = quota_status_label(quota.status, current_locale);

    // Sort windows by most-constrained remaining % first when displaying many buckets.
    let mut windows = quota.windows.iter().collect::<Vec<_>>();
    if windows.len() > 4 {
        windows.sort_by(|left, right| {
            let l = left.effective_remaining_percent().unwrap_or(101.0);
            let r = right.effective_remaining_percent().unwrap_or(101.0);
            l.total_cmp(&r)
        });
    }
    let shown_windows = windows.iter().take(4).copied().collect::<Vec<_>>();
    let hidden_window_count = windows.len().saturating_sub(shown_windows.len());
    let hidden_tooltip = if hidden_window_count > 0 {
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

    let mut card = v_flex()
        .id(SharedString::from(format!(
            "usage-quota-card-{}",
            quota.agent_id
        )))
        .min_w_0()
        .gap_2p5()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border.opacity(0.85))
        .bg(cx.theme().background.opacity(0.72))
        .px_3p5()
        .py_3()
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
                        .gap_1p5()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(quota.agent_label.clone()),
                        )
                        .children(quota.plan_label.as_ref().map(|plan| {
                            div()
                                .flex_none()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(cx.theme().primary.opacity(0.12))
                                .text_size(px(10.0))
                                .font_medium()
                                .text_color(cx.theme().primary)
                                .child(plan.clone())
                        })),
                )
                .child(render_status_badge(status_label, status_color)),
        );

    if let Some(identity) = identity_line {
        card = card.child(
            div()
                .truncate()
                .text_size(px(11.0))
                .text_color(cx.theme().muted_foreground)
                .child(identity),
        );
    }

    if !shown_windows.is_empty() {
        let mut bars = v_flex().w_full().gap_2();
        for window in shown_windows {
            bars = bars.child(render_compact_quota_bar_row(window, current_locale, cx));
        }
        if let Some(tip) = hidden_tooltip {
            let more_label = match current_locale {
                locale::ResolvedLocale::ZhCn => format!("+{hidden_window_count} 项更多配额"),
                locale::ResolvedLocale::ZhTw => format!("+{hidden_window_count} 項更多配額"),
                _ => format!("+{hidden_window_count} more windows"),
            };
            bars = bars.child(
                div()
                    .id(SharedString::from(format!(
                        "usage-quota-more-{}",
                        quota.agent_id
                    )))
                    .text_size(px(10.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(more_label)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            );
        }
        card = card.child(bars);
    }

    if !quota.balances.is_empty() {
        let mut balances = h_flex().w_full().flex_wrap().gap_1p5();
        for balance in &quota.balances {
            let value = match (balance.used, balance.limit) {
                (Some(used), Some(limit)) => format!(
                    "{} / {}",
                    format_balance_amount(used, &balance.currency),
                    format_balance_amount(limit, &balance.currency),
                ),
                _ => format_balance_amount(balance.total, &balance.currency),
            };
            balances = balances.child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(cx.theme().muted.opacity(0.45))
                    .text_size(px(10.5))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}:", balance.label)),
                    )
                    .child(
                        div()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(value),
                    ),
            );
        }
        card = card.child(balances);
    }

    if !quota.details.is_empty() {
        let max_details = if quota.windows.is_empty() { 3 } else { 2 };
        let mut details = v_flex()
            .w_full()
            .gap(px(3.0))
            .pt_1()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.45));
        for item in quota.details.iter().take(max_details) {
            details = details.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(px(10.5))
                    .child(
                        div()
                            .flex_none()
                            .text_color(cx.theme().muted_foreground)
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(item.value.clone()),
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
            div()
                .text_size(px(11.0))
                .text_color(cx.theme().muted_foreground)
                .child(note.clone()),
        );
    }

    card.into_any_element()
}

/// Partitions `output` into visible output and thought tokens without
/// double-counting adapters whose `output_tokens` already includes
/// `thought_tokens` (such as Antigravity and Codex).
pub(crate) fn visible_output_tokens_without_thought_double_count(
    uncached_input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    thought: u64,
    total_reported: Option<u64>,
) -> u64 {
    let base_sum = uncached_input
        .saturating_add(cache_read)
        .saturating_add(cache_write)
        .saturating_add(output);
    if thought > 0
        && output >= thought
        && total_reported.is_some_and(|total| {
            base_sum == total || (base_sum <= total && base_sum.saturating_add(thought) > total)
        })
    {
        output.saturating_sub(thought)
    } else {
        output
    }
}

fn render_token_composition_card(aggregate: &AgentUsageAggregate, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let uncached_input = aggregate.input_tokens.value.unwrap_or(0);
    let cache_read = aggregate.cached_tokens.value.unwrap_or(0);
    let cache_write = aggregate.cached_write_tokens.value.unwrap_or(0);
    let output = aggregate.output_tokens.value.unwrap_or(0);
    let thought = aggregate.thought_tokens.value.unwrap_or(0);
    let visible_output = visible_output_tokens_without_thought_double_count(
        uncached_input,
        cache_read,
        cache_write,
        output,
        thought,
        aggregate.total_tokens.value,
    );

    let c_uncached = theme::semantic_color("chart-3", is_dark);
    let c_cache_read = cx.theme().success;
    let c_cache_write = theme::semantic_color("chart-2", is_dark);
    let c_output = theme::semantic_color("chart-4", is_dark);
    let c_thought = theme::semantic_color("chart-5", is_dark);

    let rows: Vec<(&'static str, u64, Hsla)> = vec![
        (
            locale::text("Uncached input", "未缓存输入", "未快取輸入"),
            uncached_input,
            c_uncached,
        ),
        (
            locale::text("Cache read", "缓存读取", "快取讀取"),
            cache_read,
            c_cache_read,
        ),
        (
            locale::text("Cache write", "缓存写入", "快取寫入"),
            cache_write,
            c_cache_write,
        ),
        (
            locale::text("Output", "输出", "輸出"),
            visible_output,
            c_output,
        ),
        (locale::text("Thought", "思考", "思考"), thought, c_thought),
    ];

    let composition_sum: u64 = rows
        .iter()
        .map(|(_, value, _)| *value)
        .fold(0_u64, |acc, v| acc.saturating_add(v));

    let slices = rows
        .iter()
        .filter(|(_, value, _)| *value > 0)
        .map(|(label, value, color)| TokenCompositionSlice {
            label: SharedString::from(*label),
            value: *value,
            color: *color,
        })
        .collect::<Vec<_>>();

    let (center_primary, center_secondary) = if let Some(bp) = aggregate.cache_hit_rate.basis_points
    {
        (
            format_basis_points(Some(bp)),
            locale::text("Cache hit", "缓存命中", "快取命中"),
        )
    } else {
        (
            aggregate
                .total_tokens
                .value
                .map(format_compact_number)
                .unwrap_or_else(|| "—".to_string()),
            locale::text("Total", "总 Token", "總 Token"),
        )
    };

    let donut = render_token_composition_donut(
        "usage-token-composition-donut",
        slices,
        center_primary,
        center_secondary,
        cx,
    );

    let mut breakdown_list = v_flex().flex_1().min_w_0().gap_1p5();
    for (label, value, color) in &rows {
        let share = if composition_sum > 0 && *value > 0 {
            format!("{:.1}%", *value as f64 / composition_sum as f64 * 100.0)
        } else {
            "—".to_string()
        };
        breakdown_list = breakdown_list.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(8.0)).flex_none().rounded_full().bg(*color))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(*label),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(share),
                        )
                        .child(
                            div()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(format_compact_number(*value)),
                        ),
                ),
        );
    }

    let mut stacked_bar = h_flex()
        .w_full()
        .h(px(6.0))
        .rounded_full()
        .bg(cx.theme().muted.opacity(0.5))
        .overflow_hidden()
        .gap(px(1.0));
    for (_, value, color) in &rows {
        if *value > 0 && composition_sum > 0 {
            let ratio = (*value as f32 / composition_sum as f32).clamp(0.015, 1.0);
            stacked_bar = stacked_bar.child(div().h_full().w(relative(ratio)).bg(*color));
        }
    }

    let hit_badge = aggregate.cache_hit_rate.basis_points.map(|bp| {
        let label = format!(
            "{} {}",
            locale::text("Hit", "命中", "命中"),
            format_basis_points(Some(bp))
        );
        render_status_badge(&label, cx.theme().success)
    });

    usage_card(cx)
        .gap_3()
        .px_4()
        .py_3p5()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().text_sm().font_semibold().child(locale::text(
                    "Token composition & cache",
                    "Token 构成与缓存诊断",
                    "Token 構成與快取診斷",
                )))
                .children(hit_badge),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap_4()
                .child(donut)
                .child(breakdown_list),
        )
        .child(stacked_bar)
        .into_any_element()
}

fn full_weekday_label(day_index: usize) -> &'static str {
    match day_index {
        0 => locale::text("Mon", "周一", "週一"),
        1 => locale::text("Tue", "周二", "週二"),
        2 => locale::text("Wed", "周三", "週三"),
        3 => locale::text("Thu", "周四", "週四"),
        4 => locale::text("Fri", "周五", "週五"),
        5 => locale::text("Sat", "周六", "週六"),
        _ => locale::text("Sun", "周日", "週日"),
    }
}

fn metric_coverage_label(coverage: AgentUsageMetricCoverage) -> &'static str {
    match coverage {
        AgentUsageMetricCoverage::Complete => locale::text("Reported", "已上报", "已回報"),
        AgentUsageMetricCoverage::Derived => locale::text(
            "Derived from input + output",
            "由输入 + 输出推导",
            "由輸入 + 輸出推導",
        ),
        AgentUsageMetricCoverage::Partial => locale::text("Partial", "部分上报", "部分回報"),
        AgentUsageMetricCoverage::Unknown => locale::text("Not reported", "未上报", "未回報"),
    }
}

fn trend_value(aggregate: &AgentUsageAggregate, metric: AgentUsageTrendMetric) -> Option<u64> {
    match metric {
        // Same rule as the summary tile: API requests when every turn reports
        // them, turns otherwise.
        AgentUsageTrendMetric::Requests => Some(if aggregate.api_requests_are_complete() {
            aggregate.api_requests.unwrap_or(aggregate.requests)
        } else {
            aggregate.requests
        }),
        AgentUsageTrendMetric::TotalTokens => {
            token_trend_value(aggregate.requests, aggregate.total_tokens.value)
        }
        AgentUsageTrendMetric::InputTokens => {
            token_trend_value(aggregate.requests, aggregate.input_tokens.value)
        }
        AgentUsageTrendMetric::OutputTokens => {
            token_trend_value(aggregate.requests, aggregate.output_tokens.value)
        }
        AgentUsageTrendMetric::CachedTokens => {
            token_trend_value(aggregate.requests, aggregate.cached_tokens.value)
        }
    }
}

fn token_trend_value(requests: u64, value: Option<u64>) -> Option<u64> {
    if requests == 0 { Some(0) } else { value }
}

fn usage_trend_series(cx: &Context<UsageView>) -> [UsageTrendSeries; 4] {
    let is_dark = cx.theme().is_dark();
    [
        UsageTrendSeries {
            metric: AgentUsageTrendMetric::TotalTokens,
            label: locale::text("Total", "总量", "總量"),
            color: theme::semantic_color("chart-2", is_dark),
        },
        UsageTrendSeries {
            metric: AgentUsageTrendMetric::InputTokens,
            label: locale::text("Input", "输入", "輸入"),
            color: theme::semantic_color("chart-3", is_dark),
        },
        UsageTrendSeries {
            metric: AgentUsageTrendMetric::OutputTokens,
            label: locale::text("Output", "输出", "輸出"),
            color: theme::semantic_color("chart-4", is_dark),
        },
        UsageTrendSeries {
            metric: AgentUsageTrendMetric::CachedTokens,
            label: locale::text("Cache", "缓存", "快取"),
            color: theme::semantic_color("chart-5", is_dark),
        },
    ]
}

fn render_stacked_trend(
    statistics: &AgentUsageStatistics,
    enabled_metrics: &[AgentUsageTrendMetric],
    cx: &mut Context<UsageView>,
) -> AnyElement {
    let series = usage_trend_series(cx)
        .into_iter()
        .filter(|series| enabled_metrics.contains(&series.metric))
        .collect::<Vec<_>>();
    let has_metrics = !series.is_empty();
    let buckets = statistics
        .trend_buckets
        .iter()
        .map(|bucket| {
            TrendChartBucket::new(
                bucket.label.clone(),
                series
                    .iter()
                    .map(|series| trend_value(&bucket.aggregate, series.metric))
                    .collect(),
            )
        })
        .collect::<Vec<_>>();
    let has_values = buckets.iter().any(|bucket| bucket.has_reported_value());
    let chart = TrendChart::new(
        buckets,
        series
            .into_iter()
            .map(|series| TrendChartSeries::new(series.label, series.color))
            .collect(),
    );

    // The chart owns its own axis, grid, and tooltip; the card only stacks the
    // empty-state message over it.
    div()
        .relative()
        .w_full()
        .min_w_0()
        .h(px(USAGE_CHART_HEIGHT))
        .child(chart)
        .when(!has_values, |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if has_metrics {
                        locale::text(
                            "No reported values in this range",
                            "此范围内没有已上报数值",
                            "此範圍內沒有已回報數值",
                        )
                    } else {
                        locale::text(
                            "Select a metric to display",
                            "请选择要展示的维度",
                            "請選擇要顯示的維度",
                        )
                    }),
            )
        })
        .into_any_element()
}

fn usage_heatmap_entries(
    annual: &AgentUsageAnnualProjection,
    metric: UsageHeatmapMetric,
) -> Vec<UsageHeatmapEntry> {
    annual
        .days
        .iter()
        .map(|day| UsageHeatmapEntry {
            label: day.label.clone(),
            value: match metric {
                UsageHeatmapMetric::Tokens => {
                    token_trend_value(day.requests, day.total_tokens.value)
                }
                UsageHeatmapMetric::Turns => Some(day.requests),
            },
        })
        .collect()
}

fn heatmap_start_row(entries: &[UsageHeatmapEntry]) -> usize {
    entries
        .first()
        .and_then(|entry| NaiveDate::parse_from_str(&entry.label, "%Y-%m-%d").ok())
        .map(|date| date.weekday().num_days_from_monday() as usize)
        .unwrap_or(0)
}

fn heatmap_level(value: Option<u64>, maximum: u64) -> Option<u8> {
    value.map(|value| {
        if value == 0 || maximum == 0 {
            0
        } else {
            ((value as f64 / maximum as f64 * 4.0).ceil() as u8).clamp(1, 4)
        }
    })
}

fn heatmap_color(level: Option<u8>, cx: &Context<UsageView>) -> Hsla {
    let is_dark = cx.theme().is_dark();
    let accent = cx.theme().primary;
    match level {
        None => theme::semantic_color("card", is_dark),
        Some(0) => cx.theme().muted.opacity(if is_dark { 0.45 } else { 0.65 }),
        Some(1) => accent.opacity(0.22),
        Some(2) => accent.opacity(0.45),
        Some(3) => accent.opacity(0.70),
        Some(_) => accent.opacity(0.95),
    }
}

fn heatmap_weekday_label(row: usize) -> &'static str {
    match row {
        0 => locale::text("Mon", "一", "一"),
        2 => locale::text("Wed", "三", "三"),
        4 => locale::text("Fri", "五", "五"),
        _ => "",
    }
}

fn month_label(month: u32) -> String {
    const ENGLISH: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    match locale::current_locale() {
        locale::ResolvedLocale::En => ENGLISH
            .get(month.saturating_sub(1) as usize)
            .copied()
            .unwrap_or_default()
            .to_string(),
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => format!("{month}月"),
        _ => ENGLISH
            .get(month.saturating_sub(1) as usize)
            .copied()
            .unwrap_or_default()
            .to_string(),
    }
}

fn render_heatmap_legend(cx: &mut Context<UsageView>) -> AnyElement {
    let mut levels = h_flex().items_center().gap(px(3.0));
    for level in 0..=4 {
        levels = levels.child(
            div()
                .size(px(11.0))
                .rounded(px(2.0))
                .bg(heatmap_color(Some(level), cx)),
        );
    }
    h_flex()
        .w_full()
        .justify_end()
        .items_center()
        .gap_2()
        .text_size(px(10.0))
        .text_color(cx.theme().muted_foreground)
        .child(locale::text("Less", "少", "少"))
        .child(levels)
        .child(locale::text("More", "多", "多"))
        .into_any_element()
}

fn heatmap_cell_height(viewport_width: f32, columns: usize) -> f32 {
    let available_matrix_width = (viewport_width - 360.0).max(USAGE_HEATMAP_MIN_WIDTH - 36.0);
    let total_gap = USAGE_HEATMAP_GAP * columns.saturating_sub(1) as f32;
    let width_per_column = (available_matrix_width - total_gap) / columns.max(1) as f32;
    width_per_column
        .clamp(USAGE_HEATMAP_CELL_MIN_HEIGHT, USAGE_HEATMAP_CELL_MAX_HEIGHT)
        .round()
}

fn render_usage_heatmap(
    annual: Option<&AgentUsageAnnualProjection>,
    metric: UsageHeatmapMetric,
    viewport_width: f32,
    cx: &mut Context<UsageView>,
) -> AnyElement {
    let Some(annual) = annual else {
        return centered_message(
            locale::text(
                "Daily heatmap is unavailable",
                "每日热力图暂不可用",
                "每日熱力圖暫不可用",
            ),
            cx,
        );
    };
    let entries = usage_heatmap_entries(annual, metric);
    if entries.is_empty() {
        return centered_message(
            locale::text(
                "No reported values in this range",
                "此范围内没有已上报数值",
                "此範圍內沒有已回報數值",
            ),
            cx,
        );
    }
    let maximum = entries
        .iter()
        .filter_map(|entry| entry.value)
        .max()
        .unwrap_or(0);
    let row_count = 7;
    let start_row = heatmap_start_row(&entries);
    let columns = (start_row + entries.len()).div_ceil(row_count).max(1);
    let cell_height = heatmap_cell_height(viewport_width, columns);
    let mut weekday_labels = v_flex().flex_none().gap(px(USAGE_HEATMAP_GAP));
    for row in 0..7 {
        weekday_labels = weekday_labels.child(
            div()
                .h(px(cell_height))
                .w(px(28.0))
                .flex()
                .items_center()
                .text_size(px(10.0))
                .text_color(cx.theme().muted_foreground)
                .child(heatmap_weekday_label(row)),
        );
    }
    let mut month_labels = h_flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .gap(px(USAGE_HEATMAP_GAP));
    let mut previous_month = None;
    let mut last_labeled_column: Option<usize> = None;
    for column in 0..columns {
        let entry_index = column
            .checked_mul(row_count)
            .and_then(|slot| slot.checked_sub(start_row));
        let month = entry_index
            .and_then(|index| entries.get(index))
            .and_then(|entry| NaiveDate::parse_from_str(&entry.label, "%Y-%m-%d").ok())
            .map(|date| date.month());
        let label = if month.is_some() && month != previous_month {
            previous_month = month;
            if last_labeled_column.is_none_or(|prev| column.saturating_sub(prev) >= 3) {
                last_labeled_column = Some(column);
                month.map(month_label).unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        month_labels = month_labels.child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(16.0))
                .whitespace_nowrap()
                .text_size(px(10.0))
                .text_color(cx.theme().muted_foreground)
                .child(label),
        );
    }
    let metric_unit = match metric {
        UsageHeatmapMetric::Tokens => "Token",
        UsageHeatmapMetric::Turns => locale::text("turns", "轮次", "輪次"),
    };
    let mut matrix = h_flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .gap(px(USAGE_HEATMAP_GAP));
    for column in 0..columns {
        let mut week = v_flex().flex_1().min_w_0().gap(px(USAGE_HEATMAP_GAP));
        for row in 0..row_count {
            let slot = column * row_count + row;
            let entry_index = slot.checked_sub(start_row);
            if let Some(entry) = entry_index.and_then(|index| entries.get(index)) {
                let level = heatmap_level(entry.value, maximum);
                let tooltip = format!(
                    "{} · {} {metric_unit}",
                    entry.label,
                    entry
                        .value
                        .map(format_full_number)
                        .unwrap_or_else(|| locale::text("Unknown", "未知", "未知").to_string())
                );
                week = week.child(
                    div()
                        .id(SharedString::from(format!("usage-heatmap-cell-{slot}")))
                        .w_full()
                        .h(px(cell_height))
                        .rounded(px(3.0))
                        .bg(heatmap_color(level, cx))
                        .when(level.is_none(), |this| {
                            this.border_1().border_color(cx.theme().border)
                        })
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
                );
            } else {
                week = week.child(div().w_full().h(px(cell_height)));
            }
        }
        matrix = matrix.child(week);
    }
    let calendar = h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2()
        .child(weekday_labels)
        .child(matrix);
    v_flex()
        .w_full()
        .min_h(px(USAGE_CHART_HEIGHT))
        .justify_center()
        .gap_3()
        .child(
            div()
                .id("usage-heatmap-scroll")
                .w_full()
                .overflow_x_scroll()
                .child(
                    v_flex()
                        .w_full()
                        .min_w(px(USAGE_HEATMAP_MIN_WIDTH))
                        .flex_none()
                        .gap(px(4.0))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_start()
                                .gap_2()
                                .child(div().w(px(28.0)).flex_none())
                                .child(month_labels),
                        )
                        .child(calendar),
                ),
        )
        .child(render_heatmap_legend(cx))
        .into_any_element()
}

#[derive(Debug, Clone)]
struct UsageModelCategory {
    id: String,
    label: String,
    color: Hsla,
    other: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UsageModelIdentity {
    id: String,
    label: String,
    other: bool,
}

fn model_metric_value(model: &AgentUsageDailyModelUsage, metric: UsageModelMetric) -> Option<u64> {
    match metric {
        UsageModelMetric::Requests => Some(model.requests),
        UsageModelMetric::TotalTokens => model.total_tokens.value,
    }
}

fn model_metric_label(metric: UsageModelMetric) -> &'static str {
    match metric {
        UsageModelMetric::Requests => locale::text("Turns", "对话轮次", "對話輪次"),
        UsageModelMetric::TotalTokens => locale::text("Total tokens", "总 Token", "總 Token"),
    }
}

fn usage_model_series_id(model: &AgentUsageDailyModelUsage) -> String {
    model
        .model_id
        .clone()
        .unwrap_or_else(|| USAGE_AGENT_DEFAULT_MODEL_ID.to_string())
}

fn model_category_color(index: usize, cx: &Context<UsageView>) -> Hsla {
    const TOKENS: [&str; USAGE_MODEL_LIMIT] = [
        "chart-category-1",
        "chart-category-2",
        "chart-category-3",
        "chart-category-4",
        "chart-category-5",
        "chart-category-6",
        "chart-category-7",
        "chart-category-8",
        "chart-category-9",
        "chart-category-10",
    ];
    theme::semantic_color(TOKENS[index.min(TOKENS.len() - 1)], cx.theme().is_dark())
}

fn recent_model_days(annual: &AgentUsageAnnualProjection) -> &[vibex_core::AgentUsageAnnualDay] {
    let start = annual.days.len().saturating_sub(USAGE_MODEL_WINDOW_DAYS);
    &annual.days[start..]
}

fn model_axis_tick_label(index: usize, total: usize, iso_date: &str) -> Option<SharedString> {
    if total == 0 {
        return None;
    }
    let show = if total <= 7 {
        true
    } else {
        let step = (total / 6).max(1);
        let last = total - 1;
        index == 0
            || index == last
            || (index.is_multiple_of(step) && last.saturating_sub(index) >= 3)
    };
    if !show {
        return None;
    }
    let text = NaiveDate::parse_from_str(iso_date, "%Y-%m-%d")
        .map(|date| format!("{:02}-{:02}", date.month(), date.day()))
        .unwrap_or_else(|_| iso_date.to_string());
    Some(SharedString::from(text))
}

fn ranked_model_identities_for_days(
    days: &[vibex_core::AgentUsageAnnualDay],
) -> Vec<UsageModelIdentity> {
    let mut totals = BTreeMap::<String, (String, u64, Option<u64>)>::new();
    for day in days {
        for model in &day.models {
            let entry = totals
                .entry(usage_model_series_id(model))
                .or_insert_with(|| (model.label.clone(), 0, None));
            entry.1 = entry.1.saturating_add(model.requests);
            if let Some(value) = model.total_tokens.value {
                entry.2 = Some(entry.2.unwrap_or(0).saturating_add(value));
            }
        }
    }
    let mut ranked = totals.into_iter().collect::<Vec<_>>();
    ranked.sort_by(
        |(left_id, (left_label, left_requests, left_tokens)),
         (right_id, (right_label, right_requests, right_tokens))| {
            right_tokens
                .is_some()
                .cmp(&left_tokens.is_some())
                .then_with(|| right_tokens.cmp(left_tokens))
                .then_with(|| right_requests.cmp(left_requests))
                .then_with(|| left_label.to_lowercase().cmp(&right_label.to_lowercase()))
                .then_with(|| left_id.cmp(right_id))
        },
    );
    let needs_other = ranked.len() > USAGE_MODEL_LIMIT;
    let visible_count = if needs_other {
        USAGE_MODEL_LIMIT - 1
    } else {
        ranked.len()
    };
    let mut categories = ranked
        .into_iter()
        .take(visible_count)
        .map(|(id, (label, _, _))| UsageModelIdentity {
            id,
            label,
            other: false,
        })
        .collect::<Vec<_>>();
    if needs_other {
        categories.push(UsageModelIdentity {
            id: USAGE_OTHER_MODEL_ID.to_string(),
            label: locale::text("Other", "其他", "其他").to_string(),
            other: true,
        });
    }
    categories
}

fn model_categories(
    days: &[vibex_core::AgentUsageAnnualDay],
    cx: &Context<UsageView>,
) -> Vec<UsageModelCategory> {
    ranked_model_identities_for_days(days)
        .into_iter()
        .enumerate()
        .map(|(index, identity)| UsageModelCategory {
            id: identity.id,
            label: identity.label,
            color: model_category_color(index, cx),
            other: identity.other,
        })
        .collect()
}

fn model_day_value(
    day: &vibex_core::AgentUsageAnnualDay,
    category: &UsageModelCategory,
    metric: UsageModelMetric,
    visible_model_ids: &BTreeSet<String>,
) -> Option<u64> {
    let mut found = false;
    let mut known = false;
    let mut sum = 0_u64;
    for model in &day.models {
        let model_id = usage_model_series_id(model);
        let included = if category.other {
            !visible_model_ids.contains(&model_id)
        } else {
            model_id == category.id
        };
        if !included {
            continue;
        }
        found = true;
        if let Some(value) = model_metric_value(model, metric) {
            known = true;
            sum = sum.saturating_add(value);
        }
    }
    if !found {
        Some(0)
    } else if known {
        Some(sum)
    } else {
        None
    }
}

fn render_model_usage(
    annual: Option<&AgentUsageAnnualProjection>,
    metric: UsageModelMetric,
    cx: &mut Context<UsageView>,
) -> AnyElement {
    let Some(annual) = annual else {
        return centered_message(
            locale::text(
                "Model usage is unavailable",
                "模型用量暂不可用",
                "模型用量暫不可用",
            ),
            cx,
        );
    };
    let recent_days = recent_model_days(annual);
    let categories = model_categories(recent_days, cx);
    if recent_days.is_empty() || categories.is_empty() {
        return centered_message(
            locale::text(
                "No model usage in the last 30 days",
                "最近 30 天暂无模型用量",
                "最近 30 天暫無模型用量",
            ),
            cx,
        );
    }
    let visible_model_ids = categories
        .iter()
        .filter(|category| !category.other)
        .map(|category| category.id.clone())
        .collect::<BTreeSet<_>>();
    let total_days = recent_days.len();
    let days = recent_days
        .iter()
        .enumerate()
        .map(|(index, day)| {
            let axis_label = model_axis_tick_label(index, total_days, &day.label);
            ModelChartDay::new(
                day.label.clone(),
                axis_label,
                categories
                    .iter()
                    .map(|category| model_day_value(day, category, metric, &visible_model_ids))
                    .collect(),
            )
        })
        .collect::<Vec<_>>();
    let chart = ModelChart::new(
        days,
        categories
            .iter()
            .map(|category| ModelChartCategory::new(category.label.clone(), category.color))
            .collect(),
        model_metric_label(metric),
    );
    let mut legend = h_flex().w_full().flex_wrap().items_center().gap_2();
    for category in &categories {
        legend = legend.child(
            h_flex()
                .items_center()
                .gap_1()
                .child(div().size(px(8.0)).rounded(px(2.0)).bg(category.color))
                .child(div().text_xs().child(category.label.clone())),
        );
    }
    // The chart owns its percentage axis, date labels, and tooltip; the card
    // only keeps the horizontal scroll and the category legend around it.
    v_flex()
        .w_full()
        .gap_2()
        .child(
            div()
                .id("usage-model-chart-scroll")
                .w_full()
                .overflow_x_scroll()
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w(px(USAGE_MODEL_CHART_MIN_WIDTH))
                        .flex_none()
                        .h(px(USAGE_CHART_HEIGHT))
                        .child(chart),
                ),
        )
        .child(legend)
        .into_any_element()
}

fn dimension_label(dimension: AgentUsageDimension) -> &'static str {
    match dimension {
        AgentUsageDimension::Time => locale::text("Time", "时间", "時間"),
        AgentUsageDimension::Agent => locale::text("Agent", "Agent", "Agent"),
        AgentUsageDimension::Project => locale::text("Project", "项目", "專案"),
        // Provider Profiles and route groups both run turns, so the dimension
        // is the source rather than the vendor alone.
        AgentUsageDimension::ModelProvider => locale::text("Model source", "模型来源", "模型來源"),
        AgentUsageDimension::Model => locale::text("Model", "模型", "模型"),
    }
}

const USAGE_TABLE_LABEL_WIDTH: f32 = 280.0;
const USAGE_TABLE_ROW_HEIGHT: f32 = 42.0;
const USAGE_TABLE_HEADER_HEIGHT: f32 = 42.0;
const USAGE_TABLE_EMPTY_BODY_HEIGHT: f32 = 96.0;

/// Height that lets the `DataTable` paint every dimension row.
///
/// `DataTable` lays its body out through a virtualized `uniform_list` that
/// fills its parent, so without a definite container height the body collapses
/// to zero and only the header survives. The usage table is not a nested
/// vertical scroll surface: the page owns vertical scrolling, so the table is
/// sized to the rows it renders instead of a fixed viewport.
fn usage_table_height(row_count: usize) -> f32 {
    let body_height = if row_count == 0 {
        USAGE_TABLE_EMPTY_BODY_HEIGHT
    } else {
        row_count as f32 * USAGE_TABLE_ROW_HEIGHT
    };
    USAGE_TABLE_HEADER_HEIGHT + body_height
}

/// Renders the usage breakdown table.
///
/// The delegate owns every value it paints. It must not read back into
/// `UsageView`: the `TableState` renders and refreshes from inside that
/// view's own update, where reading the leased entity panics with
/// "cannot read `UsageView` while it is already being updated".
struct UsageTableDelegate {
    view: WeakEntity<UsageView>,
    dimension: AgentUsageDimension,
    sort_metric: AgentUsageSortMetric,
    sort_direction: AgentUsageSortDirection,
    rows: Vec<AgentUsageDimensionRow>,
}

impl UsageTableDelegate {
    fn apply_snapshot(
        &mut self,
        dimension: AgentUsageDimension,
        sort_metric: AgentUsageSortMetric,
        sort_direction: AgentUsageSortDirection,
        rows: Vec<AgentUsageDimensionRow>,
    ) -> bool {
        let columns_changed = self.dimension != dimension
            || self.sort_metric != sort_metric
            || self.sort_direction != sort_direction;
        let rows_changed = self.rows != rows;
        if columns_changed {
            self.dimension = dimension;
            self.sort_metric = sort_metric;
            self.sort_direction = sort_direction;
        }
        if rows_changed {
            self.rows = rows;
        }
        columns_changed || rows_changed
    }

    fn sort_target(col_ix: usize) -> Option<AgentUsageSortMetric> {
        Some(match col_ix {
            1 => AgentUsageSortMetric::Requests,
            2 => AgentUsageSortMetric::TotalTokens,
            3 => AgentUsageSortMetric::InputTokens,
            4 => AgentUsageSortMetric::OutputTokens,
            5 => AgentUsageSortMetric::CachedTokens,
            6 => AgentUsageSortMetric::CacheHitRate,
            7 => AgentUsageSortMetric::LastActivity,
            _ => return None,
        })
    }

    fn label_column(dimension: AgentUsageDimension) -> Column {
        Column::new("dimension", dimension_label(dimension))
            .width(px(USAGE_TABLE_LABEL_WIDTH))
            .paddings(Edges {
                top: px(0.),
                right: px(8.),
                bottom: px(0.),
                left: px(12.),
            })
    }

    fn value_column(key: &'static str, label: &'static str, width: f32) -> Column {
        Column::new(key, label)
            .width(px(width))
            .text_right()
            .paddings(Edges::all(px(8.)))
    }

    fn sortable_column(
        key: &'static str,
        label: &'static str,
        width: f32,
        metric: AgentUsageSortMetric,
        active_metric: AgentUsageSortMetric,
        direction: AgentUsageSortDirection,
    ) -> Column {
        let column = Self::value_column(key, label, width).sortable();
        if active_metric == metric {
            match direction {
                AgentUsageSortDirection::Ascending => column.ascending(),
                AgentUsageSortDirection::Descending => column.descending(),
            }
        } else {
            column
        }
    }
}

impl TableDelegate for UsageTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        9
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let sort_metric = self.sort_metric;
        let sort_direction = self.sort_direction;
        match col_ix {
            0 => Self::label_column(self.dimension),
            1 => Self::sortable_column(
                "requests",
                locale::text("Requests", "请求", "請求"),
                84.0,
                AgentUsageSortMetric::Requests,
                sort_metric,
                sort_direction,
            ),
            2 => Self::sortable_column(
                "total",
                locale::text("Total", "总量", "總量"),
                108.0,
                AgentUsageSortMetric::TotalTokens,
                sort_metric,
                sort_direction,
            ),
            3 => Self::sortable_column(
                "input",
                locale::text("Input", "输入", "輸入"),
                100.0,
                AgentUsageSortMetric::InputTokens,
                sort_metric,
                sort_direction,
            ),
            4 => Self::sortable_column(
                "output",
                locale::text("Output", "输出", "輸出"),
                100.0,
                AgentUsageSortMetric::OutputTokens,
                sort_metric,
                sort_direction,
            ),
            5 => Self::sortable_column(
                "cached",
                locale::text("Cache", "缓存", "快取"),
                100.0,
                AgentUsageSortMetric::CachedTokens,
                sort_metric,
                sort_direction,
            ),
            6 => Self::sortable_column(
                "cache-hit-rate",
                locale::text("Hit rate", "命中率", "命中率"),
                92.0,
                AgentUsageSortMetric::CacheHitRate,
                sort_metric,
                sort_direction,
            ),
            7 => Self::sortable_column(
                "last-activity",
                locale::text("Last activity", "最近活动", "最近活動"),
                126.0,
                AgentUsageSortMetric::LastActivity,
                sort_metric,
                sort_direction,
            ),
            _ => Self::value_column(
                "coverage",
                locale::text("Coverage", "上报覆盖", "回報覆蓋"),
                118.0,
            ),
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(metric) = Self::sort_target(col_ix) else {
            return;
        };
        // Cycling past ascending resets the table to its default ordering.
        let (metric, direction) = match sort {
            ColumnSort::Ascending => (metric, AgentUsageSortDirection::Ascending),
            ColumnSort::Descending => (metric, AgentUsageSortDirection::Descending),
            ColumnSort::Default => (
                AgentUsageSortMetric::default(),
                AgentUsageSortDirection::default(),
            ),
        };
        let _ = self
            .view
            .update(cx, |view, cx| view.apply_table_sort(metric, direction, cx));
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let name = self.column(col_ix, cx).name;
        if col_ix == 0 {
            return div().size_full().child(name).into_any_element();
        }
        div()
            .size_full()
            .flex()
            .justify_end()
            .child(name)
            .into_any_element()
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        EmptyState::new()
            .flex_none()
            .h(px(96.0))
            .p_4()
            .header(
                EmptyHeader::new().description(EmptyDescription::new().child(locale::text(
                    "No usage facts match these filters",
                    "没有符合筛选条件的用量记录",
                    "沒有符合篩選條件的用量記錄",
                ))),
            )
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let aggregate = &row.aggregate;
        let id = SharedString::from(format!("usage-cell-{row_ix}-{col_ix}"));
        match col_ix {
            0 => usage_table_label_cell(id, row).into_any_element(),
            1 => usage_table_value_cell(
                id,
                format_compact_number(aggregate.requests),
                false,
                Some(format!(
                    "{}: {}. {}",
                    locale::text("Requests", "请求", "請求"),
                    format_full_number(aggregate.requests),
                    locale::text(
                        "Dispatched prompt executions",
                        "实际发送的 prompt 执行数",
                        "實際傳送的 prompt 執行數",
                    )
                )),
                cx,
            )
            .into_any_element(),
            2 => usage_table_metric_cell(
                id,
                locale::text("Total tokens", "总 Token", "總 Token"),
                &aggregate.total_tokens,
                cx,
            )
            .into_any_element(),
            3 => usage_table_metric_cell(
                id,
                locale::text("Input tokens", "输入 Token", "輸入 Token"),
                &aggregate.input_tokens,
                cx,
            )
            .into_any_element(),
            4 => usage_table_metric_cell(
                id,
                locale::text("Output tokens", "输出 Token", "輸出 Token"),
                &aggregate.output_tokens,
                cx,
            )
            .into_any_element(),
            5 => usage_table_metric_cell(
                id,
                locale::text("Cached read tokens", "缓存读取 Token", "快取讀取 Token"),
                &aggregate.cached_tokens,
                cx,
            )
            .into_any_element(),
            6 => usage_table_value_cell(
                id,
                format_basis_points(aggregate.cache_hit_rate.basis_points),
                aggregate.cache_hit_rate.basis_points.is_none(),
                Some(format!(
                    "{}: {}. {}",
                    locale::text("Cache hit rate", "缓存命中率", "快取命中率"),
                    format_basis_points(aggregate.cache_hit_rate.basis_points),
                    cache_hit_detail(&aggregate.cache_hit_rate)
                )),
                cx,
            )
            .into_any_element(),
            7 => usage_table_value_cell(
                id,
                aggregate
                    .last_activity_at_ms
                    .map(format_timestamp)
                    .unwrap_or_else(|| "-".to_string()),
                aggregate.last_activity_at_ms.is_none(),
                aggregate.last_activity_at_ms.map(|timestamp| {
                    format!(
                        "{}: {}",
                        locale::text("Last activity", "最近活动", "最近活動"),
                        format_timestamp(timestamp)
                    )
                }),
                cx,
            )
            .into_any_element(),
            _ => usage_table_coverage_cell(id, aggregate, cx).into_any_element(),
        }
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _cx: &App) -> String {
        let Some(row) = self.rows.get(row_ix) else {
            return String::new();
        };
        let aggregate = &row.aggregate;
        match col_ix {
            0 => row.label.clone(),
            1 => format_compact_number(aggregate.requests),
            2 => usage_metric_compact_text(&aggregate.total_tokens),
            3 => usage_metric_compact_text(&aggregate.input_tokens),
            4 => usage_metric_compact_text(&aggregate.output_tokens),
            5 => usage_metric_compact_text(&aggregate.cached_tokens),
            6 => format_basis_points(aggregate.cache_hit_rate.basis_points),
            7 => aggregate
                .last_activity_at_ms
                .map(format_timestamp)
                .unwrap_or_else(|| "-".to_string()),
            _ => coverage_compact_label(&aggregate.coverage).to_string(),
        }
    }
}

fn usage_table_label_cell(id: SharedString, row: &AgentUsageDimensionRow) -> AnyElement {
    let tooltip = row.label.clone();
    div()
        .id(id)
        .h_full()
        .w_full()
        .flex()
        .items_center()
        .child(
            div()
                .truncate()
                .text_sm()
                .font_medium()
                .child(row.label.clone()),
        )
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}

fn usage_table_value_cell(
    id: SharedString,
    value: String,
    unknown: bool,
    tooltip: Option<String>,
    cx: &App,
) -> AnyElement {
    let element = div()
        .id(id)
        .h_full()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .child(
            div()
                .truncate()
                .text_xs()
                .font_features(crate::typography::tabular_numerals())
                .when(unknown, |this| this.text_color(cx.theme().muted_foreground))
                .child(value),
        );
    match tooltip {
        Some(tooltip) => element
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .into_any_element(),
        None => element.into_any_element(),
    }
}

fn usage_table_metric_cell(
    id: SharedString,
    label: &'static str,
    metric: &AgentUsageMetricValue,
    cx: &App,
) -> AnyElement {
    let tooltip = format!(
        "{label}: {}. {}",
        metric_full_value(metric),
        metric_detail(metric)
    );
    usage_table_value_cell(
        id,
        usage_metric_compact_text(metric),
        metric.value.is_none(),
        Some(tooltip),
        cx,
    )
}

fn usage_table_coverage_cell(
    id: SharedString,
    aggregate: &AgentUsageAggregate,
    cx: &App,
) -> AnyElement {
    let tooltip = coverage_detail(aggregate);
    div()
        .id(id)
        .h_full()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .child(
            div()
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(coverage_compact_label(&aggregate.coverage)),
        )
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}

fn usage_metric_compact_text(metric: &AgentUsageMetricValue) -> String {
    metric
        .value
        .map(format_compact_number)
        .unwrap_or_else(|| "-".to_string())
}

fn usage_content_state(requests: Option<u64>, loading: bool, has_error: bool) -> UsageContentState {
    match requests {
        Some(_) => UsageContentState::Ready,
        None if loading => UsageContentState::Loading,
        None if has_error => UsageContentState::Unavailable,
        None => UsageContentState::Empty,
    }
}

fn summary_columns(viewport_width: f32) -> u16 {
    if viewport_width >= 1180.0 {
        6
    } else if viewport_width >= 720.0 {
        3
    } else {
        2
    }
}

fn centered_message(message: &'static str, _cx: &mut Context<UsageView>) -> AnyElement {
    EmptyState::new()
        .flex_none()
        .h(px(180.0))
        .p_4()
        .header(EmptyHeader::new().description(EmptyDescription::new().child(message)))
        .into_any_element()
}

fn metric_full_value(metric: &AgentUsageMetricValue) -> String {
    metric
        .value
        .map(format_full_number)
        .unwrap_or_else(|| locale::text("Unknown", "未知", "未知").to_string())
}

fn metric_detail(metric: &AgentUsageMetricValue) -> String {
    if metric.derived_requests > 0 {
        return match locale::current_locale() {
            locale::ResolvedLocale::En => format!(
                "{}; known for {} of {} requests, including {} derived from input + output",
                metric_coverage_label(metric.coverage),
                metric.known_requests,
                metric.total_requests,
                metric.derived_requests
            ),
            locale::ResolvedLocale::ZhCn => format!(
                "{}；{} 个请求中有 {} 个已知，其中 {} 个由输入 + 输出推导",
                metric_coverage_label(metric.coverage),
                metric.total_requests,
                metric.known_requests,
                metric.derived_requests
            ),
            locale::ResolvedLocale::ZhTw => format!(
                "{}；{} 個請求中有 {} 個已知，其中 {} 個由輸入 + 輸出推導",
                metric_coverage_label(metric.coverage),
                metric.total_requests,
                metric.known_requests,
                metric.derived_requests
            ),
            _ => format!(
                "{}; known for {} of {} requests, including {} derived from input + output",
                metric_coverage_label(metric.coverage),
                metric.known_requests,
                metric.total_requests,
                metric.derived_requests
            ),
        };
    }
    match locale::current_locale() {
        locale::ResolvedLocale::En => format!(
            "{}; reported for {} of {} requests",
            metric_coverage_label(metric.coverage),
            metric.known_requests,
            metric.total_requests
        ),
        locale::ResolvedLocale::ZhCn => format!(
            "{}；{} 个请求中有 {} 个上报",
            metric_coverage_label(metric.coverage),
            metric.total_requests,
            metric.known_requests
        ),
        locale::ResolvedLocale::ZhTw => format!(
            "{}；{} 個請求中有 {} 個回報",
            metric_coverage_label(metric.coverage),
            metric.total_requests,
            metric.known_requests
        ),
        _ => format!(
            "{}; reported for {} of {} requests",
            metric_coverage_label(metric.coverage),
            metric.known_requests,
            metric.total_requests
        ),
    }
}

fn cache_hit_detail(rate: &vibex_core::AgentUsageCacheHitRate) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::En => format!(
            "{}; {} of {} requests eligible; {} cached read tokens / {} input + cached read tokens",
            metric_coverage_label(rate.coverage),
            rate.eligible_requests,
            rate.total_requests,
            format_full_number(rate.cached_read_tokens),
            format_full_number(rate.denominator_tokens)
        ),
        locale::ResolvedLocale::ZhCn => format!(
            "{}；{} 个请求中有 {} 个可计算；{} 缓存读取 Token / {} 输入与缓存读取 Token",
            metric_coverage_label(rate.coverage),
            rate.total_requests,
            rate.eligible_requests,
            format_full_number(rate.cached_read_tokens),
            format_full_number(rate.denominator_tokens)
        ),
        locale::ResolvedLocale::ZhTw => format!(
            "{}；{} 個請求中有 {} 個可計算；{} 快取讀取 Token / {} 輸入與快取讀取 Token",
            metric_coverage_label(rate.coverage),
            rate.total_requests,
            rate.eligible_requests,
            format_full_number(rate.cached_read_tokens),
            format_full_number(rate.denominator_tokens)
        ),
        _ => format!(
            "{}; {} of {} requests eligible; {} cached read tokens / {} input + cached read tokens",
            metric_coverage_label(rate.coverage),
            rate.eligible_requests,
            rate.total_requests,
            format_full_number(rate.cached_read_tokens),
            format_full_number(rate.denominator_tokens)
        ),
    }
}

fn coverage_compact_label(coverage: &vibex_core::AgentUsageCoverageSummary) -> String {
    if coverage.total_requests > 0 && coverage.complete_requests == coverage.total_requests {
        locale::text("Complete", "完整", "完整").to_string()
    } else {
        format!(
            "{}/{}",
            coverage
                .complete_requests
                .saturating_add(coverage.partial_requests),
            coverage.total_requests
        )
    }
}

fn coverage_detail(aggregate: &AgentUsageAggregate) -> String {
    let coverage = &aggregate.coverage;
    let reporting = match locale::current_locale() {
        locale::ResolvedLocale::En => format!(
            "Reporting: {} complete, {} partial, {} baseline only, {} unreported, {} unsupported",
            coverage.complete_requests,
            coverage.partial_requests,
            coverage.baseline_only_requests,
            coverage.unreported_requests,
            coverage.unsupported_requests
        ),
        locale::ResolvedLocale::ZhCn => format!(
            "上报覆盖：{} 完整，{} 部分，{} 仅基线，{} 未上报，{} 不支持",
            coverage.complete_requests,
            coverage.partial_requests,
            coverage.baseline_only_requests,
            coverage.unreported_requests,
            coverage.unsupported_requests
        ),
        locale::ResolvedLocale::ZhTw => format!(
            "回報覆蓋：{} 完整，{} 部分，{} 僅基線，{} 未回報，{} 不支援",
            coverage.complete_requests,
            coverage.partial_requests,
            coverage.baseline_only_requests,
            coverage.unreported_requests,
            coverage.unsupported_requests
        ),
        _ => format!(
            "Reporting: {} complete, {} partial, {} baseline only, {} unreported, {} unsupported",
            coverage.complete_requests,
            coverage.partial_requests,
            coverage.baseline_only_requests,
            coverage.unreported_requests,
            coverage.unsupported_requests
        ),
    };
    format!(
        "{reporting}. {}: {}. {}: {}",
        locale::text("Thought tokens", "思考 Token", "思考 Token"),
        metric_full_value(&aggregate.thought_tokens),
        locale::text("Cached write tokens", "缓存写入 Token", "快取寫入 Token"),
        metric_full_value(&aggregate.cached_write_tokens)
    )
}

fn format_compact_number(value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

pub(crate) fn format_full_number(value: u64) -> String {
    let digits = value.to_string();
    let mut output = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            output.push(',');
        }
        output.push(character);
    }
    output
}

fn format_basis_points(value: Option<u32>) -> String {
    match value {
        Some(value) if value % 100 == 0 => format!("{}%", value / 100),
        Some(value) => format!("{:.1}%", value as f64 / 100.0),
        None => "-".to_string(),
    }
}

fn format_timestamp(timestamp_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(timestamp_ms)
        .map(|value| {
            value
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "-".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage_metric(value: u64, requests: u64) -> AgentUsageMetricValue {
        AgentUsageMetricValue {
            value: Some(value),
            coverage: AgentUsageMetricCoverage::Complete,
            known_requests: requests,
            derived_requests: 0,
            total_requests: requests,
        }
    }

    fn usage_aggregate(requests: u64) -> AgentUsageAggregate {
        AgentUsageAggregate {
            requests,
            api_requests: Some(requests),
            api_requests_reported_turns: requests,
            total_tokens: usage_metric(requests * 100, requests),
            input_tokens: usage_metric(requests * 60, requests),
            output_tokens: usage_metric(requests * 40, requests),
            cached_tokens: usage_metric(requests * 10, requests),
            thought_tokens: usage_metric(0, requests),
            cached_write_tokens: usage_metric(0, requests),
            cache_hit_rate: vibex_core::AgentUsageCacheHitRate {
                basis_points: Some(2_500),
                cached_read_tokens: requests * 10,
                denominator_tokens: requests * 40,
                eligible_requests: requests,
                total_requests: requests,
                coverage: AgentUsageMetricCoverage::Complete,
            },
            coverage: vibex_core::AgentUsageCoverageSummary {
                complete_requests: requests,
                total_requests: requests,
                ..Default::default()
            },
            last_activity_at_ms: Some(1_700_000_000_000),
        }
    }

    fn usage_statistics() -> AgentUsageStatistics {
        AgentUsageStatistics {
            generated_at_ms: 1_700_000_000_000,
            effective_range: vibex_core::AgentUsageEffectiveRange {
                start_at_ms: 0,
                end_at_ms: 86_400_000,
                bucket_kind: "day".to_string(),
            },
            totals: usage_aggregate(3),
            trend_buckets: vec![vibex_core::AgentUsageTrendBucket {
                id: "0".to_string(),
                label: "2026-09-10".to_string(),
                start_at_ms: 0,
                end_at_ms: 86_400_000,
                aggregate: usage_aggregate(3),
            }],
            dimension_rows: vec![
                AgentUsageDimensionRow {
                    id: "agent-a".to_string(),
                    label: "Agent A".to_string(),
                    aggregate: usage_aggregate(2),
                },
                AgentUsageDimensionRow {
                    id: "agent-b".to_string(),
                    label: "Agent B".to_string(),
                    aggregate: usage_aggregate(1),
                },
            ],
            filter_options: vibex_core::AgentUsageFilterOptions::default(),
            annual: None,
            breakdowns: None,
        }
    }

    #[gpui::test]
    fn usage_table_renders_and_reloads_columns_without_reading_the_view(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (view, cx) = cx.add_window_view(|_, _| UsageView::new());
        view.update(cx, |view, cx| {
            view.statistics = Some(usage_statistics());
            view.loading = false;
            view.stale = false;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // The DataTable body only paints rows when its container has a definite
        // height, so the two fixture rows must reserve header plus two rows.
        let table_bounds = cx
            .debug_bounds("usage-table")
            .expect("usage table should be laid out");
        assert_eq!(table_bounds.size.height, px(usage_table_height(2)));
        assert!(
            table_bounds.size.height > px(USAGE_TABLE_HEADER_HEIGHT),
            "usage table body must be taller than its header"
        );

        // Switching dimension re-derives the table columns from inside the
        // view's own update, where the delegate must not read the view back.
        view.update(cx, |view, cx| {
            view.choose_dimension(AgentUsageDimension::Model, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    #[test]
    fn usage_range_slider_covers_every_offered_range() {
        for (index, range) in USAGE_RANGES.iter().enumerate() {
            assert_eq!(usage_range_index(*range), index);
            assert!(!usage_range_label(*range).is_empty());
        }
        assert_eq!(USAGE_RANGES.len(), 4);

        // The toolbar keeps one shell with one moving thumb: the segments must
        // not fall back to per-segment outline fills.
        let source = include_str!("usage.rs");
        let slider = source
            .split_once("    fn render_range_slider(")
            .and_then(|(_, tail)| tail.split_once("\n    fn render_filter_button("))
            .map(|(body, _)| body)
            .expect("usage range slider should remain inspectable");
        assert!(slider.contains(".with_animation("));
        assert!(slider.contains("motion::SEGMENT_SLIDE"));
        assert!(slider.contains("set_segment("));
    }

    #[gpui::test]
    fn usage_range_slider_thumb_lands_on_the_selected_segment(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (view, cx) = cx.add_window_view(|_, _| UsageView::new());
        view.update(cx, |view, cx| {
            view.statistics = Some(usage_statistics());
            view.loading = false;
            view.stale = false;
            cx.notify();
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }

        let slider = cx
            .debug_bounds("usage-range-slider")
            .expect("usage range slider should be laid out");
        // The slider sits level with the filter buttons beside it: one segment
        // plus the shell's inset on both edges.
        let filter = cx
            .debug_bounds("usage-filter-Agent")
            .expect("usage agent filter should be laid out");
        assert_eq!(slider.size.height, filter.size.height);
        assert_eq!(slider.size.height, px(24.0));
        let thumb = cx
            .debug_bounds("usage-range-thumb")
            .expect("usage range thumb should be placed once the segments are measured");
        assert_eq!(thumb.size.height, px(USAGE_RANGE_SEGMENT_HEIGHT));

        // The segments are laid out in range order, each one as wide as its
        // label needs, and the track is exactly their sum.
        let segments: Vec<Bounds<Pixels>> = [
            "usage-range-segment-0",
            "usage-range-segment-1",
            "usage-range-segment-2",
            "usage-range-segment-3",
        ]
        .into_iter()
        .map(|selector| {
            cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} should be laid out"))
        })
        .collect();
        let mut track_width = px(0.0);
        for pair in segments.windows(2) {
            assert_eq!(pair[1].origin.x, pair[0].origin.x + pair[0].size.width);
        }
        for segment in &segments {
            assert!(segment.size.width > px(0.0));
            track_width += segment.size.width;
        }
        let track_inset = px(USAGE_RANGE_INSET);
        assert_eq!(segments[0].origin.x - slider.origin.x, track_inset);
        assert_eq!(slider.size.width, track_width + track_inset * 2.0);

        // The thumb is the selected segment's box, insetted by the shell's
        // padding, and it travels with the selection instead of the selected
        // button painting its own fill.
        // Every segment takes the width its label needs, with the same button
        // padding around it: a clipped label would collapse that difference.
        let labels: Vec<Bounds<Pixels>> = [
            "usage-range-label-0",
            "usage-range-label-1",
            "usage-range-label-2",
            "usage-range-label-3",
        ]
        .into_iter()
        .map(|selector| {
            cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} should be laid out"))
        })
        .collect();
        for (segment, label) in segments.iter().zip(&labels) {
            let padding = segment.size.width - label.size.width;
            assert_eq!(padding, segments[0].size.width - labels[0].size.width);
            assert!(padding > px(0.0));
        }

        let selected_index = view.update(cx, |view, _| usage_range_index(view.request.range));
        assert_eq!(
            thumb.origin.x,
            segments[selected_index].origin.x + px(USAGE_RANGE_INSET)
        );
        assert_eq!(
            thumb.size.width,
            segments[selected_index].size.width - px(2.0 * USAGE_RANGE_INSET)
        );

        cx.update(|_, cx| cx.set_reduce_motion(true));
        view.update(cx, |view, cx| {
            view.choose_range(AgentUsageRange::AllTime, cx);
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        let thumb = cx
            .debug_bounds("usage-range-thumb")
            .expect("usage range thumb should stay placed");
        assert_eq!(thumb.origin.x, segments[3].origin.x + px(USAGE_RANGE_INSET));
        assert_eq!(
            thumb.size.width,
            segments[3].size.width - px(2.0 * USAGE_RANGE_INSET)
        );
    }

    #[test]
    fn compact_numbers_and_rates_are_stable() {
        assert_eq!(format_compact_number(999), "999");
        assert_eq!(format_compact_number(1_250), "1.2K");
        assert_eq!(format_compact_number(2_500_000), "2.5M");
        assert_eq!(format_basis_points(Some(7_500)), "75%");
        assert_eq!(format_basis_points(Some(3_333)), "33.3%");
        assert_eq!(format_basis_points(None), "-");
    }

    #[test]
    fn filters_toggle_without_zero_filling_other_dimensions() {
        let mut values = vec!["one".to_string()];
        toggle_typed(&mut values, "two".to_string());
        assert_eq!(values, ["one", "two"]);
        toggle_typed(&mut values, "one".to_string());
        assert_eq!(values, ["two"]);
    }

    #[test]
    fn filter_trigger_names_the_active_value_without_losing_the_count() {
        let options = vec![
            AgentUsageFilterOption {
                id: "agent-a".to_string(),
                label: "Codex".to_string(),
            },
            AgentUsageFilterOption {
                id: "agent-b".to_string(),
                label: "Claude Code".to_string(),
            },
        ];

        assert_eq!(
            usage_filter_trigger_label("Agent", &options, &[]),
            "Agent",
            "an unfiltered trigger keeps the dimension name"
        );
        assert_eq!(
            usage_filter_trigger_label("Agent", &options, &["agent-a".to_string()]),
            "Codex"
        );
        assert_eq!(
            usage_filter_trigger_label(
                "Agent",
                &options,
                &["agent-a".to_string(), "agent-b".to_string()]
            ),
            "Codex +1"
        );
        assert_eq!(
            usage_filter_trigger_label(
                "Agent",
                &options,
                &["agent-a".to_string(), "gone".to_string()]
            ),
            "Codex",
            "a selection outside the offered options must not leak into the label"
        );
        assert_eq!(
            usage_filter_trigger_label("Agent", &options, &["gone".to_string()]),
            "Agent (1)",
            "a selection the option list cannot name still reports that it filters"
        );
    }

    #[test]
    fn successful_query_keeps_fixed_year_views_visible_when_range_is_empty() {
        assert_eq!(
            usage_content_state(Some(0), false, false),
            UsageContentState::Ready
        );
        assert_eq!(
            usage_content_state(Some(2), true, false),
            UsageContentState::Ready
        );
        assert_eq!(
            usage_content_state(None, true, false),
            UsageContentState::Loading
        );
        assert_eq!(
            usage_content_state(None, false, true),
            UsageContentState::Unavailable
        );
    }

    #[test]
    fn retained_data_refresh_does_not_insert_a_transient_status_row() {
        let source = include_str!("usage.rs");
        let status = source
            .split_once("    fn render_status(")
            .and_then(|(_, tail)| tail.split_once("\n}\n\nimpl Render for UsageView"))
            .map(|(body, _)| body)
            .expect("usage status rendering should remain inspectable");

        assert!(!status.contains("self.stale"));
        assert!(!status.contains("Refreshing after new usage was committed"));
    }

    #[test]
    fn session_filter_menu_constrains_and_truncates_long_titles() {
        let source = include_str!("usage.rs");
        let filter_menu = source
            .split_once("    fn render_filter_button(")
            .and_then(|(_, tail)| tail.split_once("\n    fn render_summary("))
            .map(|(body, _)| body)
            .expect("usage filter menu rendering should remain inspectable");

        assert!(filter_menu.contains(".min_w(px(USAGE_SESSION_FILTER_MENU_WIDTH))"));
        assert!(filter_menu.contains(".max_w(px(USAGE_SESSION_FILTER_MENU_WIDTH))"));
        assert!(filter_menu.contains("if kind == UsageFilterKind::Session"));
        assert!(filter_menu.contains("bounded_usage_session_filter_label(&label)"));
        assert!(filter_menu.contains(".child(display_label.clone())"));
    }

    #[test]
    fn session_filter_title_bound_handles_ascii_and_cjk_text() {
        assert_eq!(
            bounded_usage_session_filter_label("Short title"),
            "Short title"
        );

        let ascii = bounded_usage_session_filter_label(&"a".repeat(80));
        assert_eq!(ascii, format!("{}...", "a".repeat(45)));

        let cjk = bounded_usage_session_filter_label(&"会话标题".repeat(12));
        assert!(cjk.ends_with("..."));
        assert_eq!(
            cjk.chars()
                .map(|character| if character.is_ascii() { 1 } else { 2 })
                .sum::<usize>(),
            47
        );
    }

    #[test]
    fn usage_layout_and_tooltip_helpers_preserve_narrow_and_exact_values() {
        assert_eq!(summary_columns(1_400.0), 6);
        assert_eq!(summary_columns(900.0), 3);
        assert_eq!(summary_columns(520.0), 2);

        let metric = AgentUsageMetricValue {
            value: Some(12_345_678),
            coverage: AgentUsageMetricCoverage::Partial,
            known_requests: 2,
            derived_requests: 1,
            total_requests: 3,
        };
        assert_eq!(metric_full_value(&metric), "12,345,678");
        let detail = metric_detail(&metric);
        assert!(detail.contains('2'));
        assert!(detail.contains('3'));
        assert!(detail.contains("input + output"));
    }

    #[test]
    fn requests_trend_uses_api_requests_only_when_every_turn_reported_them() {
        let complete = usage_aggregate(3);
        assert_eq!(
            trend_value(&complete, AgentUsageTrendMetric::Requests),
            Some(3)
        );

        // One turn from an adapter without a per-request signal: the partial
        // per-request sum must not stand in for the turn count.
        let mut partial = usage_aggregate(3);
        partial.api_requests = Some(7);
        partial.api_requests_reported_turns = 1;
        assert_eq!(
            trend_value(&partial, AgentUsageTrendMetric::Requests),
            Some(3)
        );
    }

    #[test]
    fn heatmap_levels_preserve_unknown_zero_and_daily_alignment() {
        assert_eq!(token_trend_value(0, None), Some(0));
        assert_eq!(token_trend_value(1, None), None);
        assert_eq!(token_trend_value(1, Some(0)), Some(0));
        assert_eq!(heatmap_level(None, 100), None);
        assert_eq!(heatmap_level(Some(0), 100), Some(0));
        assert_eq!(heatmap_level(Some(25), 100), Some(1));
        assert_eq!(heatmap_level(Some(26), 100), Some(2));
        assert_eq!(heatmap_level(Some(75), 100), Some(3));
        assert_eq!(heatmap_level(Some(100), 100), Some(4));

        let entries = vec![UsageHeatmapEntry {
            label: "2024-01-03".to_string(),
            value: Some(1),
        }];
        assert_eq!(heatmap_start_row(&entries), 2);
    }

    #[test]
    fn model_view_keeps_nine_ranked_models_plus_other_in_a_stable_order() {
        let metric = |value| AgentUsageMetricValue {
            value: Some(value),
            coverage: AgentUsageMetricCoverage::Complete,
            known_requests: 1,
            derived_requests: 0,
            total_requests: 1,
        };
        let models = (0..11)
            .map(|index| AgentUsageDailyModelUsage {
                model_id: Some(format!("model-{index:02}")),
                label: format!("Model {index:02}"),
                requests: index + 1,
                total_tokens: metric((11 - index) * 100),
            })
            .collect();
        let annual = AgentUsageAnnualProjection {
            effective_range: vibex_core::AgentUsageEffectiveRange {
                start_at_ms: 0,
                end_at_ms: 1,
                bucket_kind: "day".to_string(),
            },
            days: vec![vibex_core::AgentUsageAnnualDay {
                id: "0".to_string(),
                label: "2026-07-31".to_string(),
                start_at_ms: 0,
                end_at_ms: 1,
                requests: 66,
                total_tokens: metric(6_600),
                models,
            }],
        };

        let categories = ranked_model_identities_for_days(recent_model_days(&annual));
        assert_eq!(categories.len(), USAGE_MODEL_LIMIT);
        assert_eq!(categories[0].id, "model-00");
        assert!(categories.last().unwrap().other);
    }

    #[test]
    fn model_view_scopes_to_trailing_thirty_days_and_clean_date_ticks() {
        let metric = |value| AgentUsageMetricValue {
            value: Some(value),
            coverage: AgentUsageMetricCoverage::Complete,
            known_requests: 1,
            derived_requests: 0,
            total_requests: 1,
        };
        let start = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let days = (0..45)
            .map(|offset| {
                let date = start + chrono::Duration::days(offset as i64);
                let model_id = if offset < 15 {
                    "legacy-model"
                } else {
                    "recent-model"
                };
                vibex_core::AgentUsageAnnualDay {
                    id: offset.to_string(),
                    label: date.format("%Y-%m-%d").to_string(),
                    start_at_ms: offset as i64,
                    end_at_ms: offset as i64 + 1,
                    requests: 1,
                    total_tokens: metric(1_000),
                    models: vec![AgentUsageDailyModelUsage {
                        model_id: Some(model_id.to_string()),
                        label: model_id.to_string(),
                        requests: 1,
                        total_tokens: metric(1_000),
                    }],
                }
            })
            .collect();
        let annual = AgentUsageAnnualProjection {
            effective_range: vibex_core::AgentUsageEffectiveRange {
                start_at_ms: 0,
                end_at_ms: 45,
                bucket_kind: "day".to_string(),
            },
            days,
        };

        let recent = recent_model_days(&annual);
        assert_eq!(recent.len(), USAGE_MODEL_WINDOW_DAYS);
        assert_eq!(recent.first().unwrap().label, "2026-10-16");
        assert_eq!(recent.last().unwrap().label, "2026-11-14");

        let categories = ranked_model_identities_for_days(recent);
        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].id, "recent-model");

        assert_eq!(
            model_axis_tick_label(0, 30, "2026-10-16").as_deref(),
            Some("10-16")
        );
        assert_eq!(model_axis_tick_label(1, 30, "2026-10-17"), None);
        assert_eq!(
            model_axis_tick_label(29, 30, "2026-11-14").as_deref(),
            Some("11-14")
        );
        assert_eq!(model_axis_tick_label(28, 30, "2026-11-13"), None);

        assert!(heatmap_cell_height(1920.0, 53) >= USAGE_HEATMAP_CELL_MIN_HEIGHT);
        assert!(heatmap_cell_height(1920.0, 53) <= USAGE_HEATMAP_CELL_MAX_HEIGHT);
        assert_eq!(
            heatmap_cell_height(900.0, 53),
            USAGE_HEATMAP_CELL_MIN_HEIGHT
        );
    }

    #[test]
    fn subscription_quota_sorting_prioritizes_active_and_constrained_agents() {
        let test_quota = |id: &str, label: &str, status: AgentQuotaStatus| AgentSubscriptionQuota {
            agent_id: vibex_core::AgentId::parse(id).expect("valid agent id"),
            agent_label: label.to_string(),
            status,
            source: "test".to_string(),
            account_label: None,
            plan_label: None,
            auth_mode: None,
            windows: Vec::new(),
            balances: Vec::new(),
            details: Vec::new(),
            note: None,
            fetched_at_ms: 1,
        };

        let mut live_tight = test_quota("claude", "Claude Code", AgentQuotaStatus::Available);
        live_tight
            .windows
            .push(vibex_core::AgentQuotaWindow::from_remaining_percent(
                "5h",
                "5h window",
                vibex_core::AgentQuotaWindowKind::RollingWindow,
                18.0,
            ));

        let mut live_plenty = test_quota("codex", "Codex", AgentQuotaStatus::Available);
        live_plenty
            .windows
            .push(vibex_core::AgentQuotaWindow::from_remaining_percent(
                "5h",
                "5h window",
                vibex_core::AgentQuotaWindowKind::RollingWindow,
                84.0,
            ));

        let local_only = test_quota("cline", "Cline", AgentQuotaStatus::LocalOnly);
        let unauth = test_quota("devin", "Devin", AgentQuotaStatus::Unauthenticated);

        let all = vec![unauth, local_only, live_plenty, live_tight];
        let active_only = sorted_visible_quotas(&all, false);
        assert_eq!(
            active_only
                .iter()
                .map(|q| q.agent_id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude", "codex", "cline"]
        );

        let everything = sorted_visible_quotas(&all, true);
        assert_eq!(
            everything
                .iter()
                .map(|q| q.agent_id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude", "codex", "cline", "devin"]
        );

        assert_eq!(quota_grid_columns(1280.0), 3);
        assert_eq!(quota_grid_columns(900.0), 2);
        assert_eq!(quota_grid_columns(600.0), 1);
    }

    #[test]
    fn visible_output_avoids_double_counting_inclusive_thought_tokens() {
        // Antigravity / Codex: output_tokens already includes thought_tokens,
        // so input + cache_read + output == total.
        assert_eq!(
            visible_output_tokens_without_thought_double_count(
                39_903,
                1_017_401,
                0,
                12_000,
                9_500,
                Some(1_069_304),
            ),
            2_500
        );

        // Exclusive-thought adapter: total == input + output + thought.
        assert_eq!(
            visible_output_tokens_without_thought_double_count(
                10_000,
                0,
                0,
                3_000,
                1_500,
                Some(14_500),
            ),
            3_000
        );

        // Missing total_reported leaves output untouched.
        assert_eq!(
            visible_output_tokens_without_thought_double_count(10_000, 0, 0, 3_000, 1_500, None),
            3_000
        );
    }
}
