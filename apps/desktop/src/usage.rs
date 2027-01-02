//! Desktop Usage Statistics (`用量统计`) Native Shell (`nsh`) host.
//!
//! Mounts [`vibex_usage_ui::UsageDashboardRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, pushing dirty-gated immutable [`UsageSnapshot`]
//! updates (with `Arc`-shared payloads) over a typed [`UsageBridge`] and
//! executing [`UsageCommand`] actions against [`BackendFacade`].
//!
//! All legacy GPUI Kit Usage Statistics views, tables, dropdowns, and plot
//! renderers have been removed.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_channel::mpsc::unbounded;
use futures_util::{StreamExt as _, stream::FuturesUnordered};
use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Task, Window, div,
};
use gpui_component::ActiveTheme as _;
use vibex_backend::BackendFacade;
use vibex_core::{
    AgentId, AgentSubscriptionQuota, AgentUsageAggregate, AgentUsageAnnualDay,
    AgentUsageAnnualProjection, AgentUsageBreakdowns, AgentUsageCacheHitRate,
    AgentUsageCoverageSummary, AgentUsageDailyModelUsage, AgentUsageDimension,
    AgentUsageDimensionRow, AgentUsageEffectiveRange, AgentUsageFilterOption,
    AgentUsageFilterOptions, AgentUsageMetricCoverage, AgentUsageMetricValue, AgentUsageRange,
    AgentUsageRankedEntry, AgentUsageSortDirection, AgentUsageSortMetric, AgentUsageStatistics,
    AgentUsageStatisticsRequest, AgentUsageTrendBucket, AgentUsageWeekdayHourCell, ProjectId,
    VibexSessionId, unix_timestamp_ms,
};
use vibex_usage_ui::{
    UsageAppearance, UsageBridge, UsageCommand, UsageDashboardRoot, UsageFilterKind, UsageLocale,
    UsageSnapshot, UsageThemePalette,
};

use crate::locale;
use crate::nsh_host::{
    NshHostEnv, build_nsh_theme_palette, current_nsh_appearance, hsla_to_theme_rgba, mount_nsh_view,
};

/// Re-exported for the Composer's compact GPUI hover popover (`usage_hover.rs`),
/// context map (`context_map.rs`), and generation status pill (`app.rs`).
pub(crate) use vibex_usage_ui::format::{
    uncached_input_tokens_without_cache_double_count,
    visible_output_tokens_without_thought_double_count,
};

/// Trailing debounce applied to background `UsageInvalidated` telemetry bursts
/// so live agent turns coalesce instead of starving interactive range/filter
/// switches.
const USAGE_INVALIDATION_DEBOUNCE: Duration = Duration::from_secs(2);

/// Maximum time a multi-instance refresh waits for all non-degraded backends
/// before publishing the results collected so far.
///
/// Healthy local and remote runtimes normally finish well within this window,
/// so switching ranges, filters, dimensions, or sorts commits ONE merged
/// snapshot without flashing partial local-only data first. If a remote peer
/// is stalled or slow, the dashboard still updates promptly instead of hanging
/// for 10+ seconds.
const MULTI_INSTANCE_COALESCE_WINDOW: Duration = Duration::from_millis(1_500);

/// Maximum time to keep waiting in the background for a slow backend after the
/// initial coalesced commit so a slow-but-alive remote can still merge in
/// without holding tasks open for the 120-second `LongRunning` RPC window.
const MULTI_INSTANCE_LATE_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a backend that missed [`MULTI_INSTANCE_COALESCE_WINDOW`] or failed
/// stays excluded from the blocking coalesce barrier on subsequent switches.
/// Returning within the coalesce window immediately promotes it back to healthy.
const SLOW_BACKEND_COOLDOWN: Duration = Duration::from_secs(60);

struct UsageNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<UsageBridge>,
    env: NshHostEnv,
    last_snapshot: Arc<UsageSnapshot>,
    _command_task: Task<()>,
}

/// Identifies one runtime backend bound to [`UsageView`] so repeated opens
/// with the same live runtime(s) reuse cached statistics without flashing the
/// loading skeleton.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageBackendKey {
    pub runtime_id: String,
    pub instance_token: usize,
}

impl UsageBackendKey {
    pub fn new(runtime_id: impl Into<String>, instance_token: usize) -> Self {
        Self {
            runtime_id: runtime_id.into(),
            instance_token,
        }
    }
}

pub struct UsageView {
    backends: Vec<BackendFacade>,
    backend_keys: Vec<UsageBackendKey>,
    today_backends: Vec<BackendFacade>,
    today_backend_keys: Vec<UsageBackendKey>,
    slow_backends: HashMap<usize, Instant>,
    request: AgentUsageStatisticsRequest,
    statistics: Option<Arc<AgentUsageStatistics>>,
    today_statistics: Option<Arc<AgentUsageStatistics>>,
    today_loading: bool,
    today_stale: bool,
    today_date: Option<chrono::NaiveDate>,
    today_generation: u64,
    today_refresh_task: Option<Task<()>>,
    loading: bool,
    stale: bool,
    error: Option<(String, String)>,
    subscription_quotas: Arc<[AgentSubscriptionQuota]>,
    quotas_loading: bool,
    quotas_loaded: bool,
    quotas_error: Option<String>,
    snapshot_now_ms: i64,
    snapshot_dirty: bool,
    quota_generation: u64,
    quota_task: Option<Task<()>>,
    generation: u64,
    enter_seq: u64,
    page_visible: bool,
    refresh_task: Option<Task<()>>,
    pending_invalidation_refresh: bool,
    invalidation_debounce_task: Option<Task<()>>,
    nsh_host: Option<UsageNshHostState>,
}

impl Default for UsageView {
    fn default() -> Self {
        Self::new()
    }
}

impl UsageView {
    pub fn new() -> Self {
        Self {
            backends: Vec::new(),
            backend_keys: Vec::new(),
            today_backends: Vec::new(),
            today_backend_keys: Vec::new(),
            slow_backends: HashMap::new(),
            request: AgentUsageStatisticsRequest::default(),
            statistics: None,
            today_statistics: None,
            today_loading: false,
            today_stale: true,
            today_date: None,
            today_generation: 0,
            today_refresh_task: None,
            loading: false,
            stale: false,
            error: None,
            subscription_quotas: Arc::from([]),
            quotas_loading: false,
            quotas_loaded: false,
            quotas_error: None,
            snapshot_now_ms: unix_timestamp_ms(),
            snapshot_dirty: true,
            quota_generation: 0,
            quota_task: None,
            generation: 0,
            enter_seq: 0,
            page_visible: true,
            refresh_task: None,
            pending_invalidation_refresh: false,
            invalidation_debounce_task: None,
            nsh_host: None,
        }
    }

    pub fn set_backend(&mut self, backend: BackendFacade, cx: &mut Context<Self>) {
        self.set_backends(vec![backend], cx);
    }

    /// Returns the independent unfiltered Today (`AgentUsageRange::Today`)
    /// usage snapshot used by the quick control panel, unaffected by range,
    /// host, or dimension filters changed inside Usage Statistics.
    pub(crate) fn cached_today_statistics(&self) -> Option<Arc<AgentUsageStatistics>> {
        let today = chrono::Local::now().date_naive();
        if self.today_date == Some(today) {
            self.today_statistics.clone()
        } else {
            None
        }
    }

    pub(crate) fn cached_subscription_quotas(&self) -> Arc<[AgentSubscriptionQuota]> {
        self.subscription_quotas.clone()
    }

    /// Synchronizes the backend list used for independent Today usage tracking
    /// (typically all connected local + remote runtimes).
    pub(crate) fn sync_today_backends(
        &mut self,
        bindings: Vec<(UsageBackendKey, BackendFacade)>,
        cx: &mut Context<Self>,
    ) {
        if bindings.is_empty() {
            if !self.today_backends.is_empty() || !self.today_backend_keys.is_empty() {
                self.today_backends.clear();
                self.today_backend_keys.clear();
                self.today_statistics = None;
                self.today_loading = false;
                self.today_stale = true;
                self.today_date = None;
                self.today_generation = self.today_generation.saturating_add(1);
                self.today_refresh_task = None;
            }
            return;
        }
        let mut next_keys = Vec::with_capacity(bindings.len());
        let mut next_backends = Vec::with_capacity(bindings.len());
        for (key, backend) in bindings {
            next_keys.push(key);
            next_backends.push(backend);
        }
        if !self.today_backends.is_empty() && self.today_backend_keys == next_keys {
            self.today_backends = next_backends;
            self.ensure_today_statistics_fresh(cx);
            return;
        }
        self.today_backend_keys = next_keys;
        self.today_backends = next_backends;
        self.today_statistics = None;
        self.today_stale = true;
        self.today_date = None;
        self.refresh_today_statistics(cx);
    }

    /// Triggers an async Today-only statistics refresh when missing, invalidated
    /// by a recent agent turn, or after local midnight rollover. Cheap no-op
    /// when Today's cache is already fresh or a refresh is in flight.
    pub(crate) fn ensure_today_statistics_fresh(&mut self, cx: &mut Context<Self>) {
        if self.today_loading {
            return;
        }
        let today = chrono::Local::now().date_naive();
        if self.today_statistics.is_none() || self.today_stale || self.today_date != Some(today) {
            self.refresh_today_statistics(cx);
        }
    }

    pub(crate) fn refresh_today_statistics(&mut self, cx: &mut Context<Self>) {
        let backends = if !self.today_backends.is_empty() {
            self.today_backends.clone()
        } else {
            self.backends.clone()
        };
        if backends.is_empty() {
            return;
        }
        self.today_generation = self.today_generation.saturating_add(1);
        let generation = self.today_generation;
        self.today_loading = true;
        let query_date = chrono::Local::now().date_naive();
        let request = AgentUsageStatisticsRequest {
            range: AgentUsageRange::Today,
            ..Default::default()
        };
        let sort_metric = request.sort_metric;
        let sort_direction = request.sort_direction;
        let entity = cx.weak_entity();
        if backends.len() == 1 {
            let backend = backends.into_iter().next().expect("single backend");
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .agent()
                    .usage_statistics(request)
                    .await
                    .map_err(|error| (error.code, error.message))
            });
            self.today_refresh_task = Some(cx.spawn(async move |_, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.today_generation != generation {
                        return;
                    }
                    this.today_loading = false;
                    if let Ok(Ok(statistics)) = outcome {
                        this.today_statistics = Some(Arc::new(statistics));
                        this.today_date = Some(query_date);
                        this.today_stale = false;
                        cx.notify();
                    }
                });
            }));
        } else {
            let (tx, mut rx) = unbounded();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                let backend_count = backends.len();
                run_multi_backend_usage_fanout(
                    backend_count,
                    HashSet::new(),
                    sort_metric,
                    sort_direction,
                    MULTI_INSTANCE_COALESCE_WINDOW,
                    MULTI_INSTANCE_LATE_TIMEOUT,
                    move |idx| {
                        let backend = backends[idx].clone();
                        let req = request.clone();
                        async move {
                            backend
                                .agent()
                                .usage_statistics(req)
                                .await
                                .map_err(|error| (error.code, error.message))
                        }
                    },
                    tx,
                )
                .await;
            });
            self.today_refresh_task = Some(cx.spawn(async move |_, cx| {
                while let Some(update) = rx.next().await {
                    let keep_going = entity.update(cx, |this, cx| {
                        if this.today_generation != generation {
                            return false;
                        }
                        match update {
                            UsageFanoutUpdate::Snapshot { statistics, .. } => {
                                this.today_statistics = Some(statistics);
                                this.today_date = Some(query_date);
                                this.today_loading = false;
                                this.today_stale = false;
                                cx.notify();
                            }
                            UsageFanoutUpdate::Failed { .. }
                            | UsageFanoutUpdate::TailSettled { .. } => {
                                this.today_loading = false;
                            }
                        }
                        true
                    });
                    if !matches!(keep_going, Ok(true)) {
                        return;
                    }
                }
                let _ = runner.await;
                let _ = entity.update(cx, |this, _| {
                    if this.today_generation == generation {
                        this.today_loading = false;
                    }
                });
            }));
        }
    }

    pub fn set_backends(&mut self, backends: Vec<BackendFacade>, cx: &mut Context<Self>) {
        self.backend_keys.clear();
        self.set_backends_inner(backends, cx);
    }

    /// Synchronizes the bound runtime backends while preserving already-loaded
    /// statistics and quotas whenever the runtime set and live instances are
    /// unchanged. Avoids clearing cached data and flashing the loading skeleton
    /// every time the user reopens Usage Statistics.
    pub fn sync_backends(
        &mut self,
        bindings: Vec<(UsageBackendKey, BackendFacade)>,
        cx: &mut Context<Self>,
    ) {
        if bindings.is_empty() {
            if !self.backends.is_empty() || !self.backend_keys.is_empty() {
                self.clear_backend(cx);
            }
            return;
        }
        let mut next_keys = Vec::with_capacity(bindings.len());
        let mut next_backends = Vec::with_capacity(bindings.len());
        for (key, backend) in bindings {
            next_keys.push(key);
            next_backends.push(backend);
        }
        if !self.backends.is_empty() && self.backend_keys == next_keys {
            self.backends = next_backends;
            return;
        }
        self.backend_keys = next_keys;
        self.set_backends_inner(next_backends, cx);
    }

    fn set_backends_inner(&mut self, backends: Vec<BackendFacade>, cx: &mut Context<Self>) {
        if backends.is_empty() {
            self.clear_backend(cx);
            return;
        }
        if self.backends.len() != backends.len() {
            self.slow_backends.clear();
        }
        self.backends = backends;
        self.statistics = None;
        self.loading = true;
        self.stale = false;
        self.error = None;
        self.subscription_quotas = Arc::from([]);
        self.quotas_loading = true;
        self.quotas_loaded = false;
        self.quotas_error = None;
        self.generation = self.generation.saturating_add(1);
        self.refresh_task = None;
        self.quota_generation = self.quota_generation.saturating_add(1);
        self.quota_task = None;
        self.mark_dirty();
        self.push_snapshot_if_mounted(cx);
        cx.notify();
        self.refresh(cx);
        if self.today_backends.is_empty() {
            self.today_stale = true;
            self.refresh_today_statistics(cx);
        }
        self.refresh_quotas(false, cx);
    }

    pub fn clear_backend(&mut self, cx: &mut Context<Self>) {
        self.backends.clear();
        self.backend_keys.clear();
        self.today_backends.clear();
        self.today_backend_keys.clear();
        self.slow_backends.clear();
        self.statistics = None;
        self.today_statistics = None;
        self.today_loading = false;
        self.today_stale = true;
        self.today_date = None;
        self.today_generation = self.today_generation.saturating_add(1);
        self.today_refresh_task = None;
        self.loading = false;
        self.stale = false;
        self.error = None;
        self.subscription_quotas = Arc::from([]);
        self.quotas_loading = false;
        self.quotas_loaded = false;
        self.quotas_error = None;
        self.quota_generation = self.quota_generation.saturating_add(1);
        self.quota_task = None;
        self.generation = self.generation.saturating_add(1);
        self.refresh_task = None;
        self.pending_invalidation_refresh = false;
        self.invalidation_debounce_task = None;
        self.mark_dirty();
        self.push_snapshot_if_mounted(cx);
        cx.notify();
    }

    pub fn set_page_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.page_visible == visible {
            return;
        }
        self.page_visible = visible;
        if self.nsh_host.is_some() {
            self.mark_dirty();
            self.push_snapshot_if_mounted(cx);
        }
    }

    pub fn prepare_page_enter(&mut self) {
        self.page_visible = true;
        self.enter_seq = self.enter_seq.saturating_add(1);
        self.mark_dirty();
    }

    pub fn trigger_page_enter(&mut self, cx: &mut Context<Self>) {
        self.prepare_page_enter();
        self.push_snapshot_if_mounted(cx);
        cx.notify();
    }

    pub fn set_session_filter(&mut self, session_filter: Option<VibexSessionId>) {
        let next_sessions = session_filter.into_iter().collect::<Vec<_>>();
        if self.request.session_ids != next_sessions {
            self.request.session_ids = next_sessions;
            self.stale = true;
            self.mark_dirty();
        }
    }

    pub fn activate(&mut self, session_filter: Option<VibexSessionId>, cx: &mut Context<Self>) {
        let next_sessions = session_filter.into_iter().collect::<Vec<_>>();
        let filter_changed = self.request.session_ids != next_sessions;
        if filter_changed {
            self.request.session_ids = next_sessions;
        }
        self.mark_dirty();
        if filter_changed || (!self.loading && (self.statistics.is_none() || self.stale)) {
            self.refresh(cx);
        } else {
            self.push_snapshot_if_mounted(cx);
            cx.notify();
        }
        if !self.quotas_loaded && !self.quotas_loading {
            self.refresh_quotas(false, cx);
        }
    }

    pub fn invalidate(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.stale = true;
        self.today_stale = true;
        self.mark_dirty();
        if !visible {
            self.pending_invalidation_refresh = false;
            self.invalidation_debounce_task = None;
            self.push_snapshot_if_mounted(cx);
            cx.notify();
            return;
        }
        // Never cancel an in-flight refresh (such as an interactive time-range
        // or filter switch) when live agent usage telemetry arrives. Queue one
        // debounced follow-up refresh instead so interactive switches finish
        // immediately without starvation.
        self.pending_invalidation_refresh = true;
        if self.loading {
            self.push_snapshot_if_mounted(cx);
            cx.notify();
            return;
        }
        self.schedule_invalidation_refresh(cx);
        self.push_snapshot_if_mounted(cx);
        cx.notify();
    }

    fn schedule_invalidation_refresh(&mut self, cx: &mut Context<Self>) {
        if self.invalidation_debounce_task.is_some() || self.backends.is_empty() {
            return;
        }
        let entity = cx.weak_entity();
        self.invalidation_debounce_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(USAGE_INVALIDATION_DEBOUNCE)
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.invalidation_debounce_task = None;
                if this.pending_invalidation_refresh && !this.loading {
                    this.pending_invalidation_refresh = false;
                    this.refresh(cx);
                }
            });
        }));
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn refresh_quotas(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backends.first().cloned() else {
            return;
        };
        self.quota_generation = self.quota_generation.saturating_add(1);
        let generation = self.quota_generation;
        self.quotas_loading = true;
        self.quotas_error = None;
        self.mark_dirty();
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
                        this.subscription_quotas = Arc::from(list.items);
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
                this.mark_dirty();
                this.push_snapshot_if_mounted(cx);
                cx.notify();
            });
        }));
        self.push_snapshot_if_mounted(cx);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending_invalidation_refresh = false;
        self.invalidation_debounce_task = None;
        self.mark_dirty();
        if self.backends.is_empty() {
            self.push_snapshot_if_mounted(cx);
            cx.notify();
            return;
        }
        let backends = self.backends.clone();
        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.loading = true;
        self.stale = self.statistics.is_some();
        self.error = None;
        let request = self.request.clone();
        let sort_metric = request.sort_metric;
        let sort_direction = request.sort_direction;
        let entity = cx.weak_entity();
        if backends.len() == 1 {
            let backend = backends.into_iter().next().expect("single backend");
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .agent()
                    .usage_statistics(request)
                    .await
                    .map_err(|error| (error.code, error.message))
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
                            this.statistics = Some(Arc::new(statistics));
                            this.stale = false;
                            this.error = None;
                        }
                        Ok(Err(error)) => {
                            this.error = Some(error);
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
                    if this.pending_invalidation_refresh {
                        this.schedule_invalidation_refresh(cx);
                    }
                    this.mark_dirty();
                    this.push_snapshot_if_mounted(cx);
                    cx.notify();
                });
            }));
        } else {
            let now = Instant::now();
            self.slow_backends.retain(|_, expires_at| *expires_at > now);
            let initial_slow: HashSet<usize> = self.slow_backends.keys().copied().collect();
            let (tx, mut rx) = unbounded();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                let backend_count = backends.len();
                run_multi_backend_usage_fanout(
                    backend_count,
                    initial_slow,
                    sort_metric,
                    sort_direction,
                    MULTI_INSTANCE_COALESCE_WINDOW,
                    MULTI_INSTANCE_LATE_TIMEOUT,
                    move |idx| {
                        let backend = backends[idx].clone();
                        let req = request.clone();
                        async move {
                            backend
                                .agent()
                                .usage_statistics(req)
                                .await
                                .map_err(|error| (error.code, error.message))
                        }
                    },
                    tx,
                )
                .await;
            });
            self.refresh_task = Some(cx.spawn(async move |_, cx| {
                let mut published_any = false;
                while let Some(update) = rx.next().await {
                    let keep_going = entity.update(cx, |this, cx| {
                        if this.generation != generation {
                            return false;
                        }
                        match update {
                            UsageFanoutUpdate::Snapshot {
                                statistics,
                                newly_slow,
                                fast_ok,
                            } => {
                                published_any = true;
                                this.update_slow_backends(&fast_ok, &newly_slow);
                                this.statistics = Some(statistics);
                                this.loading = false;
                                this.stale = false;
                                this.error = None;
                                if this.pending_invalidation_refresh {
                                    this.schedule_invalidation_refresh(cx);
                                }
                                this.mark_dirty();
                                this.push_snapshot_if_mounted(cx);
                                cx.notify();
                            }
                            UsageFanoutUpdate::Failed { error, newly_slow } => {
                                this.update_slow_backends(&[], &newly_slow);
                                this.loading = false;
                                this.error = Some(error);
                                this.stale = this.statistics.is_some();
                                if this.pending_invalidation_refresh {
                                    this.schedule_invalidation_refresh(cx);
                                }
                                this.mark_dirty();
                                this.push_snapshot_if_mounted(cx);
                                cx.notify();
                            }
                            UsageFanoutUpdate::TailSettled { newly_slow } => {
                                this.update_slow_backends(&[], &newly_slow);
                                if this.loading {
                                    this.loading = false;
                                    this.mark_dirty();
                                    this.push_snapshot_if_mounted(cx);
                                    cx.notify();
                                }
                                if this.pending_invalidation_refresh {
                                    this.schedule_invalidation_refresh(cx);
                                }
                            }
                        }
                        true
                    });
                    if !matches!(keep_going, Ok(true)) {
                        return;
                    }
                }

                let runner_outcome = runner.await;
                if let Err(error) = runner_outcome
                    && !published_any
                {
                    let _ = entity.update(cx, |this, cx| {
                        if this.generation != generation {
                            return;
                        }
                        this.loading = false;
                        this.error = Some((
                            "agent_usage_refresh_task_failed".to_string(),
                            error.to_string(),
                        ));
                        this.stale = this.statistics.is_some();
                        if this.pending_invalidation_refresh {
                            this.schedule_invalidation_refresh(cx);
                        }
                        this.mark_dirty();
                        this.push_snapshot_if_mounted(cx);
                        cx.notify();
                    });
                }
            }));
        }
        self.push_snapshot_if_mounted(cx);
        cx.notify();
    }

    fn update_slow_backends(&mut self, fast_ok: &[usize], newly_slow: &[usize]) {
        let now = Instant::now();
        self.slow_backends.retain(|_, expires_at| *expires_at > now);
        for &idx in fast_ok {
            self.slow_backends.remove(&idx);
        }
        let expires_at = now + SLOW_BACKEND_COOLDOWN;
        for &idx in newly_slow {
            self.slow_backends.insert(idx, expires_at);
        }
    }

    fn mark_dirty(&mut self) {
        self.snapshot_dirty = true;
        self.snapshot_now_ms = unix_timestamp_ms();
    }

    fn push_snapshot_if_mounted(&mut self, cx: &mut Context<Self>) {
        if self.nsh_host.is_none() {
            return;
        }
        let reduced_motion = crate::motion::reduced_motion(cx);
        let usage_locale = UsageLocale::from_shared(locale::shared_locale());
        let appearance = self.current_appearance(reduced_motion, cx);
        let current_rev = self
            .nsh_host
            .as_ref()
            .map(|h| h.last_snapshot.revision)
            .unwrap_or(1);
        let mut next_snapshot = self.build_snapshot(current_rev, usage_locale, appearance, cx);
        if let Some(host) = self.nsh_host.as_mut() {
            host.bridge.set_reduced_motion(reduced_motion);
            if next_snapshot != *host.last_snapshot {
                next_snapshot.revision = host.env.next_revision();
                let shared = Arc::new(next_snapshot);
                host.bridge.push_snapshot(Arc::clone(&shared));
                host.last_snapshot = shared;
            }
        }
        self.snapshot_dirty = false;
    }

    fn choose_range(&mut self, range: AgentUsageRange, cx: &mut Context<Self>) {
        let clears_custom = range != AgentUsageRange::Custom
            && (self.request.custom_start_date.is_some() || self.request.custom_end_date.is_some());
        if self.request.range != range || clears_custom {
            self.request.range = range;
            if range != AgentUsageRange::Custom {
                self.request.custom_start_date = None;
                self.request.custom_end_date = None;
            }
            self.refresh(cx);
        }
    }

    fn choose_custom_range(
        &mut self,
        start_date: String,
        end_date: String,
        cx: &mut Context<Self>,
    ) {
        let start = start_date.trim().to_string();
        let end = end_date.trim().to_string();
        if start.is_empty() || end.is_empty() {
            return;
        }
        let next_start = Some(start);
        let next_end = Some(end);
        if self.request.range != AgentUsageRange::Custom
            || self.request.custom_start_date != next_start
            || self.request.custom_end_date != next_end
        {
            self.request.range = AgentUsageRange::Custom;
            self.request.custom_start_date = next_start;
            self.request.custom_end_date = next_end;
            self.refresh(cx);
        }
    }

    fn choose_dimension(&mut self, dimension: AgentUsageDimension, cx: &mut Context<Self>) {
        if self.request.dimension != dimension {
            self.request.dimension = dimension;
            self.refresh(cx);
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
        let changed = match kind {
            UsageFilterKind::Agent => {
                let had = !self.request.agent_ids.is_empty();
                self.request.agent_ids.clear();
                had
            }
            UsageFilterKind::Project => {
                let had = !self.request.project_ids.is_empty();
                self.request.project_ids.clear();
                had
            }
            UsageFilterKind::ModelSource => {
                let had = !self.request.auth_source_ids.is_empty();
                self.request.auth_source_ids.clear();
                had
            }
            UsageFilterKind::Model => {
                let had = !self.request.model_ids.is_empty();
                self.request.model_ids.clear();
                had
            }
            UsageFilterKind::Session => {
                let had = !self.request.session_ids.is_empty();
                self.request.session_ids.clear();
                had
            }
        };
        if changed {
            self.refresh(cx);
        }
    }

    fn clear_all_filters(&mut self, cx: &mut Context<Self>) {
        let had_any = !self.request.agent_ids.is_empty()
            || !self.request.project_ids.is_empty()
            || !self.request.auth_source_ids.is_empty()
            || !self.request.model_ids.is_empty()
            || !self.request.session_ids.is_empty();
        if had_any {
            self.request.agent_ids.clear();
            self.request.project_ids.clear();
            self.request.auth_source_ids.clear();
            self.request.model_ids.clear();
            self.request.session_ids.clear();
            self.refresh(cx);
        }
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

    fn handle_nsh_command(&mut self, cmd: UsageCommand, cx: &mut Context<Self>) {
        match cmd {
            UsageCommand::ChooseRange(range) => self.choose_range(range, cx),
            UsageCommand::ChooseCustomRange {
                start_date,
                end_date,
            } => self.choose_custom_range(start_date, end_date, cx),
            UsageCommand::ChooseDimension(dim) => self.choose_dimension(dim, cx),
            UsageCommand::ToggleFilter { kind, id } => self.toggle_filter(kind, id, cx),
            UsageCommand::ClearFilter(kind) => self.clear_filter(kind, cx),
            UsageCommand::ClearAllFilters => self.clear_all_filters(cx),
            UsageCommand::ApplyTableSort { metric, direction } => {
                self.apply_table_sort(metric, direction, cx);
            }
            UsageCommand::RefreshAll => {
                self.slow_backends.clear();
                self.refresh(cx);
                self.refresh_quotas(true, cx);
            }
            UsageCommand::RefreshQuotas { force } => {
                self.refresh_quotas(force, cx);
            }
            UsageCommand::DismissError => {
                if self.error.take().is_some() {
                    self.mark_dirty();
                    self.push_snapshot_if_mounted(cx);
                    cx.notify();
                }
            }
        }
    }

    fn current_appearance(&self, reduced_motion: bool, cx: &Context<Self>) -> UsageAppearance {
        current_nsh_appearance(reduced_motion, cx)
    }

    fn build_snapshot(
        &self,
        revision: u64,
        locale: UsageLocale,
        appearance: UsageAppearance,
        cx: &Context<Self>,
    ) -> UsageSnapshot {
        let is_dark = cx.theme().is_dark();
        UsageSnapshot {
            revision,
            enter_seq: self.enter_seq,
            page_visible: self.page_visible,
            locale,
            dark_mode: is_dark,
            theme_palette: Some(build_usage_theme_palette(cx)),
            appearance,
            now_ms: self.snapshot_now_ms,
            has_backend: !self.backends.is_empty(),
            request: self.request.clone(),
            statistics: self.statistics.clone(),
            loading: self.loading,
            stale: self.stale,
            error: self.error.clone(),
            subscription_quotas: self.subscription_quotas.clone(),
            quotas_loading: self.quotas_loading,
            quotas_loaded: self.quotas_loaded,
            quotas_error: self.quotas_error.clone(),
        }
    }

    pub(crate) fn stop_nsh_host(&mut self, cx: &mut Context<Self>) {
        if let Some(old_host) = self.nsh_host.take() {
            old_host.nsh_view.read(cx).stop();
        }
        self.snapshot_dirty = true;
    }

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page_visible = true;
        // Recreate the embedded NSH host if the backing GPUI window changed
        // (e.g. close-to-tray restore) or GPUI's TextSystem loaded new fonts.
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.env.needs_host_reset(window, cx))
            && let Some(old_host) = self.nsh_host.take()
        {
            old_host.nsh_view.read(cx).stop();
        }

        let reduced_motion = crate::motion::reduced_motion(cx);
        let usage_locale = UsageLocale::from_shared(locale::shared_locale());
        let appearance = self.current_appearance(reduced_motion, cx);

        if self.nsh_host.is_none() {
            let initial = Arc::new(self.build_snapshot(1, usage_locale, appearance, cx));
            let (bridge, mut command_rx) = UsageBridge::new(Arc::clone(&initial));
            bridge.set_reduced_motion(reduced_motion);

            let (nsh_view, env) = mount_nsh_view::<UsageDashboardRoot, _, _>(
                "ai.vibex.usage",
                bridge.clone(),
                reduced_motion,
                false,
                window,
                cx,
            );

            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let alive = this.update(cx, |this, cx| {
                        this.handle_nsh_command(cmd, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });

            self.snapshot_dirty = false;
            self.nsh_host = Some(UsageNshHostState {
                nsh_view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
        } else {
            let mut env_changed = false;
            if let Some(host) = self.nsh_host.as_mut() {
                host.bridge.set_reduced_motion(reduced_motion);
                env_changed = host.env.sync(&host.nsh_view, reduced_motion, cx);
            }

            if self.snapshot_dirty || env_changed {
                let current_rev = self
                    .nsh_host
                    .as_ref()
                    .map(|h| h.last_snapshot.revision)
                    .unwrap_or(1);
                let mut next_snapshot =
                    self.build_snapshot(current_rev, usage_locale, appearance, cx);
                if let Some(host) = self.nsh_host.as_mut()
                    && (env_changed || next_snapshot != *host.last_snapshot)
                {
                    next_snapshot.revision = host.env.next_revision();
                    let shared = Arc::new(next_snapshot);
                    host.bridge.push_snapshot(Arc::clone(&shared));
                    host.last_snapshot = shared;
                }
                self.snapshot_dirty = false;
            }
        }
    }
}

impl Render for UsageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let nsh_view = self
            .nsh_host
            .as_ref()
            .expect("usage nsh_host initialized")
            .nsh_view
            .clone();

        div()
            .id("usage-statistics-view")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(nsh_view.cached(gpui::StyleRefinement::default().size_full()))
    }
}

// ---------------------------------------------------------------------------
// Theme, Locale & Filter Helpers
// ---------------------------------------------------------------------------

fn toggle_typed<T: PartialEq>(items: &mut Vec<T>, value: T) {
    if let Some(index) = items.iter().position(|item| item == &value) {
        items.remove(index);
    } else {
        items.push(value);
    }
}

fn build_usage_theme_palette<T>(cx: &Context<T>) -> UsageThemePalette {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let p = build_nsh_theme_palette(cx);

    let chart_series = [p.chart_1, p.chart_2, p.chart_3, p.chart_4, p.chart_5];

    let chart_categories = [
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-1", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-2", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-3", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-4", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-5", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-6", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-7", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-8", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-9", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-10", is_dark)),
    ];

    UsageThemePalette {
        dark: p.dark,
        canvas_bg: p.canvas_bg,
        surface_card: p.surface_card,
        surface_tile: p.surface_tile,
        surface_elevated: p.surface_elevated,
        surface_subtle: p.surface_subtle,
        surface_hover: p.surface_hover,
        surface_active: p.surface_active,
        pill_track: p.pill_track,
        input_bg: p.input_bg,
        border: hsla_to_theme_rgba(t.border),
        border_subtle: hsla_to_theme_rgba(t.border.opacity(0.60)),
        border_strong: hsla_to_theme_rgba(t.foreground.opacity(if is_dark { 0.24 } else { 0.22 })),
        fg: p.fg,
        fg_secondary: p.fg_secondary,
        fg_muted: p.fg_muted,
        primary: p.primary,
        primary_fg: p.primary_fg,
        info: p.info,
        success: p.success,
        warning: p.warning,
        danger: p.danger,
        chart_grid: hsla_to_theme_rgba(t.chart_grid),
        chart_series,
        chart_categories,
    }
}

#[derive(Debug)]
enum UsageFanoutUpdate {
    Snapshot {
        statistics: Arc<AgentUsageStatistics>,
        newly_slow: Vec<usize>,
        fast_ok: Vec<usize>,
    },
    Failed {
        error: (String, String),
        newly_slow: Vec<usize>,
    },
    TailSettled {
        newly_slow: Vec<usize>,
    },
}

/// Fans out a multi-instance usage query across `0..backend_count`, coalescing
/// all healthy backends into a single atomic snapshot before publishing while
/// bounding how long stalled/slow remote peers can delay interactive switches.
///
/// - Backends not in `initial_slow` form the initial blocking barrier: the
///   dashboard waits until either all of them resolve OR `coalesce_window`
///   elapses with at least one successful result, preventing partial
///   local-only flashes on healthy multi-instance switches.
/// - Any backend that exceeds `coalesce_window` or fails is reported in
///   `newly_slow` so subsequent switches commit immediately once all healthy
///   backends finish instead of repeatedly blocking on a stalled peer.
/// - Slow-but-alive backends remain in flight up to `late_timeout` so they can
///   still merge in once ready or promote back to healthy via `fast_ok`.
#[allow(clippy::too_many_arguments)]
async fn run_multi_backend_usage_fanout<F, Fut>(
    backend_count: usize,
    initial_slow: HashSet<usize>,
    sort_metric: AgentUsageSortMetric,
    sort_direction: AgentUsageSortDirection,
    coalesce_window: Duration,
    late_timeout: Duration,
    mut query_backend: F,
    tx: futures_channel::mpsc::UnboundedSender<UsageFanoutUpdate>,
) where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = Result<AgentUsageStatistics, (String, String)>> + Send,
{
    let started_at = tokio::time::Instant::now();
    let mut remaining_blocking: HashSet<usize> = (0..backend_count)
        .filter(|idx| !initial_slow.contains(idx))
        .collect();
    if remaining_blocking.is_empty() {
        remaining_blocking.extend(0..backend_count);
    }

    let mut pending = FuturesUnordered::new();
    for idx in 0..backend_count {
        let fut = query_backend(idx);
        pending.push(async move {
            let outcome = match tokio::time::timeout(late_timeout, fut).await {
                Ok(result) => result,
                Err(_) => Err((
                    "usage_backend_query_timeout".to_string(),
                    locale::text(
                        "Timed out while loading usage statistics from a remote instance",
                        "加载远程实例用量统计超时",
                        "載入遠端執行個體用量統計逾時",
                    )
                    .to_string(),
                )),
            };
            (idx, outcome)
        });
    }

    let mut merged_inputs: Vec<AgentUsageStatistics> = Vec::with_capacity(backend_count);
    let mut first_error: Option<(String, String)> = None;
    let mut newly_slow: Vec<usize> = Vec::new();
    let mut fast_ok: Vec<usize> = Vec::new();
    let mut published = false;

    let deadline = tokio::time::sleep(coalesce_window);
    tokio::pin!(deadline);
    let mut deadline_armed = true;

    while !pending.is_empty() {
        tokio::select! {
            biased;
            maybe_item = pending.next() => {
                let Some((idx, outcome)) = maybe_item else {
                    break;
                };
                let elapsed = started_at.elapsed();
                remaining_blocking.remove(&idx);
                let was_ok = match outcome {
                    Ok(stats) => {
                        merged_inputs.push(stats);
                        if elapsed <= coalesce_window {
                            fast_ok.push(idx);
                        } else {
                            newly_slow.push(idx);
                        }
                        true
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            backend_index = idx,
                            elapsed_ms = elapsed.as_millis() as u64,
                            error_code = %err.0,
                            error_message = %err.1,
                            "multi-instance usage backend query failed"
                        );
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                        newly_slow.push(idx);
                        false
                    }
                };

                if !published {
                    let barrier_satisfied = remaining_blocking.is_empty();
                    let past_deadline = !deadline_armed;
                    if (barrier_satisfied || past_deadline)
                        && !merged_inputs.is_empty()
                        && let Some(merged) = merge_usage_statistics_sorted(
                            merged_inputs.clone(),
                            sort_metric,
                            sort_direction,
                        )
                    {
                        published = true;
                        deadline_armed = false;
                        if tx
                            .unbounded_send(UsageFanoutUpdate::Snapshot {
                                statistics: Arc::new(merged),
                                newly_slow: std::mem::take(&mut newly_slow),
                                fast_ok: std::mem::take(&mut fast_ok),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                } else if was_ok
                    && let Some(merged) = merge_usage_statistics_sorted(
                        merged_inputs.clone(),
                        sort_metric,
                        sort_direction,
                    )
                    && tx
                        .unbounded_send(UsageFanoutUpdate::Snapshot {
                            statistics: Arc::new(merged),
                            newly_slow: std::mem::take(&mut newly_slow),
                            fast_ok: std::mem::take(&mut fast_ok),
                        })
                        .is_err()
                {
                    return;
                }
            }
            () = &mut deadline, if deadline_armed && !published => {
                deadline_armed = false;
                for &slow_idx in &remaining_blocking {
                    tracing::warn!(
                        target: "vibex_desktop",
                        backend_index = slow_idx,
                        coalesce_window_ms = coalesce_window.as_millis() as u64,
                        "multi-instance usage backend exceeded coalesce window; marking degraded"
                    );
                    newly_slow.push(slow_idx);
                }
                remaining_blocking.clear();
                if !merged_inputs.is_empty()
                    && let Some(merged) = merge_usage_statistics_sorted(
                        merged_inputs.clone(),
                        sort_metric,
                        sort_direction,
                    )
                {
                    published = true;
                    if tx
                        .unbounded_send(UsageFanoutUpdate::Snapshot {
                            statistics: Arc::new(merged),
                            newly_slow: std::mem::take(&mut newly_slow),
                            fast_ok: std::mem::take(&mut fast_ok),
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
    }

    if !published {
        if let Some(merged) =
            merge_usage_statistics_sorted(merged_inputs, sort_metric, sort_direction)
        {
            let _ = tx.unbounded_send(UsageFanoutUpdate::Snapshot {
                statistics: Arc::new(merged),
                newly_slow,
                fast_ok,
            });
        } else {
            let error = first_error.unwrap_or_else(|| {
                (
                    "usage_no_online_backend".to_string(),
                    locale::text(
                        "No online backend available for usage statistics",
                        "暂无可用于统计用量的在线后端",
                        "暫無可用於統計用量的線上後端",
                    )
                    .to_string(),
                )
            });
            let _ = tx.unbounded_send(UsageFanoutUpdate::Failed { error, newly_slow });
        }
    } else if !newly_slow.is_empty() {
        let _ = tx.unbounded_send(UsageFanoutUpdate::TailSettled { newly_slow });
    }
}

/// Losslessly merges per-instance [`AgentUsageStatistics`] payloads into one
/// combined cross-instance view when the Usage dashboard is in `All instances`
/// mode.
pub fn merge_usage_statistics(items: Vec<AgentUsageStatistics>) -> Option<AgentUsageStatistics> {
    merge_usage_statistics_sorted(
        items,
        AgentUsageSortMetric::TotalTokens,
        AgentUsageSortDirection::Descending,
    )
}

fn merge_usage_statistics_sorted(
    items: Vec<AgentUsageStatistics>,
    sort_metric: AgentUsageSortMetric,
    sort_direction: AgentUsageSortDirection,
) -> Option<AgentUsageStatistics> {
    let mut iter = items.into_iter();
    let first = iter.next()?;
    let mut generated_at_ms = first.generated_at_ms;
    let mut effective_range = first.effective_range;
    let mut totals = first.totals;

    let mut trend_by_id: BTreeMap<String, AgentUsageTrendBucket> = BTreeMap::new();
    for bucket in first.trend_buckets {
        trend_by_id.insert(bucket.id.clone(), bucket);
    }

    let mut rows_by_id: BTreeMap<String, AgentUsageDimensionRow> = BTreeMap::new();
    for row in first.dimension_rows {
        rows_by_id.insert(row.id.clone(), row);
    }

    let mut filter_options = first.filter_options;
    let mut annual = first.annual;
    let mut breakdowns = first.breakdowns;

    for stats in iter {
        generated_at_ms = generated_at_ms.max(stats.generated_at_ms);
        effective_range.start_at_ms = effective_range
            .start_at_ms
            .min(stats.effective_range.start_at_ms);
        effective_range.end_at_ms = effective_range
            .end_at_ms
            .max(stats.effective_range.end_at_ms);
        totals = merge_aggregate(&totals, &stats.totals);

        for bucket in stats.trend_buckets {
            if let Some(existing) = trend_by_id.get_mut(&bucket.id) {
                existing.start_at_ms = existing.start_at_ms.min(bucket.start_at_ms);
                existing.end_at_ms = existing.end_at_ms.max(bucket.end_at_ms);
                existing.aggregate = merge_aggregate(&existing.aggregate, &bucket.aggregate);
            } else {
                trend_by_id.insert(bucket.id.clone(), bucket);
            }
        }

        for row in stats.dimension_rows {
            if let Some(existing) = rows_by_id.get_mut(&row.id) {
                existing.aggregate = merge_aggregate(&existing.aggregate, &row.aggregate);
            } else {
                rows_by_id.insert(row.id.clone(), row);
            }
        }

        merge_filter_options(&mut filter_options, stats.filter_options);
        if let Some(next_annual) = stats.annual {
            annual = Some(match annual {
                Some(current) => merge_annual(current, next_annual),
                None => next_annual,
            });
        }
        if let Some(next_breakdowns) = stats.breakdowns {
            breakdowns = Some(match breakdowns {
                Some(current) => merge_breakdowns(current, next_breakdowns),
                None => next_breakdowns,
            });
        }
    }

    let mut trend_buckets = trend_by_id.into_values().collect::<Vec<_>>();
    trend_buckets.sort_by_key(|bucket| (bucket.start_at_ms, bucket.id.clone()));

    let mut dimension_rows = rows_by_id.into_values().collect::<Vec<_>>();
    sort_dimension_rows(&mut dimension_rows, sort_metric, sort_direction);

    Some(AgentUsageStatistics {
        generated_at_ms,
        effective_range,
        totals,
        trend_buckets,
        dimension_rows,
        filter_options,
        annual,
        breakdowns,
    })
}

fn sort_dimension_rows(
    rows: &mut [AgentUsageDimensionRow],
    metric: AgentUsageSortMetric,
    direction: AgentUsageSortDirection,
) {
    rows.sort_by(|left, right| {
        let left_value = dimension_sort_value(&left.aggregate, metric);
        let right_value = dimension_sort_value(&right.aggregate, metric);
        let value_order = match (left_value, right_value) {
            (Some(left), Some(right)) => {
                let order = left.cmp(&right);
                if direction == AgentUsageSortDirection::Descending {
                    order.reverse()
                } else {
                    order
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        value_order
            .then_with(|| right.aggregate.requests.cmp(&left.aggregate.requests))
            .then_with(|| left.label.to_lowercase().cmp(&right.label.to_lowercase()))
            .then_with(|| left.id.cmp(&right.id))
    });
}

fn dimension_sort_value(
    aggregate: &AgentUsageAggregate,
    metric: AgentUsageSortMetric,
) -> Option<u128> {
    match metric {
        AgentUsageSortMetric::Requests => Some(u128::from(aggregate.requests)),
        AgentUsageSortMetric::TotalTokens => aggregate.total_tokens.value.map(u128::from),
        AgentUsageSortMetric::InputTokens => aggregate.input_tokens.value.map(u128::from),
        AgentUsageSortMetric::OutputTokens => aggregate.output_tokens.value.map(u128::from),
        AgentUsageSortMetric::CachedTokens => aggregate.cached_tokens.value.map(u128::from),
        AgentUsageSortMetric::CacheHitRate => aggregate.cache_hit_rate.basis_points.map(u128::from),
        AgentUsageSortMetric::LastActivity => aggregate
            .last_activity_at_ms
            .and_then(|value| u128::try_from(value).ok()),
    }
}

fn merge_metric(
    left: &AgentUsageMetricValue,
    right: &AgentUsageMetricValue,
) -> AgentUsageMetricValue {
    let known_requests = left.known_requests.saturating_add(right.known_requests);
    let derived_requests = left.derived_requests.saturating_add(right.derived_requests);
    let total_requests = left.total_requests.saturating_add(right.total_requests);
    let value = match (left.value, right.value) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let coverage = if value.is_none() || known_requests == 0 {
        AgentUsageMetricCoverage::Unknown
    } else if total_requests > 0 && known_requests >= total_requests {
        if derived_requests == 0 {
            AgentUsageMetricCoverage::Complete
        } else {
            AgentUsageMetricCoverage::Derived
        }
    } else {
        AgentUsageMetricCoverage::Partial
    };
    AgentUsageMetricValue {
        value,
        coverage,
        known_requests,
        derived_requests,
        total_requests,
    }
}

fn merge_cache_hit_rate(
    left: &AgentUsageCacheHitRate,
    right: &AgentUsageCacheHitRate,
) -> AgentUsageCacheHitRate {
    let cached_read_tokens = left
        .cached_read_tokens
        .saturating_add(right.cached_read_tokens);
    let denominator_tokens = left
        .denominator_tokens
        .saturating_add(right.denominator_tokens);
    let eligible_requests = left
        .eligible_requests
        .saturating_add(right.eligible_requests);
    let total_requests = left.total_requests.saturating_add(right.total_requests);
    let basis_points = if denominator_tokens > 0 && eligible_requests > 0 {
        Some(
            ((u128::from(cached_read_tokens) * 10_000) / u128::from(denominator_tokens)).min(10_000)
                as u32,
        )
    } else {
        None
    };
    let coverage = if eligible_requests == 0 {
        AgentUsageMetricCoverage::Unknown
    } else if total_requests > 0 && eligible_requests >= total_requests {
        AgentUsageMetricCoverage::Complete
    } else {
        AgentUsageMetricCoverage::Partial
    };
    AgentUsageCacheHitRate {
        basis_points,
        cached_read_tokens,
        denominator_tokens,
        eligible_requests,
        total_requests,
        coverage,
    }
}

fn merge_coverage(
    left: &AgentUsageCoverageSummary,
    right: &AgentUsageCoverageSummary,
) -> AgentUsageCoverageSummary {
    AgentUsageCoverageSummary {
        complete_requests: left
            .complete_requests
            .saturating_add(right.complete_requests),
        partial_requests: left.partial_requests.saturating_add(right.partial_requests),
        baseline_only_requests: left
            .baseline_only_requests
            .saturating_add(right.baseline_only_requests),
        unreported_requests: left
            .unreported_requests
            .saturating_add(right.unreported_requests),
        unsupported_requests: left
            .unsupported_requests
            .saturating_add(right.unsupported_requests),
        total_requests: left.total_requests.saturating_add(right.total_requests),
    }
}

fn merge_aggregate(left: &AgentUsageAggregate, right: &AgentUsageAggregate) -> AgentUsageAggregate {
    let api_requests = match (left.api_requests, right.api_requests) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let last_activity_at_ms = match (left.last_activity_at_ms, right.last_activity_at_ms) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    AgentUsageAggregate {
        requests: left.requests.saturating_add(right.requests),
        api_requests,
        api_requests_reported_turns: left
            .api_requests_reported_turns
            .saturating_add(right.api_requests_reported_turns),
        total_tokens: merge_metric(&left.total_tokens, &right.total_tokens),
        input_tokens: merge_metric(&left.input_tokens, &right.input_tokens),
        output_tokens: merge_metric(&left.output_tokens, &right.output_tokens),
        cached_tokens: merge_metric(&left.cached_tokens, &right.cached_tokens),
        thought_tokens: merge_metric(&left.thought_tokens, &right.thought_tokens),
        cached_write_tokens: merge_metric(&left.cached_write_tokens, &right.cached_write_tokens),
        cache_hit_rate: merge_cache_hit_rate(&left.cache_hit_rate, &right.cache_hit_rate),
        coverage: merge_coverage(&left.coverage, &right.coverage),
        last_activity_at_ms,
    }
}

fn append_unique_filter_options(
    target: &mut Vec<AgentUsageFilterOption>,
    incoming: Vec<AgentUsageFilterOption>,
) {
    let mut seen = target
        .iter()
        .map(|opt| opt.id.clone())
        .collect::<HashSet<_>>();
    for opt in incoming {
        if seen.insert(opt.id.clone()) {
            target.push(opt);
        }
    }
}

fn merge_filter_options(target: &mut AgentUsageFilterOptions, incoming: AgentUsageFilterOptions) {
    append_unique_filter_options(&mut target.agents, incoming.agents);
    append_unique_filter_options(&mut target.projects, incoming.projects);
    append_unique_filter_options(&mut target.auth_sources, incoming.auth_sources);
    append_unique_filter_options(&mut target.models, incoming.models);
    append_unique_filter_options(&mut target.sessions, incoming.sessions);
}

fn merge_annual(
    left: AgentUsageAnnualProjection,
    right: AgentUsageAnnualProjection,
) -> AgentUsageAnnualProjection {
    let effective_range = AgentUsageEffectiveRange {
        start_at_ms: left
            .effective_range
            .start_at_ms
            .min(right.effective_range.start_at_ms),
        end_at_ms: left
            .effective_range
            .end_at_ms
            .max(right.effective_range.end_at_ms),
        bucket_kind: left.effective_range.bucket_kind,
    };
    let mut by_id: BTreeMap<String, AgentUsageAnnualDay> = BTreeMap::new();
    for day in left.days.into_iter().chain(right.days) {
        if let Some(existing) = by_id.get_mut(&day.id) {
            existing.start_at_ms = existing.start_at_ms.min(day.start_at_ms);
            existing.end_at_ms = existing.end_at_ms.max(day.end_at_ms);
            existing.requests = existing.requests.saturating_add(day.requests);
            existing.total_tokens = merge_metric(&existing.total_tokens, &day.total_tokens);
            let mut models_by_key: BTreeMap<(Option<String>, String), AgentUsageDailyModelUsage> =
                BTreeMap::new();
            for model in existing.models.drain(..).chain(day.models) {
                let key = (model.model_id.clone(), model.label.clone());
                if let Some(slot) = models_by_key.get_mut(&key) {
                    slot.requests = slot.requests.saturating_add(model.requests);
                    slot.total_tokens = merge_metric(&slot.total_tokens, &model.total_tokens);
                } else {
                    models_by_key.insert(key, model);
                }
            }
            existing.models = models_by_key.into_values().collect();
        } else {
            by_id.insert(day.id.clone(), day);
        }
    }
    let mut days = by_id.into_values().collect::<Vec<_>>();
    days.sort_by_key(|day| (day.start_at_ms, day.id.clone()));
    AgentUsageAnnualProjection {
        effective_range,
        days,
    }
}

fn merge_ranked_entries(
    left: Vec<AgentUsageRankedEntry>,
    right: Vec<AgentUsageRankedEntry>,
) -> Vec<AgentUsageRankedEntry> {
    let mut by_id: BTreeMap<String, AgentUsageRankedEntry> = BTreeMap::new();
    for entry in left.into_iter().chain(right) {
        if let Some(existing) = by_id.get_mut(&entry.id) {
            existing.requests = existing.requests.saturating_add(entry.requests);
            existing.total_tokens = existing.total_tokens.saturating_add(entry.total_tokens);
            existing.input_tokens = existing.input_tokens.saturating_add(entry.input_tokens);
            existing.output_tokens = existing.output_tokens.saturating_add(entry.output_tokens);
            existing.cached_tokens = existing.cached_tokens.saturating_add(entry.cached_tokens);
        } else {
            by_id.insert(entry.id.clone(), entry);
        }
    }
    let mut merged = by_id.into_values().collect::<Vec<_>>();
    merged.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.requests.cmp(&a.requests))
            .then_with(|| a.label.cmp(&b.label))
    });
    merged
}

fn merge_breakdowns(
    left: AgentUsageBreakdowns,
    right: AgentUsageBreakdowns,
) -> AgentUsageBreakdowns {
    let mut cells: BTreeMap<(u8, u8), AgentUsageWeekdayHourCell> = BTreeMap::new();
    for cell in left.weekday_hours.into_iter().chain(right.weekday_hours) {
        let key = (cell.weekday, cell.hour);
        if let Some(existing) = cells.get_mut(&key) {
            existing.requests = existing.requests.saturating_add(cell.requests);
            existing.total_tokens = existing.total_tokens.saturating_add(cell.total_tokens);
        } else {
            cells.insert(key, cell);
        }
    }
    AgentUsageBreakdowns {
        agents: merge_ranked_entries(left.agents, right.agents),
        models: merge_ranked_entries(left.models, right.models),
        projects: merge_ranked_entries(left.projects, right.projects),
        sessions: merge_ranked_entries(left.sessions, right.sessions),
        weekday_hours: cells.into_values().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn zero_metric() -> AgentUsageMetricValue {
        AgentUsageMetricValue::unknown(0)
    }

    fn empty_statistics() -> AgentUsageStatistics {
        AgentUsageStatistics {
            generated_at_ms: 1_700_000_000_000,
            effective_range: AgentUsageEffectiveRange {
                start_at_ms: 1_699_000_000_000,
                end_at_ms: 1_700_000_000_000,
                bucket_kind: "day".to_string(),
            },
            totals: AgentUsageAggregate {
                requests: 0,
                api_requests: None,
                api_requests_reported_turns: 0,
                total_tokens: zero_metric(),
                input_tokens: zero_metric(),
                output_tokens: zero_metric(),
                cached_tokens: zero_metric(),
                thought_tokens: zero_metric(),
                cached_write_tokens: zero_metric(),
                cache_hit_rate: AgentUsageCacheHitRate {
                    basis_points: None,
                    cached_read_tokens: 0,
                    denominator_tokens: 0,
                    eligible_requests: 0,
                    total_requests: 0,
                    coverage: AgentUsageMetricCoverage::Unknown,
                },
                coverage: AgentUsageCoverageSummary::default(),
                last_activity_at_ms: None,
            },
            trend_buckets: Vec::new(),
            dimension_rows: Vec::new(),
            filter_options: AgentUsageFilterOptions::default(),
            annual: None,
            breakdowns: None,
        }
    }

    fn draw_window(cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    // `nsh_platform_gpui::rt::init` binds a single process-wide `OnceLock` job
    // channel to the first `TestScheduler` that mounts an `AppView`, and
    // `nsh_engine` drives mounts from a real background `"nsh-engine"` OS
    // thread. Keep all `UsageView` GPUI tests in one `#[gpui::test]` with
    // `allow_parking()` enabled so background mount wakes never trip
    // `TestScheduler`'s single-thread determinism assert and abort the suite.
    #[gpui::test]
    fn usage_view_mounts_nsh_host_handles_commands_and_pushes_updates(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        cx.executor().allow_parking();
        let (view, cx) = cx.add_window_view(|_, _| UsageView::new());

        draw_window(cx);

        let rev_after_first_draw = view.read_with(cx, |v, _| {
            assert!(
                v.nsh_host.is_some(),
                "NSH host should initialize on first render"
            );
            assert!(!v.snapshot_dirty, "dirty flag should clear after push");
            v.nsh_host.as_ref().unwrap().env.revision
        });
        assert_eq!(rev_after_first_draw, 1);

        // Redrawing with no state or theme changes must not bump snapshot revision.
        draw_window(cx);
        let rev_after_second_draw =
            view.read_with(cx, |v, _| v.nsh_host.as_ref().unwrap().env.revision);
        assert_eq!(
            rev_after_second_draw, 1,
            "unchanged GPUI repaints must not push redundant NSH snapshots"
        );

        // State changes push an updated snapshot and DismissError clears the error.
        view.update(cx, |this, cx| {
            this.statistics = Some(Arc::new(empty_statistics()));
            this.error = Some(("err".to_string(), "boom".to_string()));
            this.mark_dirty();
            cx.notify();
        });

        draw_window(cx);

        view.read_with(cx, |this, _| {
            let host = this.nsh_host.as_ref().unwrap();
            assert_eq!(host.env.revision, 2);
            let snap = host.bridge.latest_snapshot();
            assert!(snap.statistics.is_some());
            assert_eq!(snap.error, Some(("err".to_string(), "boom".to_string())));
        });

        view.update(cx, |this, cx| {
            this.handle_nsh_command(UsageCommand::DismissError, cx);
        });
        draw_window(cx);

        view.read_with(cx, |this, _| {
            let host = this.nsh_host.as_ref().unwrap();
            assert_eq!(host.env.revision, 3);
            assert!(host.bridge.latest_snapshot().error.is_none());
        });

        // NSH commands update range, dimension, filters, and sort state.
        view.update(cx, |this, cx| {
            this.handle_nsh_command(
                UsageCommand::ChooseCustomRange {
                    start_date: "2026-03-01".to_string(),
                    end_date: "2026-03-15".to_string(),
                },
                cx,
            );
            assert_eq!(this.request.range, AgentUsageRange::Custom);
            assert_eq!(
                this.request.custom_start_date.as_deref(),
                Some("2026-03-01")
            );
            assert_eq!(this.request.custom_end_date.as_deref(), Some("2026-03-15"));

            this.handle_nsh_command(UsageCommand::ChooseRange(AgentUsageRange::Last7Days), cx);
            assert_eq!(this.request.range, AgentUsageRange::Last7Days);
            assert_eq!(this.request.custom_start_date, None);
            assert_eq!(this.request.custom_end_date, None);

            this.handle_nsh_command(
                UsageCommand::ChooseDimension(AgentUsageDimension::Model),
                cx,
            );
            assert_eq!(this.request.dimension, AgentUsageDimension::Model);

            this.handle_nsh_command(
                UsageCommand::ToggleFilter {
                    kind: UsageFilterKind::Model,
                    id: "claude-sonnet-4".to_string(),
                },
                cx,
            );
            assert_eq!(this.request.model_ids, vec!["claude-sonnet-4".to_string()]);

            this.handle_nsh_command(
                UsageCommand::ToggleFilter {
                    kind: UsageFilterKind::ModelSource,
                    id: "anthropic".to_string(),
                },
                cx,
            );
            assert_eq!(this.request.auth_source_ids, vec!["anthropic".to_string()]);

            this.handle_nsh_command(UsageCommand::ClearFilter(UsageFilterKind::Model), cx);
            assert!(this.request.model_ids.is_empty());
            assert_eq!(this.request.auth_source_ids, vec!["anthropic".to_string()]);

            this.handle_nsh_command(UsageCommand::ClearAllFilters, cx);
            assert!(this.request.auth_source_ids.is_empty());

            this.handle_nsh_command(
                UsageCommand::ApplyTableSort {
                    metric: AgentUsageSortMetric::Requests,
                    direction: AgentUsageSortDirection::Ascending,
                },
                cx,
            );
            assert_eq!(this.request.sort_metric, AgentUsageSortMetric::Requests);
            assert_eq!(
                this.request.sort_direction,
                AgentUsageSortDirection::Ascending
            );
            let snap = this.nsh_host.as_ref().unwrap().bridge.latest_snapshot();
            assert_eq!(snap.request.range, AgentUsageRange::Last7Days);
            assert_eq!(snap.request.sort_metric, AgentUsageSortMetric::Requests);
            assert_eq!(
                snap.request.sort_direction,
                AgentUsageSortDirection::Ascending
            );

            // Background invalidation while a refresh is in flight must never
            // cancel/bump generation; it queues a follow-up refresh instead.
            this.loading = true;
            this.stale = false;
            this.generation = 7;
            this.invalidate(true, cx);
            assert_eq!(this.generation, 7);
            assert!(this.stale);
            assert!(this.pending_invalidation_refresh);
            assert!(
                this.nsh_host
                    .as_ref()
                    .unwrap()
                    .bridge
                    .latest_snapshot()
                    .stale
            );

            // Hidden invalidation clears queued follow-up refreshes.
            this.invalidate(false, cx);
            assert!(this.stale);
            assert!(!this.pending_invalidation_refresh);
            assert!(this.invalidation_debounce_task.is_none());

            // Pre-setting the session filter followed by activate while a refresh
            // is already in flight must not cancel or duplicate the refresh.
            let target_session = VibexSessionId::parse("session_test_usage_atomic").unwrap();
            this.set_session_filter(Some(target_session.clone()));
            assert_eq!(this.request.session_ids, vec![target_session.clone()]);
            this.loading = true;
            this.stale = true;
            this.generation = 9;
            this.activate(Some(target_session), cx);
            assert_eq!(this.generation, 9);
            this.loading = false;
        });
    }

    #[test]
    fn legacy_gpui_kit_usage_implementation_is_completely_removed() {
        let source = include_str!("usage.rs");
        let prod_source = source
            .split("#[cfg(test)]")
            .next()
            .expect("usage.rs contains test module");
        for forbidden in [
            "TableState",
            "DataTable",
            "TableDelegate",
            "DropdownMenu",
            "PopupMenuItem",
            "ButtonGroup",
            "usage_charts",
            "EmptyState",
        ] {
            assert!(
                !prod_source.contains(forbidden),
                "apps/desktop/src/usage.rs must not reference legacy GPUI Kit symbol `{forbidden}`"
            );
        }
    }

    #[test]
    fn merge_usage_statistics_combines_totals_buckets_rows_and_breakdowns() {
        let make_metric = |value: u64, requests: u64| AgentUsageMetricValue {
            value: Some(value),
            coverage: AgentUsageMetricCoverage::Complete,
            known_requests: requests,
            derived_requests: 0,
            total_requests: requests,
        };
        let make_agg = |requests: u64, total: u64, cached: u64, denom: u64, last_ms: i64| {
            AgentUsageAggregate {
                requests,
                api_requests: Some(requests),
                api_requests_reported_turns: requests,
                total_tokens: make_metric(total, requests),
                input_tokens: make_metric(denom, requests),
                output_tokens: make_metric(total.saturating_sub(denom), requests),
                cached_tokens: make_metric(cached, requests),
                thought_tokens: make_metric(0, requests),
                cached_write_tokens: make_metric(0, requests),
                cache_hit_rate: AgentUsageCacheHitRate {
                    basis_points: Some(((cached * 10_000) / denom.max(1)) as u32),
                    cached_read_tokens: cached,
                    denominator_tokens: denom,
                    eligible_requests: requests,
                    total_requests: requests,
                    coverage: AgentUsageMetricCoverage::Complete,
                },
                coverage: AgentUsageCoverageSummary {
                    complete_requests: requests,
                    total_requests: requests,
                    ..AgentUsageCoverageSummary::default()
                },
                last_activity_at_ms: Some(last_ms),
            }
        };

        let mut local = empty_statistics();
        local.generated_at_ms = 1_000;
        local.totals = make_agg(2, 1_000, 200, 800, 900);
        local.trend_buckets = vec![AgentUsageTrendBucket {
            id: "2026-04-01".to_string(),
            label: "Apr 1".to_string(),
            start_at_ms: 100,
            end_at_ms: 200,
            aggregate: local.totals.clone(),
        }];
        local.dimension_rows = vec![AgentUsageDimensionRow {
            id: "codex".to_string(),
            label: "Codex".to_string(),
            aggregate: local.totals.clone(),
        }];
        local.breakdowns = Some(AgentUsageBreakdowns {
            agents: vec![AgentUsageRankedEntry {
                id: "codex".to_string(),
                label: "Codex".to_string(),
                secondary_label: None,
                requests: 2,
                total_tokens: 1_000,
                input_tokens: 800,
                output_tokens: 200,
                cached_tokens: 200,
            }],
            weekday_hours: vec![AgentUsageWeekdayHourCell {
                weekday: 1,
                hour: 10,
                requests: 2,
                total_tokens: 1_000,
            }],
            ..AgentUsageBreakdowns::default()
        });

        let mut remote = empty_statistics();
        remote.generated_at_ms = 2_000;
        remote.totals = make_agg(3, 2_000, 600, 1_200, 1_900);
        remote.trend_buckets = vec![AgentUsageTrendBucket {
            id: "2026-04-01".to_string(),
            label: "Apr 1".to_string(),
            start_at_ms: 100,
            end_at_ms: 200,
            aggregate: remote.totals.clone(),
        }];
        remote.dimension_rows = vec![AgentUsageDimensionRow {
            id: "codex".to_string(),
            label: "Codex".to_string(),
            aggregate: remote.totals.clone(),
        }];
        remote.breakdowns = Some(AgentUsageBreakdowns {
            agents: vec![AgentUsageRankedEntry {
                id: "codex".to_string(),
                label: "Codex".to_string(),
                secondary_label: None,
                requests: 3,
                total_tokens: 2_000,
                input_tokens: 1_200,
                output_tokens: 800,
                cached_tokens: 600,
            }],
            weekday_hours: vec![AgentUsageWeekdayHourCell {
                weekday: 1,
                hour: 10,
                requests: 3,
                total_tokens: 2_000,
            }],
            ..AgentUsageBreakdowns::default()
        });

        let merged = merge_usage_statistics(vec![local, remote]).expect("merged stats");
        assert_eq!(merged.generated_at_ms, 2_000);
        assert_eq!(merged.totals.requests, 5);
        assert_eq!(merged.totals.total_tokens.value, Some(3_000));
        assert_eq!(merged.totals.cache_hit_rate.basis_points, Some(4_000));
        assert_eq!(merged.totals.last_activity_at_ms, Some(1_900));
        assert_eq!(merged.trend_buckets.len(), 1);
        assert_eq!(
            merged.trend_buckets[0].aggregate.total_tokens.value,
            Some(3_000)
        );
        assert_eq!(merged.dimension_rows.len(), 1);
        assert_eq!(merged.dimension_rows[0].aggregate.requests, 5);
        let bd = merged.breakdowns.expect("breakdowns");
        assert_eq!(bd.agents[0].total_tokens, 3_000);
        assert_eq!(bd.weekday_hours[0].requests, 5);
    }

    #[test]
    fn merge_usage_statistics_sorted_respects_requested_metric_and_direction() {
        let make_row = |id: &str, label: &str, requests: u64, total_tokens: u64| {
            let mut aggregate = empty_statistics().totals;
            aggregate.requests = requests;
            aggregate.total_tokens = AgentUsageMetricValue {
                value: Some(total_tokens),
                coverage: AgentUsageMetricCoverage::Complete,
                known_requests: requests,
                derived_requests: 0,
                total_requests: requests,
            };
            AgentUsageDimensionRow {
                id: id.to_string(),
                label: label.to_string(),
                aggregate,
            }
        };

        let mut local = empty_statistics();
        local.dimension_rows = vec![
            make_row("codex", "Codex", 2, 10_000),
            make_row("claude", "Claude", 8, 2_000),
        ];

        let mut remote = empty_statistics();
        remote.dimension_rows = vec![make_row("claude", "Claude", 4, 1_000)];

        let by_requests_asc = merge_usage_statistics_sorted(
            vec![local.clone(), remote.clone()],
            AgentUsageSortMetric::Requests,
            AgentUsageSortDirection::Ascending,
        )
        .expect("merged stats");
        assert_eq!(
            by_requests_asc
                .dimension_rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["codex", "claude"]
        );

        let by_requests_desc = merge_usage_statistics_sorted(
            vec![local, remote],
            AgentUsageSortMetric::Requests,
            AgentUsageSortDirection::Descending,
        )
        .expect("merged stats");
        assert_eq!(
            by_requests_desc
                .dimension_rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude", "codex"]
        );
    }

    #[test]
    fn multi_backend_fanout_coalesces_healthy_backends_into_single_snapshot() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            let (tx, mut rx) = unbounded();
            run_multi_backend_usage_fanout(
                2,
                HashSet::new(),
                AgentUsageSortMetric::TotalTokens,
                AgentUsageSortDirection::Descending,
                Duration::from_millis(250),
                Duration::from_secs(2),
                |idx| async move {
                    if idx == 1 {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    let mut stats = empty_statistics();
                    stats.totals.requests = if idx == 0 { 2 } else { 5 };
                    Ok(stats)
                },
                tx,
            )
            .await;

            let mut snapshots = Vec::new();
            while let Some(update) = rx.next().await {
                if let UsageFanoutUpdate::Snapshot {
                    statistics,
                    newly_slow,
                    fast_ok,
                } = update
                {
                    snapshots.push((statistics.totals.requests, newly_slow, fast_ok));
                }
            }
            assert_eq!(
                snapshots.len(),
                1,
                "healthy backends within coalesce window must emit one atomic merged snapshot"
            );
            assert_eq!(snapshots[0].0, 7);
            assert!(snapshots[0].1.is_empty());
            assert_eq!(snapshots[0].2.len(), 2);
        });
    }

    #[test]
    fn multi_backend_fanout_marks_stalled_peer_and_skips_blocking_on_next_switch() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            // First switch: backend 2 stalls past the coalesce window; backend 0 & 1
            // must commit together at the coalesce window (not wait for late_timeout)
            // and mark backend 2 slow.
            let (tx, mut rx) = unbounded();
            let started = tokio::time::Instant::now();
            let task = tokio::spawn(run_multi_backend_usage_fanout(
                3,
                HashSet::new(),
                AgentUsageSortMetric::TotalTokens,
                AgentUsageSortDirection::Descending,
                Duration::from_millis(60),
                Duration::from_secs(5),
                |idx| async move {
                    match idx {
                        0 => {}
                        1 => tokio::time::sleep(Duration::from_millis(15)).await,
                        _ => tokio::time::sleep(Duration::from_secs(10)).await,
                    }
                    let mut stats = empty_statistics();
                    stats.totals.requests = if idx == 0 { 2 } else { 5 };
                    Ok(stats)
                },
                tx,
            ));

            let first = rx.next().await.expect("initial coalesced snapshot");
            let first_elapsed = started.elapsed();
            task.abort();
            assert!(
                first_elapsed < Duration::from_millis(400),
                "coalesced commit should not block on stalled peer's late_timeout (took {first_elapsed:?})"
            );
            let UsageFanoutUpdate::Snapshot {
                statistics,
                newly_slow,
                ..
            } = first
            else {
                panic!("expected coalesced snapshot");
            };
            assert_eq!(statistics.totals.requests, 7);
            assert_eq!(newly_slow, vec![2]);

            // Subsequent switch with backend 2 already marked slow: must commit as
            // soon as healthy backends 0 & 1 finish, without waiting for the long
            // coalesce window or flashing backend 0 alone.
            let (tx2, mut rx2) = unbounded();
            let started2 = tokio::time::Instant::now();
            let task2 = tokio::spawn(run_multi_backend_usage_fanout(
                3,
                HashSet::from([2]),
                AgentUsageSortMetric::TotalTokens,
                AgentUsageSortDirection::Descending,
                Duration::from_secs(2),
                Duration::from_secs(5),
                |idx| async move {
                    match idx {
                        0 => {}
                        1 => tokio::time::sleep(Duration::from_millis(20)).await,
                        _ => tokio::time::sleep(Duration::from_secs(10)).await,
                    }
                    let mut stats = empty_statistics();
                    stats.totals.requests = if idx == 0 { 3 } else { 6 };
                    Ok(stats)
                },
                tx2,
            ));

            let second = rx2.next().await.expect("fast healthy-only snapshot");
            let second_elapsed = started2.elapsed();
            task2.abort();
            assert!(
                second_elapsed < Duration::from_millis(300),
                "degraded peer must not delay subsequent switches (took {second_elapsed:?})"
            );
            let UsageFanoutUpdate::Snapshot { statistics, .. } = second else {
                panic!("expected healthy-only coalesced snapshot");
            };
            assert_eq!(statistics.totals.requests, 9);
        });
    }

    #[test]
    fn multi_backend_fanout_merges_late_slow_peer_and_propagates_all_failures() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            // Slow-but-alive peer arriving after coalesce window merges in cleanly.
            let (tx, mut rx) = unbounded();
            run_multi_backend_usage_fanout(
                2,
                HashSet::new(),
                AgentUsageSortMetric::TotalTokens,
                AgentUsageSortDirection::Descending,
                Duration::from_millis(40),
                Duration::from_secs(2),
                |idx| async move {
                    if idx == 1 {
                        tokio::time::sleep(Duration::from_millis(90)).await;
                    }
                    let mut stats = empty_statistics();
                    stats.totals.requests = if idx == 0 { 2 } else { 5 };
                    Ok(stats)
                },
                tx,
            )
            .await;

            let mut request_totals = Vec::new();
            while let Some(update) = rx.next().await {
                if let UsageFanoutUpdate::Snapshot { statistics, .. } = update {
                    request_totals.push(statistics.totals.requests);
                }
            }
            assert_eq!(request_totals, vec![2, 7]);

            // All-failed fan-out reports the first error.
            let (tx_err, mut rx_err) = unbounded();
            run_multi_backend_usage_fanout(
                2,
                HashSet::new(),
                AgentUsageSortMetric::TotalTokens,
                AgentUsageSortDirection::Descending,
                Duration::from_millis(40),
                Duration::from_secs(2),
                |idx| async move {
                    if idx == 1 {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                    }
                    Err((format!("err_{idx}"), "failed".to_string()))
                },
                tx_err,
            )
            .await;

            match rx_err.next().await {
                Some(UsageFanoutUpdate::Failed { error, .. }) => assert_eq!(error.0, "err_0"),
                other => panic!("expected Failed update, got {other:?}"),
            }
        });
    }

    #[gpui::test]
    fn sync_backends_preserves_cached_statistics_when_keys_are_unchanged(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        cx.executor().allow_parking();
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        let view = cx.new(|_| UsageView::new());
        let key_local = UsageBackendKey::new("local", 42);
        let key_remote = UsageBackendKey::new("remote-a", 99);

        view.update(cx, |usage, cx| {
            let mut stats = empty_statistics();
            stats.totals.requests = 17;
            usage.backends = vec![vibex_backend::DisconnectedBackend::facade()];
            usage.backend_keys = vec![key_local.clone()];
            usage.statistics = Some(Arc::new(stats));
            usage.loading = false;
            usage.stale = false;
            usage.quotas_loaded = true;
            usage.quotas_loading = false;

            // Re-syncing the exact same live runtime must keep cached statistics
            // intact and never flip back to loading (no loading flash on reopen).
            usage.sync_backends(
                vec![(
                    key_local.clone(),
                    vibex_backend::DisconnectedBackend::facade(),
                )],
                cx,
            );
            assert!(usage.statistics.is_some());
            assert_eq!(
                usage.statistics.as_ref().map(|s| s.totals.requests),
                Some(17)
            );
            assert!(!usage.loading);
            assert!(usage.quotas_loaded);
            assert!(!usage.quotas_loading);

            // Re-activating with unchanged filter & non-stale cached data keeps
            // the loaded dashboard ready with zero reload flash.
            usage.activate(None, cx);
            assert!(usage.statistics.is_some());
            assert!(!usage.loading);

            // Switching to a different runtime key clears old stats and reloads.
            usage.sync_backends(
                vec![(
                    key_remote.clone(),
                    vibex_backend::DisconnectedBackend::facade(),
                )],
                cx,
            );
            assert!(usage.statistics.is_none());
            assert!(usage.loading);
            assert_eq!(usage.backend_keys, vec![key_remote]);
        });
    }

    #[gpui::test]
    fn switching_usage_range_preserves_independent_today_statistics(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        cx.executor().allow_parking();
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        let view = cx.new(|_| UsageView::new());

        view.update(cx, |usage, cx| {
            let mut today_stats = empty_statistics();
            today_stats.totals.requests = 9;
            today_stats.totals.total_tokens.value = Some(42_000);
            usage.today_statistics = Some(Arc::new(today_stats));
            usage.today_date = Some(chrono::Local::now().date_naive());
            usage.today_stale = false;
            usage.today_loading = false;

            let mut monthly_stats = empty_statistics();
            monthly_stats.totals.requests = 1142;
            monthly_stats.totals.total_tokens.value = Some(4_985_100_000);
            usage.statistics = Some(Arc::new(monthly_stats));

            // Switching ranges or toggling filters in Usage Statistics must never
            // alter the tray panel's independent Today snapshot.
            usage.choose_range(AgentUsageRange::Last30Days, cx);
            usage.choose_range(AgentUsageRange::AllTime, cx);
            usage.choose_range(AgentUsageRange::Last7Days, cx);

            let today = usage
                .cached_today_statistics()
                .expect("today stats should remain intact across range switches");
            assert_eq!(today.totals.requests, 9);
            assert_eq!(today.totals.total_tokens.value, Some(42_000));
        });
    }
}
