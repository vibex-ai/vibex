//! Mobile Usage Statistics controller bridging `AgentBackend` (over
//! `WebRemoteBackend`) to the native mobile UI (`vibex_mobile_ui::screens::usage`).

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

use chrono::{Datelike as _, Local, NaiveDate, TimeZone as _};
use nsh_core::prelude::*;
use vibex_backend::AgentBackend;
use vibex_core::{
    AgentId, AgentQuotaStatus, AgentSubscriptionQuota, AgentUsageAnnualDay,
    AgentUsageAnnualProjection, AgentUsageDailyModelUsage, AgentUsageDimension, AgentUsageRange,
    AgentUsageRankedEntry, AgentUsageSortDirection, AgentUsageSortMetric, AgentUsageStatistics,
    AgentUsageStatisticsRequest, AgentUsageTimeZone, AgentUsageTrendBucket, AgentUsageTrendMetric,
    ProjectId, unix_timestamp_ms,
};
use vibex_mobile_ui::{
    copy,
    screens::usage::{
        UsageActiveFilterChipView, UsageActiveFiltersView, UsageCompositionSliceView,
        UsageFilterKindView, UsageFilterOptionView, UsageFilterOptionsView, UsageHeatmapDayView,
        UsageHeatmapView, UsageHost, UsageModelShareDayView, UsageModelShareSeriesView,
        UsageModelShareView, UsageQuotaBalanceView, UsageQuotaCardView, UsageQuotaWindowView,
        UsageRangeView, UsageRankedRowView, UsageSnapshotView, UsageSummaryKpisView, UsageTone,
        UsageTrendBucketView,
    },
};

use crate::session::detach;

/// Earliest plausible timestamp (`2000-01-01T00:00:00Z`) so epoch-0 (`1970-01-01`)
/// sentinel values sent for `AllTime` are never formatted as literal dates.
const MIN_VALID_TIMESTAMP_MS: i64 = 946_684_800_000;
const MOBILE_MODEL_SHARE_DAYS: usize = 30;
const MOBILE_MODEL_SHARE_SERIES_LIMIT: usize = 8;
const OTHER_MODELS_ID: &str = "__vibex_other_models__";
const DEFAULT_MODEL_ID: &str = "__vibex_agent_default_model__";

#[derive(Default)]
struct UsageCache {
    request: AgentUsageStatisticsRequest,
    statistics: Option<AgentUsageStatistics>,
    raw_quotas: Vec<AgentSubscriptionQuota>,
    quotas_loaded: bool,
    generation: u64,
    quota_generation: u64,
}

/// Reactive state + `AgentBackend` RPC controller for mobile Usage Statistics.
#[derive(Clone)]
pub(crate) struct UsageController {
    backend: Arc<dyn AgentBackend>,
    alive: Rc<Cell<bool>>,
    open: Signal<bool>,
    loading: Signal<bool>,
    stale: Signal<bool>,
    error: Signal<Option<SharedString>>,
    runtime_label: Signal<Option<SharedString>>,
    range: Signal<UsageRangeView>,
    filters: Signal<UsageActiveFiltersView>,
    snapshot: Signal<UsageSnapshotView>,
    quotas: Signal<Vec<UsageQuotaCardView>>,
    quotas_loading: Signal<bool>,
    quotas_error: Signal<Option<SharedString>>,
    cache: Rc<RefCell<UsageCache>>,
}

impl UsageController {
    pub(crate) fn new(
        backend: Arc<dyn AgentBackend>,
        runtime_label: Signal<Option<SharedString>>,
        alive: Rc<Cell<bool>>,
    ) -> Self {
        let initial_request = AgentUsageStatisticsRequest {
            range: AgentUsageRange::Last7Days,
            dimension: AgentUsageDimension::ModelProvider,
            trend_metric: AgentUsageTrendMetric::TotalTokens,
            sort_metric: AgentUsageSortMetric::TotalTokens,
            sort_direction: AgentUsageSortDirection::Descending,
            time_zone: local_usage_time_zone(),
            ..AgentUsageStatisticsRequest::default()
        };
        Self {
            backend,
            alive,
            open: signal(false),
            loading: signal(false),
            stale: signal(false),
            error: signal(None),
            runtime_label,
            range: signal(UsageRangeView::Last7Days),
            filters: signal(UsageActiveFiltersView::default()),
            snapshot: signal(UsageSnapshotView::default()),
            quotas: signal(Vec::new()),
            quotas_loading: signal(false),
            quotas_error: signal(None),
            cache: Rc::new(RefCell::new(UsageCache {
                request: initial_request,
                ..UsageCache::default()
            })),
        }
    }

    pub(crate) fn open_page(&self) {
        self.error.set(None);
        self.open.set(true);
        let (needs_stats, needs_quotas) = {
            let cache = self.cache.borrow();
            (
                cache.statistics.is_none() || self.stale.get_untracked(),
                !cache.quotas_loaded,
            )
        };
        if needs_stats {
            self.refresh_statistics();
        }
        if needs_quotas && !self.quotas_loading.get_untracked() {
            self.refresh_quotas(false);
        }
    }

    pub(crate) fn close_page(&self) {
        self.open.set(false);
    }

    pub(crate) fn mark_stale(&self) {
        self.stale.set(true);
        if self.open.get_untracked() {
            self.refresh_statistics();
        }
    }

    pub(crate) fn apply_quota_update(&self, quota: AgentSubscriptionQuota) {
        {
            let mut cache = self.cache.borrow_mut();
            if let Some(slot) = cache
                .raw_quotas
                .iter_mut()
                .find(|item| item.agent_id == quota.agent_id)
            {
                *slot = quota;
            } else {
                cache.raw_quotas.push(quota);
            }
            cache.quotas_loaded = true;
        }
        self.project_quotas();
    }

    pub(crate) fn reset(&self) {
        self.open.set(false);
        self.loading.set(false);
        self.stale.set(false);
        self.error.set(None);
        self.range.set(UsageRangeView::Last7Days);
        self.filters.set(UsageActiveFiltersView::default());
        self.snapshot.set(UsageSnapshotView::default());
        self.quotas.set(Vec::new());
        self.quotas_loading.set(false);
        self.quotas_error.set(None);
        let mut cache = self.cache.borrow_mut();
        *cache = UsageCache {
            request: AgentUsageStatisticsRequest {
                range: AgentUsageRange::Last7Days,
                dimension: AgentUsageDimension::ModelProvider,
                trend_metric: AgentUsageTrendMetric::TotalTokens,
                sort_metric: AgentUsageSortMetric::TotalTokens,
                sort_direction: AgentUsageSortDirection::Descending,
                time_zone: local_usage_time_zone(),
                ..AgentUsageStatisticsRequest::default()
            },
            ..UsageCache::default()
        };
    }

    pub(crate) fn refresh_all(&self) {
        self.refresh_statistics();
        self.refresh_quotas(false);
    }

    pub(crate) fn select_range(&self, range: UsageRangeView) {
        if self.range.get_untracked() == range && !self.stale.get_untracked() {
            return;
        }
        self.range.set(range);
        {
            let mut cache = self.cache.borrow_mut();
            cache.request.range = map_range(range);
            cache.request.custom_start_date = None;
            cache.request.custom_end_date = None;
        }
        self.refresh_statistics();
    }

    pub(crate) fn toggle_filter(&self, kind: UsageFilterKindView, id: String) {
        {
            let mut cache = self.cache.borrow_mut();
            match kind {
                UsageFilterKindView::Agent => {
                    if let Ok(agent_id) = AgentId::parse(id) {
                        toggle_vec(&mut cache.request.agent_ids, agent_id);
                    }
                }
                UsageFilterKindView::Model => {
                    toggle_vec(&mut cache.request.model_ids, id);
                }
                UsageFilterKindView::ModelSource => {
                    toggle_vec(&mut cache.request.auth_source_ids, id);
                }
                UsageFilterKindView::Project => {
                    if let Ok(project_id) = ProjectId::parse(id) {
                        toggle_vec(&mut cache.request.project_ids, project_id);
                    }
                }
            }
        }
        self.project_active_filters();
        self.refresh_statistics();
    }

    pub(crate) fn clear_filters(&self) {
        {
            let mut cache = self.cache.borrow_mut();
            cache.request.agent_ids.clear();
            cache.request.model_ids.clear();
            cache.request.auth_source_ids.clear();
            cache.request.project_ids.clear();
            cache.request.session_ids.clear();
        }
        self.project_active_filters();
        self.refresh_statistics();
    }

    fn refresh_statistics(&self) {
        let active_range = self.range.get_untracked();
        let (request, req_gen) = {
            let mut cache = self.cache.borrow_mut();
            cache.generation = cache.generation.wrapping_add(1);
            cache.request.time_zone = local_usage_time_zone();
            cache.request.dimension = AgentUsageDimension::ModelProvider;
            (cache.request.clone(), cache.generation)
        };
        self.loading.set(true);
        self.error.set(None);

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.usage_statistics(request).await })
                .await;
            if !ctrl.alive.get() || ctrl.cache.borrow().generation != req_gen {
                return;
            }
            ctrl.loading.set(false);
            match res {
                Ok(Ok(stats)) => {
                    ctrl.stale.set(false);
                    let projected = project_snapshot(&stats, active_range);
                    ctrl.cache.borrow_mut().statistics = Some(stats);
                    ctrl.snapshot.set(projected);
                    ctrl.project_active_filters();
                }
                Ok(Err(err)) => {
                    ctrl.error.set(Some(err.message.into()));
                }
                Err(err) => {
                    ctrl.error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    pub(crate) fn refresh_quotas(&self, force: bool) {
        let req_gen = {
            let mut cache = self.cache.borrow_mut();
            cache.quota_generation = cache.quota_generation.wrapping_add(1);
            cache.quota_generation
        };
        self.quotas_loading.set(true);
        self.quotas_error.set(None);

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.list_agent_subscription_quotas(force).await })
                .await;
            if !ctrl.alive.get() || ctrl.cache.borrow().quota_generation != req_gen {
                return;
            }
            ctrl.quotas_loading.set(false);
            match res {
                Ok(Ok(list)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        cache.raw_quotas = list.items;
                        cache.quotas_loaded = true;
                    }
                    ctrl.project_quotas();
                }
                Ok(Err(err)) => {
                    ctrl.quotas_error.set(Some(err.message.into()));
                }
                Err(err) => {
                    ctrl.quotas_error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    fn project_active_filters(&self) {
        let cache = self.cache.borrow();
        let req = &cache.request;
        let opts = cache.statistics.as_ref().map(|s| &s.filter_options);

        let label_for = |kind: UsageFilterKindView, id: &str| -> String {
            opts.and_then(|o| {
                let list = match kind {
                    UsageFilterKindView::Agent => &o.agents,
                    UsageFilterKindView::Model => &o.models,
                    UsageFilterKindView::ModelSource => &o.auth_sources,
                    UsageFilterKindView::Project => &o.projects,
                };
                list.iter()
                    .find(|item| item.id == id)
                    .map(|item| item.label.clone())
            })
            .unwrap_or_else(|| id.to_string())
        };

        let mut chips = Vec::new();
        let agent_ids: Vec<String> = req
            .agent_ids
            .iter()
            .map(|id| {
                let s = id.as_str().to_string();
                chips.push(UsageActiveFilterChipView {
                    kind: UsageFilterKindView::Agent,
                    id: s.clone(),
                    label: label_for(UsageFilterKindView::Agent, &s),
                });
                s
            })
            .collect();
        let model_ids: Vec<String> = req
            .model_ids
            .iter()
            .map(|id| {
                chips.push(UsageActiveFilterChipView {
                    kind: UsageFilterKindView::Model,
                    id: id.clone(),
                    label: label_for(UsageFilterKindView::Model, id),
                });
                id.clone()
            })
            .collect();
        let model_source_ids: Vec<String> = req
            .auth_source_ids
            .iter()
            .map(|id| {
                chips.push(UsageActiveFilterChipView {
                    kind: UsageFilterKindView::ModelSource,
                    id: id.clone(),
                    label: label_for(UsageFilterKindView::ModelSource, id),
                });
                id.clone()
            })
            .collect();
        let project_ids: Vec<String> = req
            .project_ids
            .iter()
            .map(|id| {
                let s = id.as_str().to_string();
                chips.push(UsageActiveFilterChipView {
                    kind: UsageFilterKindView::Project,
                    id: s.clone(),
                    label: label_for(UsageFilterKindView::Project, &s),
                });
                s
            })
            .collect();

        self.filters.set(UsageActiveFiltersView {
            agent_ids,
            model_ids,
            model_source_ids,
            project_ids,
            chips,
        });
    }

    fn project_quotas(&self) {
        let now_ms = unix_timestamp_ms();
        let mut items: Vec<UsageQuotaCardView> = self
            .cache
            .borrow()
            .raw_quotas
            .iter()
            .map(|q| project_quota_card(q, now_ms))
            .collect();
        items.sort_by(|a, b| {
            b.active.cmp(&a.active).then_with(|| {
                a.agent_label
                    .to_lowercase()
                    .cmp(&b.agent_label.to_lowercase())
            })
        });
        self.quotas.set(items);
    }

    pub(crate) fn host(&self) -> UsageHost {
        let ctrl_open = self.clone();
        let ctrl_close = self.clone();
        let ctrl_refresh = self.clone();
        let ctrl_quotas = self.clone();
        let ctrl_range = self.clone();
        let ctrl_filter = self.clone();
        let ctrl_clear = self.clone();
        let err_sig = self.error;

        UsageHost {
            open: self.open,
            loading: self.loading,
            stale: self.stale,
            error: self.error,
            runtime_label: self.runtime_label,
            range: self.range,
            filters: self.filters,
            snapshot: self.snapshot,
            quotas: self.quotas,
            quotas_loading: self.quotas_loading,
            quotas_error: self.quotas_error,
            on_open: Rc::new(move || ctrl_open.open_page()),
            on_close: Rc::new(move || ctrl_close.close_page()),
            on_refresh: Rc::new(move || ctrl_refresh.refresh_all()),
            on_refresh_quotas: Rc::new(move || ctrl_quotas.refresh_quotas(true)),
            on_select_range: Rc::new(move |range| ctrl_range.select_range(range)),
            on_toggle_filter: Rc::new(move |kind, id| ctrl_filter.toggle_filter(kind, id)),
            on_clear_filters: Rc::new(move || ctrl_clear.clear_filters()),
            on_clear_error: Rc::new(move || err_sig.set(None)),
        }
    }
}

fn local_usage_time_zone() -> AgentUsageTimeZone {
    let offset_minutes = Local::now().offset().local_minus_utc() / 60;
    if (-1_439..=1_439).contains(&offset_minutes) {
        AgentUsageTimeZone::FixedOffset { offset_minutes }
    } else {
        AgentUsageTimeZone::System
    }
}

fn map_range(range: UsageRangeView) -> AgentUsageRange {
    match range {
        UsageRangeView::Today => AgentUsageRange::Today,
        UsageRangeView::Last7Days => AgentUsageRange::Last7Days,
        UsageRangeView::Last30Days => AgentUsageRange::Last30Days,
        UsageRangeView::AllTime => AgentUsageRange::AllTime,
    }
}

fn toggle_vec<T: PartialEq>(items: &mut Vec<T>, value: T) {
    if let Some(pos) = items.iter().position(|cur| cur == &value) {
        items.remove(pos);
    } else {
        items.push(value);
    }
}

fn project_snapshot(stats: &AgentUsageStatistics, range: UsageRangeView) -> UsageSnapshotView {
    let has_data = stats.totals.requests > 0;
    let totals = &stats.totals;

    let total_tokens_val = totals.total_tokens.value.unwrap_or(0);
    let input_val = totals.input_tokens.value.unwrap_or(0);
    let output_raw = totals.output_tokens.value.unwrap_or(0);
    let cached_val = totals.cached_tokens.value.unwrap_or(0);
    let thought_val = totals.thought_tokens.value.unwrap_or(0);

    let total_tokens_text = totals
        .total_tokens
        .value
        .map(format_compact_number)
        .unwrap_or_else(|| "—".to_string());
    let total_tokens_detail = format!(
        "{} {} · {} {}",
        copy::text("In", "入", "入"),
        totals
            .input_tokens
            .value
            .map(format_compact_number)
            .unwrap_or_else(|| "—".to_string()),
        copy::text("Out", "出", "出"),
        totals
            .output_tokens
            .value
            .map(format_compact_number)
            .unwrap_or_else(|| "—".to_string()),
    );

    let (trend_delta_text, trend_delta_positive) =
        match compute_period_trend_delta(&stats.trend_buckets) {
            Some(delta) if delta.is_finite() && delta.abs() >= 1.0 => {
                let clamped = delta.clamp(-999.0, 999.0);
                let sign = if clamped >= 0.0 { "+" } else { "" };
                (Some(format!("{sign}{clamped:.0}%")), clamped >= 0.0)
            }
            _ => (None, true),
        };

    let turns_text = if totals.api_requests_are_complete()
        && let Some(api_reqs) = totals.api_requests
    {
        format_compact_number(api_reqs)
    } else {
        format_compact_number(totals.requests)
    };
    let turns_detail = if totals.api_requests_are_complete() {
        copy::fill(
            "{n} turns",
            "{n} 轮对话",
            "{n} 輪對話",
            &[("n", format_compact_number(totals.requests))],
        )
    } else if totals.coverage.total_requests > 0 {
        let known = totals.coverage.complete_requests + totals.coverage.partial_requests;
        let pct = ((known as f64 / totals.coverage.total_requests as f64) * 100.0).round() as u32;
        copy::fill(
            "{pct}% covered",
            "覆盖率 {pct}%",
            "覆蓋率 {pct}%",
            &[("pct", pct.to_string())],
        )
    } else {
        copy::text("No turns", "暂无轮次", "暫無輪次").to_string()
    };

    let cache_hit_rate = totals
        .cache_hit_rate
        .basis_points
        .map(format_basis_points)
        .unwrap_or_else(|| "—".to_string());
    let cache_hit_detail = if cached_val > 0 {
        copy::fill(
            "{n} cached",
            "{n} 缓存",
            "{n} 快取",
            &[("n", format_compact_number(cached_val))],
        )
    } else {
        copy::text("No cache reads", "暂无缓存读取", "暫無快取讀取").to_string()
    };

    let output_tokens_text = totals
        .output_tokens
        .value
        .map(format_compact_number)
        .unwrap_or_else(|| "—".to_string());
    let output_detail = if thought_val > 0 {
        copy::fill(
            "Incl. {n} thought",
            "含 {n} 思考",
            "含 {n} 思考",
            &[("n", format_compact_number(thought_val))],
        )
    } else if total_tokens_val > 0 && output_raw > 0 {
        let pct = ((output_raw as f64 / total_tokens_val as f64) * 100.0).clamp(0.0, 100.0);
        copy::fill(
            "{pct}% of total",
            "占总量 {pct}%",
            "佔總量 {pct}%",
            &[("pct", format!("{pct:.1}"))],
        )
    } else {
        copy::text("Completion tokens", "生成输出", "生成輸出").to_string()
    };

    let visible_output = visible_output_without_thought(
        total_tokens_val,
        input_val,
        output_raw,
        cached_val,
        thought_val,
    );
    let comp_total = input_val
        .saturating_add(visible_output)
        .saturating_add(cached_val)
        .saturating_add(thought_val);
    let mut composition = Vec::new();
    if comp_total > 0 {
        let push_slice =
            |out: &mut Vec<UsageCompositionSliceView>, label: &str, value: u64, tone: UsageTone| {
                if value == 0 {
                    return;
                }
                let ratio = value as f32 / comp_total as f32;
                out.push(UsageCompositionSliceView {
                    label: label.to_string(),
                    value,
                    value_text: format_compact_number(value),
                    share_ratio: ratio,
                    share_text: format!("{:.0}%", ratio * 100.0),
                    tone,
                });
            };
        push_slice(
            &mut composition,
            copy::text("Input", "输入", "輸入"),
            input_val,
            UsageTone::Accent,
        );
        push_slice(
            &mut composition,
            copy::text("Output", "输出", "輸出"),
            visible_output,
            UsageTone::Warning,
        );
        push_slice(
            &mut composition,
            copy::text("Cache", "缓存", "快取"),
            cached_val,
            UsageTone::Purple,
        );
        push_slice(
            &mut composition,
            copy::text("Thought", "思考", "思考"),
            thought_val,
            UsageTone::Cyan,
        );
    }

    let trend_buckets: Vec<UsageTrendBucketView> = stats
        .trend_buckets
        .iter()
        .map(|b| {
            let total = b.aggregate.total_tokens.value.unwrap_or(0);
            let input = b.aggregate.input_tokens.value.unwrap_or(0);
            let output = b.aggregate.output_tokens.value.unwrap_or(0);
            let cached = b.aggregate.cached_tokens.value.unwrap_or(0);
            UsageTrendBucketView {
                label: shorten_bucket_label(&b.label),
                total_tokens: total,
                input_tokens: input,
                output_tokens: output,
                cached_tokens: cached,
                requests: b.aggregate.requests,
                total_text: format_compact_number(total),
                input_text: format_compact_number(input),
                output_text: format_compact_number(output),
                cached_text: format_compact_number(cached),
            }
        })
        .collect();

    let heatmap = match stats.annual.as_ref().map(project_heatmap) {
        Some(h) if !h.days.is_empty() && h.active_days > 0 => h,
        annual_opt => {
            let fallback = project_heatmap_from_trend_buckets(&stats.trend_buckets);
            if fallback.active_days > 0 {
                fallback
            } else {
                annual_opt
                    .filter(|h| !h.days.is_empty())
                    .unwrap_or(fallback)
            }
        }
    };

    let model_share = stats
        .annual
        .as_ref()
        .map(project_model_share)
        .unwrap_or_default();

    let (ranked_models, ranked_agents, ranked_projects) =
        if let Some(bd) = stats.breakdowns.as_ref() {
            (
                project_ranked_entries(&bd.models, false),
                project_ranked_entries(&bd.agents, true),
                project_ranked_entries(&bd.projects, false),
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };

    let ranked_sources = project_dimension_rows(&stats.dimension_rows);

    let map_opts = |src: &[vibex_core::AgentUsageFilterOption]| -> Vec<UsageFilterOptionView> {
        src.iter()
            .map(|o| UsageFilterOptionView {
                id: o.id.clone(),
                label: o.label.clone(),
            })
            .collect()
    };

    let filter_options = UsageFilterOptionsView {
        agents: map_opts(&stats.filter_options.agents),
        models: map_opts(&stats.filter_options.models),
        model_sources: map_opts(&stats.filter_options.auth_sources),
        projects: map_opts(&stats.filter_options.projects),
    };

    UsageSnapshotView {
        has_data,
        range_subtitle: format_effective_range(range, stats),
        kpis: UsageSummaryKpisView {
            total_tokens: total_tokens_text,
            total_tokens_detail,
            trend_delta_text,
            trend_delta_positive,
            turns: turns_text,
            turns_detail,
            cache_hit_rate,
            cache_hit_detail,
            output_tokens: output_tokens_text,
            output_detail,
        },
        trend_buckets,
        heatmap,
        model_share,
        composition,
        ranked_models,
        ranked_agents,
        ranked_projects,
        ranked_sources,
        filter_options,
    }
}

fn compute_period_trend_delta(buckets: &[AgentUsageTrendBucket]) -> Option<f64> {
    if buckets.len() < 2 {
        return None;
    }
    let split = buckets.len() / 2;
    let earlier: u64 = buckets[..split]
        .iter()
        .filter_map(|b| b.aggregate.total_tokens.value)
        .sum();
    let recent: u64 = buckets[split..]
        .iter()
        .filter_map(|b| b.aggregate.total_tokens.value)
        .sum();
    if earlier == 0 {
        return None;
    }
    Some(((recent as f64 - earlier as f64) / earlier as f64) * 100.0)
}

fn project_heatmap(annual: &AgentUsageAnnualProjection) -> UsageHeatmapView {
    if annual.days.is_empty() {
        return UsageHeatmapView::default();
    }
    let start_weekday = annual
        .days
        .first()
        .and_then(|d| NaiveDate::parse_from_str(&d.label, "%Y-%m-%d").ok())
        .map(|d| d.weekday().num_days_from_monday() as usize)
        .unwrap_or(0);

    let mut max_tokens = 0_u64;
    let mut max_turns = 0_u64;
    let mut active_days = 0_usize;
    let mut prev_month: Option<u32> = None;

    let days: Vec<UsageHeatmapDayView> = annual
        .days
        .iter()
        .map(|day| {
            let tokens = day.total_tokens.value.unwrap_or(0);
            let turns = day.requests;
            max_tokens = max_tokens.max(tokens);
            max_turns = max_turns.max(turns);
            if tokens > 0 || turns > 0 {
                active_days += 1;
            }
            let month_label = NaiveDate::parse_from_str(&day.label, "%Y-%m-%d")
                .ok()
                .and_then(|d| {
                    let m = d.month();
                    if prev_month != Some(m) {
                        prev_month = Some(m);
                        Some(short_month_label(m))
                    } else {
                        None
                    }
                });
            UsageHeatmapDayView {
                date_label: day.label.clone(),
                month_label,
                tokens,
                turns,
                tokens_text: format_compact_number(tokens),
            }
        })
        .collect();

    UsageHeatmapView {
        start_weekday,
        days,
        max_tokens,
        max_turns,
        active_days,
    }
}

/// Fallback when the authority returns no `annual` projection: projects daily
/// `trend_buckets` (whose labels are `YYYY-MM-DD`) into heatmap cells.
fn project_heatmap_from_trend_buckets(buckets: &[AgentUsageTrendBucket]) -> UsageHeatmapView {
    let mut parsed: Vec<(NaiveDate, &AgentUsageTrendBucket)> = buckets
        .iter()
        .filter_map(|b| {
            NaiveDate::parse_from_str(b.label.trim(), "%Y-%m-%d")
                .ok()
                .map(|date| (date, b))
        })
        .collect();
    if parsed.is_empty() {
        return UsageHeatmapView::default();
    }
    parsed.sort_by_key(|(date, _)| *date);
    let start_weekday = parsed
        .first()
        .map(|(d, _)| d.weekday().num_days_from_monday() as usize)
        .unwrap_or(0);
    let mut max_tokens = 0_u64;
    let mut max_turns = 0_u64;
    let mut active_days = 0_usize;
    let mut prev_month: Option<u32> = None;

    let days: Vec<UsageHeatmapDayView> = parsed
        .into_iter()
        .map(|(date, b)| {
            let tokens = b.aggregate.total_tokens.value.unwrap_or(0);
            let turns = b.aggregate.requests;
            max_tokens = max_tokens.max(tokens);
            max_turns = max_turns.max(turns);
            if tokens > 0 || turns > 0 {
                active_days += 1;
            }
            let m = date.month();
            let month_label = if prev_month != Some(m) {
                prev_month = Some(m);
                Some(short_month_label(m))
            } else {
                None
            };
            UsageHeatmapDayView {
                date_label: b.label.clone(),
                month_label,
                tokens,
                turns,
                tokens_text: format_compact_number(tokens),
            }
        })
        .collect();

    UsageHeatmapView {
        start_weekday,
        days,
        max_tokens,
        max_turns,
        active_days,
    }
}

fn project_model_share(annual: &AgentUsageAnnualProjection) -> UsageModelShareView {
    let start = annual.days.len().saturating_sub(MOBILE_MODEL_SHARE_DAYS);
    let recent: &[AgentUsageAnnualDay] = &annual.days[start..];
    if recent.is_empty() {
        return UsageModelShareView::default();
    }

    let model_key = |m: &AgentUsageDailyModelUsage| -> String {
        m.model_id
            .clone()
            .unwrap_or_else(|| DEFAULT_MODEL_ID.to_string())
    };

    let mut totals = BTreeMap::<String, (String, u64, u64)>::new();
    for day in recent {
        for m in &day.models {
            let entry = totals
                .entry(model_key(m))
                .or_insert_with(|| (m.label.clone(), 0, 0));
            entry.1 = entry.1.saturating_add(m.total_tokens.value.unwrap_or(0));
            entry.2 = entry.2.saturating_add(m.requests);
        }
    }
    if totals.is_empty() {
        return UsageModelShareView::default();
    }

    let mut ranked: Vec<(String, String, u64, u64)> = totals
        .into_iter()
        .map(|(id, (label, tok, req))| (id, label, tok, req))
        .collect();
    ranked.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });

    let needs_other = ranked.len() > MOBILE_MODEL_SHARE_SERIES_LIMIT;
    let keep = if needs_other {
        MOBILE_MODEL_SHARE_SERIES_LIMIT - 1
    } else {
        ranked.len()
    };

    let sum_tokens: u64 = ranked.iter().map(|r| r.2).sum::<u64>().max(1);
    let sum_turns: u64 = ranked.iter().map(|r| r.3).sum::<u64>().max(1);

    let mut visible_ids = BTreeSet::new();
    let mut series: Vec<UsageModelShareSeriesView> = ranked
        .iter()
        .take(keep)
        .enumerate()
        .map(|(idx, (id, label, tok, req))| {
            visible_ids.insert(id.clone());
            UsageModelShareSeriesView {
                id: id.clone(),
                label: label.clone(),
                is_other: false,
                color_index: idx,
                total_tokens: *tok,
                total_turns: *req,
                tokens_share_pct: (*tok as f32 / sum_tokens as f32) * 100.0,
                turns_share_pct: (*req as f32 / sum_turns as f32) * 100.0,
            }
        })
        .collect();

    if needs_other {
        let other_tok: u64 = ranked.iter().skip(keep).map(|r| r.2).sum();
        let other_req: u64 = ranked.iter().skip(keep).map(|r| r.3).sum();
        series.push(UsageModelShareSeriesView {
            id: OTHER_MODELS_ID.to_string(),
            label: copy::text("Other", "其他", "其他").to_string(),
            is_other: true,
            color_index: 9,
            total_tokens: other_tok,
            total_turns: other_req,
            tokens_share_pct: (other_tok as f32 / sum_tokens as f32) * 100.0,
            turns_share_pct: (other_req as f32 / sum_turns as f32) * 100.0,
        });
    }

    let days: Vec<UsageModelShareDayView> = recent
        .iter()
        .map(|day| {
            let mut token_values = vec![0_u64; series.len()];
            let mut turn_values = vec![0_u64; series.len()];
            for m in &day.models {
                let key = model_key(m);
                let target_idx = if visible_ids.contains(&key) {
                    series.iter().position(|s| !s.is_other && s.id == key)
                } else {
                    series.iter().position(|s| s.is_other)
                };
                if let Some(si) = target_idx {
                    token_values[si] =
                        token_values[si].saturating_add(m.total_tokens.value.unwrap_or(0));
                    turn_values[si] = turn_values[si].saturating_add(m.requests);
                }
            }
            UsageModelShareDayView {
                date_label: day.label.clone(),
                short_label: shorten_bucket_label(&day.label),
                token_values,
                turn_values,
            }
        })
        .collect();

    UsageModelShareView { series, days }
}

fn project_ranked_entries(
    entries: &[AgentUsageRankedEntry],
    is_agent: bool,
) -> Vec<UsageRankedRowView> {
    let max_tokens = entries
        .iter()
        .map(|e| e.total_tokens)
        .max()
        .unwrap_or(0)
        .max(1);
    let sum_tokens: u64 = entries.iter().map(|e| e.total_tokens).sum::<u64>().max(1);

    entries
        .iter()
        .map(|e| {
            let ratio = e.total_tokens as f32 / max_tokens as f32;
            let share_pct = (e.total_tokens as f64 / sum_tokens as f64) * 100.0;
            let detail_text = format!(
                "{} {} · {} {} · {} {} · {} {}",
                copy::text("In", "入", "入"),
                format_compact_number(e.input_tokens),
                copy::text("Out", "出", "出"),
                format_compact_number(e.output_tokens),
                copy::text("Cache", "缓存", "快取"),
                format_compact_number(e.cached_tokens),
                format_compact_number(e.requests),
                copy::text("turns", "轮", "輪"),
            );
            UsageRankedRowView {
                id: e.id.clone(),
                label: e.label.clone(),
                secondary_label: e.secondary_label.clone(),
                total_text: format_compact_number(e.total_tokens),
                detail_text,
                share_ratio: ratio,
                share_text: format!("{share_pct:.1}%"),
                requests: e.requests,
                agent_brand: is_agent.then(|| e.id.clone()),
            }
        })
        .collect()
}

fn project_dimension_rows(rows: &[vibex_core::AgentUsageDimensionRow]) -> Vec<UsageRankedRowView> {
    let max_tokens = rows
        .iter()
        .filter_map(|r| r.aggregate.total_tokens.value)
        .max()
        .unwrap_or(0)
        .max(1);
    let sum_tokens: u64 = rows
        .iter()
        .filter_map(|r| r.aggregate.total_tokens.value)
        .sum::<u64>()
        .max(1);

    rows.iter()
        .map(|r| {
            let total = r.aggregate.total_tokens.value.unwrap_or(0);
            let input = r.aggregate.input_tokens.value.unwrap_or(0);
            let output = r.aggregate.output_tokens.value.unwrap_or(0);
            let cached = r.aggregate.cached_tokens.value.unwrap_or(0);
            let ratio = total as f32 / max_tokens as f32;
            let share_pct = (total as f64 / sum_tokens as f64) * 100.0;
            let detail_text = format!(
                "{} {} · {} {} · {} {} · {} {}",
                copy::text("In", "入", "入"),
                format_compact_number(input),
                copy::text("Out", "出", "出"),
                format_compact_number(output),
                copy::text("Cache", "缓存", "快取"),
                format_compact_number(cached),
                format_compact_number(r.aggregate.requests),
                copy::text("turns", "轮", "輪"),
            );
            UsageRankedRowView {
                id: r.id.clone(),
                label: r.label.clone(),
                secondary_label: None,
                total_text: format_compact_number(total),
                detail_text,
                share_ratio: ratio,
                share_text: format!("{share_pct:.1}%"),
                requests: r.aggregate.requests,
                agent_brand: None,
            }
        })
        .collect()
}

fn project_quota_card(q: &AgentSubscriptionQuota, now_ms: i64) -> UsageQuotaCardView {
    let (status_label, status_tone) = match q.status {
        AgentQuotaStatus::Available => (copy::text("Active", "可用", "可用"), UsageTone::Success),
        AgentQuotaStatus::LocalOnly => (
            copy::text("Local only", "仅本地", "僅本機"),
            UsageTone::Accent,
        ),
        AgentQuotaStatus::ApiKeyOnly => (
            copy::text("API key", "API 密钥", "API 金鑰"),
            UsageTone::Neutral,
        ),
        AgentQuotaStatus::Unauthenticated => (
            copy::text("Not signed in", "未登录", "未登入"),
            UsageTone::Neutral,
        ),
        AgentQuotaStatus::Unavailable => (
            copy::text("Unavailable", "不可用", "不可用"),
            UsageTone::Neutral,
        ),
        AgentQuotaStatus::Error => (copy::text("Error", "异常", "異常"), UsageTone::Danger),
    };
    let active = q.status.has_account_presence() || !q.windows.is_empty() || !q.balances.is_empty();

    let windows: Vec<UsageQuotaWindowView> = q
        .windows
        .iter()
        .map(|w| {
            let used = w.effective_used_percent().unwrap_or(0.0) as f32;
            let remaining = w
                .effective_remaining_percent()
                .unwrap_or(100.0 - used as f64)
                .clamp(0.0, 100.0) as f32;
            let tone = if w.unlimited {
                UsageTone::Success
            } else if remaining <= 15.0 {
                UsageTone::Danger
            } else if remaining <= 35.0 {
                UsageTone::Warning
            } else {
                UsageTone::Success
            };
            let remaining_text = if w.unlimited {
                copy::text("Unlimited", "不限量", "無上限").to_string()
            } else {
                copy::fill(
                    "{pct}% left",
                    "剩余 {pct}%",
                    "剩餘 {pct}%",
                    &[("pct", format!("{remaining:.0}"))],
                )
            };
            let reset_text = w
                .resets_at_ms
                .and_then(|ms| format_reset_countdown(ms, now_ms));
            UsageQuotaWindowView {
                label: w.label.clone(),
                used_percent: used,
                remaining_percent: remaining,
                remaining_text,
                reset_text,
                tone,
                unlimited: w.unlimited,
            }
        })
        .collect();

    let lowest_remaining_percent = windows
        .iter()
        .filter(|w| !w.unlimited)
        .map(|w| w.remaining_percent)
        .min_by(|a, b| a.total_cmp(b));

    let balances = q
        .balances
        .iter()
        .map(|b| UsageQuotaBalanceView {
            label: b.label.clone(),
            amount_text: format_balance(&b.currency, b.total),
        })
        .collect();

    UsageQuotaCardView {
        agent_id: q.agent_id.as_str().to_string(),
        agent_label: q.agent_label.clone(),
        status_label: status_label.to_string(),
        status_tone,
        active,
        lowest_remaining_percent,
        account_label: q.account_label.clone(),
        plan_label: q.plan_label.clone(),
        windows,
        balances,
        note: q.note.clone(),
    }
}

fn visible_output_without_thought(
    total: u64,
    input: u64,
    output: u64,
    cached: u64,
    thought: u64,
) -> u64 {
    if thought == 0 || output == 0 {
        return output;
    }
    let with_thought = input
        .saturating_add(output)
        .saturating_add(cached)
        .saturating_add(thought);
    if total > 0 && with_thought > total && output >= thought {
        output.saturating_sub(thought)
    } else {
        output
    }
}

fn shorten_bucket_label(raw: &str) -> String {
    if raw.len() == 10 && raw.as_bytes()[4] == b'-' && raw.as_bytes()[7] == b'-' {
        raw[5..].to_string()
    } else {
        raw.to_string()
    }
}

fn short_month_label(month: u32) -> String {
    match copy::language() {
        copy::Language::SimplifiedChinese
        | copy::Language::TraditionalChinese
        | copy::Language::Japanese => format!("{month}月"),
        copy::Language::Korean => format!("{month}월"),
        _ => match month {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "",
        }
        .to_string(),
    }
}

/// Formats the header date span without ever showing Unix epoch (`1970-01-01`)
/// when `AllTime` returns `start_at_ms == 0`.
fn format_effective_range(range: UsageRangeView, stats: &AgentUsageStatistics) -> String {
    let raw_start = stats.effective_range.start_at_ms;
    let raw_end = stats.effective_range.end_at_ms;

    let effective_start = if range == UsageRangeView::AllTime || raw_start < MIN_VALID_TIMESTAMP_MS
    {
        stats
            .trend_buckets
            .iter()
            .filter(|b| b.aggregate.requests > 0 && b.start_at_ms >= MIN_VALID_TIMESTAMP_MS)
            .map(|b| b.start_at_ms)
            .min()
            .or_else(|| {
                stats.annual.as_ref().and_then(|annual| {
                    annual
                        .days
                        .iter()
                        .filter(|d| d.requests > 0 && d.start_at_ms >= MIN_VALID_TIMESTAMP_MS)
                        .map(|d| d.start_at_ms)
                        .min()
                })
            })
    } else {
        Some(raw_start)
    };

    let effective_end = if raw_end >= MIN_VALID_TIMESTAMP_MS {
        Some(raw_end)
    } else {
        None
    };

    let (Some(start_ms), Some(end_ms)) = (effective_start, effective_end) else {
        return if range == UsageRangeView::AllTime {
            copy::text("All time", "全部时间", "全部時間").to_string()
        } else {
            String::new()
        };
    };

    let (Some(start), Some(end)) = (
        Local.timestamp_millis_opt(start_ms).single(),
        Local.timestamp_millis_opt(end_ms).single(),
    ) else {
        return String::new();
    };
    let s = start.date_naive();
    let e = end.date_naive();
    if s == e {
        format!("{:02}-{:02}", s.month(), s.day())
    } else if s.year() == e.year() {
        format!(
            "{:02}-{:02} ~ {:02}-{:02}",
            s.month(),
            s.day(),
            e.month(),
            e.day()
        )
    } else {
        format!("{} ~ {}", s.format("%Y-%m-%d"), e.format("%Y-%m-%d"))
    }
}

fn format_compact_number(value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.2}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.2}M", value as f64 / 1_000_000.0)
    } else if value >= 10_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else if value >= 1_000 {
        format!("{:.2}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn format_basis_points(bps: u32) -> String {
    format!("{:.1}%", (bps as f64 / 100.0).clamp(0.0, 100.0))
}

fn format_reset_countdown(resets_at_ms: i64, now_ms: i64) -> Option<String> {
    let diff_ms = resets_at_ms - now_ms;
    if diff_ms <= 0 {
        return None;
    }
    let total_mins = (diff_ms / 60_000).max(1);
    let days = total_mins / (60 * 24);
    let hours = (total_mins % (60 * 24)) / 60;
    let mins = total_mins % 60;
    let span = if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    };
    Some(copy::fill(
        "resets in {span}",
        "{span} 后重置",
        "{span} 後重設",
        &[("span", span)],
    ))
}

fn format_balance(currency: &str, amount: f64) -> String {
    let upper = currency.trim().to_ascii_uppercase();
    match upper.as_str() {
        "USD" | "$" => format!("${amount:.2}"),
        "CNY" | "RMB" | "¥" => format!("¥{amount:.2}"),
        "EUR" | "€" => format!("€{amount:.2}"),
        "" => format!("{amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentUsageAggregate, AgentUsageCacheHitRate, AgentUsageCoverageSummary,
        AgentUsageEffectiveRange, AgentUsageFilterOptions, AgentUsageMetricCoverage,
        AgentUsageMetricValue,
    };

    fn dummy_aggregate(requests: u64) -> AgentUsageAggregate {
        AgentUsageAggregate {
            requests,
            api_requests: None,
            api_requests_reported_turns: 0,
            total_tokens: AgentUsageMetricValue::unknown(requests),
            input_tokens: AgentUsageMetricValue::unknown(requests),
            output_tokens: AgentUsageMetricValue::unknown(requests),
            cached_tokens: AgentUsageMetricValue::unknown(requests),
            thought_tokens: AgentUsageMetricValue::unknown(requests),
            cached_write_tokens: AgentUsageMetricValue::unknown(requests),
            cache_hit_rate: AgentUsageCacheHitRate {
                basis_points: None,
                cached_read_tokens: 0,
                denominator_tokens: 0,
                eligible_requests: 0,
                total_requests: requests,
                coverage: AgentUsageMetricCoverage::Unknown,
            },
            coverage: AgentUsageCoverageSummary::default(),
            last_activity_at_ms: None,
        }
    }

    #[test]
    fn all_time_range_never_displays_epoch_1970() {
        copy::set_preference(copy::LanguagePreference::English);
        let stats = AgentUsageStatistics {
            generated_at_ms: 1_797_845_875_000,
            effective_range: AgentUsageEffectiveRange {
                start_at_ms: 0,
                end_at_ms: 1_797_845_875_000,
                bucket_kind: "day".to_string(),
            },
            totals: dummy_aggregate(0),
            trend_buckets: Vec::new(),
            dimension_rows: Vec::new(),
            filter_options: AgentUsageFilterOptions::default(),
            annual: None,
            breakdowns: None,
        };
        let label = format_effective_range(UsageRangeView::AllTime, &stats);
        assert!(
            !label.contains("1970"),
            "AllTime range subtitle must never show 1970 epoch date, got `{label}`"
        );
        assert!(!label.is_empty());
    }
}
