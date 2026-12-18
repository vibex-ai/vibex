//! Desktop Usage Statistics (`用量统计`) Native Shell (`nsh`) host.
//!
//! Mounts [`vibex_usage_ui::UsageDashboardRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, pushing dirty-gated immutable [`UsageSnapshot`]
//! updates (with `Arc`-shared payloads) over a typed [`UsageBridge`] and
//! executing [`UsageCommand`] actions against [`BackendFacade`].
//!
//! All legacy GPUI Kit Usage Statistics views, tables, dropdowns, and plot
//! renderers have been removed.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use futures_util::{StreamExt as _, future::join_all};
use gpui::{
    AppContext as _, Context, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Task, Window, div,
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
    ThemeRgba, UsageAppearance, UsageBridge, UsageCommand, UsageDashboardRoot, UsageFilterKind,
    UsageLocale, UsageSnapshot, UsageThemePalette,
};

use crate::locale;

/// Re-exported for the Composer's compact GPUI hover popover (`usage_hover.rs`).
pub(crate) use vibex_usage_ui::format::visible_output_tokens_without_thought_double_count;

struct UsageNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<UsageBridge>,
    _command_task: Task<()>,
    last_dark: bool,
    last_theme_overrides: Option<String>,
    last_ui_scale: f32,
    last_font_scale: f32,
    last_nsh_locale: Option<nsh_core::platform::Locale>,
    last_locale: UsageLocale,
    last_appearance: UsageAppearance,
    text_system_font_count: usize,
    revision: u64,
}

pub struct UsageView {
    backends: Vec<BackendFacade>,
    request: AgentUsageStatisticsRequest,
    statistics: Option<Arc<AgentUsageStatistics>>,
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
    refresh_task: Option<Task<()>>,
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
            request: AgentUsageStatisticsRequest::default(),
            statistics: None,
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
            refresh_task: None,
            nsh_host: None,
        }
    }

    pub fn set_backend(&mut self, backend: BackendFacade, cx: &mut Context<Self>) {
        self.set_backends(vec![backend], cx);
    }

    pub fn set_backends(&mut self, backends: Vec<BackendFacade>, cx: &mut Context<Self>) {
        if backends.is_empty() {
            self.clear_backend(cx);
            return;
        }
        self.backends = backends;
        self.subscription_quotas = Arc::from([]);
        self.quotas_loaded = false;
        self.quotas_error = None;
        self.mark_dirty();
        self.refresh(cx);
        self.refresh_quotas(false, cx);
    }

    pub fn clear_backend(&mut self, cx: &mut Context<Self>) {
        self.backends.clear();
        self.statistics = None;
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
        self.mark_dirty();
        cx.notify();
    }

    pub fn activate(&mut self, session_filter: Option<VibexSessionId>, cx: &mut Context<Self>) {
        let next_sessions = session_filter.into_iter().collect::<Vec<_>>();
        let filter_changed = self.request.session_ids != next_sessions;
        if filter_changed {
            self.request.session_ids = next_sessions;
        }
        self.mark_dirty();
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
        self.mark_dirty();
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
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.mark_dirty();
        cx.notify();
        if self.backends.is_empty() {
            return;
        }
        let backends = self.backends.clone();
        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.loading = true;
        self.stale = self.statistics.is_some();
        self.error = None;
        let request = self.request.clone();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if backends.len() == 1 {
                return backends[0].agent().usage_statistics(request).await;
            }
            let futures = backends
                .into_iter()
                .map(|backend| {
                    let req = request.clone();
                    async move { backend.agent().usage_statistics(req).await }
                })
                .collect::<Vec<_>>();
            let results = join_all(futures).await;
            let mut merged_inputs = Vec::new();
            let mut first_error = None;
            for result in results {
                match result {
                    Ok(stats) => merged_inputs.push(stats),
                    Err(err) => {
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                    }
                }
            }
            if let Some(merged) = merge_usage_statistics(merged_inputs) {
                Ok(merged)
            } else if let Some(err) = first_error {
                Err(err)
            } else {
                Err(vibex_backend::BackendError::offline(
                    "usage_no_online_backend",
                    locale::text(
                        "No online backend available for usage statistics",
                        "暂无可用于统计用量的在线后端",
                        "暫無可用於統計用量的線上後端",
                    ),
                ))
            }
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
                this.mark_dirty();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn mark_dirty(&mut self) {
        self.snapshot_dirty = true;
        self.snapshot_now_ms = unix_timestamp_ms();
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
                self.refresh(cx);
                self.refresh_quotas(true, cx);
            }
            UsageCommand::RefreshQuotas { force } => {
                self.refresh_quotas(force, cx);
            }
            UsageCommand::DismissError => {
                if self.error.take().is_some() {
                    self.mark_dirty();
                    cx.notify();
                }
            }
        }
    }

    fn current_appearance(&self, reduced_motion: bool, cx: &Context<Self>) -> UsageAppearance {
        let t = cx.theme();
        let fallback_iface_px = f32::from(t.font_size).round().clamp(11.0, 22.0) as u16;
        let fallback_mono_px = f32::from(t.mono_font_size).round().clamp(10.0, 22.0) as u16;
        let iface_px = crate::theme::active_interface_font_size_px(fallback_iface_px);
        let mono_px = crate::theme::active_code_font_size_px(fallback_mono_px);
        let window_scale_percent = crate::theme::active_window_scale_percent();
        let ui_font_family = {
            let trimmed = t.font_family.as_ref().trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(".SystemUIFont") {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let code_font_family = {
            let trimmed = t.mono_font_family.as_ref().trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(".SystemUIFont") {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        UsageAppearance {
            interface_font_size_px: iface_px,
            code_font_size_px: mono_px,
            window_scale_percent,
            ui_font_family,
            code_font_family,
            reduced_motion,
        }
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

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // On Linux, loading a new system font updates GPUI's TextSystem.
        // Recreating the embedded NSH host refreshes its cached font table.
        let text_system_font_count = cx.text_system().all_font_names().len();
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.text_system_font_count != text_system_font_count)
            && let Some(old_host) = self.nsh_host.take()
        {
            old_host.nsh_view.read(cx).stop();
        }

        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let usage_locale = UsageLocale::from_shared(locale::shared_locale());
        let appearance = self.current_appearance(reduced_motion, cx);
        let ui_scale = appearance.ui_scale();
        let font_scale = appearance.font_scale();
        let nsh_locale = usage_locale_to_nsh_locale(usage_locale);
        let theme_overrides_json = build_usage_nsh_theme_overrides_json(&appearance, cx);

        if self.nsh_host.is_none() {
            let initial = self.build_snapshot(1, usage_locale, appearance.clone(), cx);
            let (bridge, mut command_rx) = UsageBridge::new(initial);
            bridge.set_reduced_motion(reduced_motion);

            let nsh_appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };

            let options = nsh_platform_gpui::AppOptions {
                inline_root: true,
                transparent: true,
                app_id: "ai.vibex.usage".to_owned(),
                appearance: nsh_platform_gpui::Appearance::System,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let overrides_init = theme_overrides_json.clone();
            let nsh_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(options, window, cx);
                view.set_appearance(nsh_appearance, cx);
                let _ = view.set_theme_overrides(Some(&overrides_init), cx);
                view.set_ui_scale(ui_scale, cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(nsh_locale, cx);
                let mut root =
                    nsh_platform_gpui::Root::of::<UsageDashboardRoot>().app_id("ai.vibex.usage");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
                view
            });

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
                _command_task: command_task,
                last_dark: is_dark,
                last_theme_overrides: Some(theme_overrides_json),
                last_ui_scale: ui_scale,
                last_font_scale: font_scale,
                last_nsh_locale: nsh_locale,
                last_locale: usage_locale,
                last_appearance: appearance,
                text_system_font_count,
                revision: 1,
            });
        } else {
            let mut env_changed = false;
            if let Some(host) = self.nsh_host.as_mut() {
                host.bridge.set_reduced_motion(reduced_motion);

                if host.last_dark != is_dark {
                    host.last_dark = is_dark;
                    env_changed = true;
                    let nsh_appearance = if is_dark {
                        nsh_platform_gpui::Appearance::Dark
                    } else {
                        nsh_platform_gpui::Appearance::Light
                    };
                    host.nsh_view.update(cx, |v, cx| {
                        v.set_appearance(nsh_appearance, cx);
                    });
                }

                if host.last_theme_overrides.as_deref() != Some(theme_overrides_json.as_str()) {
                    host.last_theme_overrides = Some(theme_overrides_json.clone());
                    env_changed = true;
                    host.nsh_view.update(cx, |v, cx| {
                        let _ = v.set_theme_overrides(Some(&theme_overrides_json), cx);
                    });
                }

                if (host.last_ui_scale - ui_scale).abs() > 1e-4 {
                    host.last_ui_scale = ui_scale;
                    env_changed = true;
                    host.nsh_view.update(cx, |v, cx| {
                        v.set_ui_scale(ui_scale, cx);
                    });
                }

                if (host.last_font_scale - font_scale).abs() > 1e-4 {
                    host.last_font_scale = font_scale;
                    env_changed = true;
                    host.nsh_view.update(cx, |v, cx| {
                        v.set_font_scale(Some(font_scale), cx);
                    });
                }

                if host.last_nsh_locale != nsh_locale {
                    host.last_nsh_locale = nsh_locale;
                    env_changed = true;
                    host.nsh_view.update(cx, |v, cx| {
                        v.set_locale(nsh_locale, cx);
                    });
                }

                if host.last_locale != usage_locale {
                    host.last_locale = usage_locale;
                    env_changed = true;
                }

                if host.last_appearance != appearance {
                    host.last_appearance = appearance.clone();
                    env_changed = true;
                }
            }

            if self.snapshot_dirty || env_changed {
                let next_rev = self
                    .nsh_host
                    .as_ref()
                    .map(|h| h.revision.saturating_add(1))
                    .unwrap_or(1);
                let next_snapshot = self.build_snapshot(next_rev, usage_locale, appearance, cx);
                if let Some(host) = self.nsh_host.as_mut() {
                    host.revision = next_rev;
                    host.bridge.push_snapshot(next_snapshot);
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
            .child(nsh_view)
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

fn usage_locale_to_nsh_locale(locale: UsageLocale) -> Option<nsh_core::platform::Locale> {
    let tag = match locale {
        UsageLocale::En => "en-US",
        UsageLocale::ZhCn => "zh-CN",
        UsageLocale::ZhTw => "zh-TW",
        UsageLocale::Ja => "ja-JP",
        UsageLocale::Ko => "ko-KR",
        UsageLocale::De => "de-DE",
        UsageLocale::Fr => "fr-FR",
        UsageLocale::Es => "es-ES",
        UsageLocale::PtBr => "pt-BR",
        UsageLocale::Ru => "ru-RU",
    };
    nsh_core::platform::Locale::parse(tag)
}

fn hsla_to_theme_rgba(color: Hsla) -> ThemeRgba {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    ThemeRgba((r << 24) | (g << 16) | (b << 8) | a)
}

fn hsla_to_css_hex(color: Hsla) -> String {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a >= 254 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

fn build_usage_theme_palette<T>(cx: &Context<T>) -> UsageThemePalette {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let composer_surface = crate::theme::semantic_color("composer-surface", is_dark);
    let input_bg = if is_dark {
        crate::motion::mix(
            composer_surface,
            crate::theme::semantic_color("foreground", is_dark),
            0.055,
        )
    } else {
        composer_surface
    };

    let chart_series = [
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-1", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-2", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-3", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-4", is_dark)),
        hsla_to_theme_rgba(crate::theme::semantic_color("chart-5", is_dark)),
    ];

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
        dark: is_dark,
        canvas_bg: hsla_to_theme_rgba(t.background),
        surface_card: hsla_to_theme_rgba(crate::theme::module_surface(is_dark)),
        surface_tile: hsla_to_theme_rgba(crate::theme::module_tile_surface(is_dark)),
        surface_elevated: hsla_to_theme_rgba(t.popover),
        surface_subtle: hsla_to_theme_rgba(t.foreground.opacity(if is_dark {
            0.06
        } else {
            0.055
        })),
        surface_hover: hsla_to_theme_rgba(crate::theme::hover_wash(is_dark)),
        surface_active: hsla_to_theme_rgba(crate::theme::active_wash(is_dark)),
        pill_track: hsla_to_theme_rgba(crate::theme::tab_strip_plate(t)),
        input_bg: hsla_to_theme_rgba(input_bg),
        border: hsla_to_theme_rgba(t.border),
        border_subtle: hsla_to_theme_rgba(t.border.opacity(0.60)),
        border_strong: hsla_to_theme_rgba(t.foreground.opacity(if is_dark { 0.24 } else { 0.22 })),
        fg: hsla_to_theme_rgba(t.foreground),
        fg_secondary: hsla_to_theme_rgba(t.secondary_foreground),
        fg_muted: hsla_to_theme_rgba(t.muted_foreground),
        primary: hsla_to_theme_rgba(t.primary),
        primary_fg: hsla_to_theme_rgba(t.primary_foreground),
        info: hsla_to_theme_rgba(t.info),
        success: hsla_to_theme_rgba(t.success),
        warning: hsla_to_theme_rgba(t.warning),
        danger: hsla_to_theme_rgba(t.danger),
        chart_grid: hsla_to_theme_rgba(t.chart_grid),
        chart_series,
        chart_categories,
    }
}

fn build_usage_nsh_theme_overrides_json<T>(
    appearance: &UsageAppearance,
    cx: &Context<T>,
) -> String {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let mut theme = serde_json::Map::new();
    theme.insert(
        "background".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.background)),
    );
    theme.insert(
        "foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.foreground)),
    );
    theme.insert(
        "card".to_string(),
        serde_json::Value::String(hsla_to_css_hex(crate::theme::module_surface(is_dark))),
    );
    theme.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.foreground)),
    );
    theme.insert(
        "popover".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.popover)),
    );
    theme.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.popover_foreground)),
    );
    theme.insert(
        "primary".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.primary)),
    );
    theme.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.primary_foreground)),
    );
    theme.insert(
        "secondary".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.secondary)),
    );
    theme.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.secondary_foreground)),
    );
    theme.insert(
        "muted".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.muted)),
    );
    theme.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.muted_foreground)),
    );
    theme.insert(
        "accent".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.accent)),
    );
    theme.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.accent_foreground)),
    );
    theme.insert(
        "destructive".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.danger)),
    );
    theme.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.danger_foreground)),
    );
    theme.insert(
        "border".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.border)),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.input)),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.ring)),
    );

    let sans = t.font_family.as_ref().trim();
    if !sans.is_empty() && !sans.eq_ignore_ascii_case(".SystemUIFont") {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.to_string()),
        );
    }
    if let Some(mono) = appearance.code_font_family.as_deref()
        && !mono.trim().is_empty()
    {
        theme.insert(
            "font-mono".to_string(),
            serde_json::Value::String(mono.trim().to_string()),
        );
    }

    serde_json::json!({
        "cssVars": {
            "theme": theme,
        }
    })
    .to_string()
}

/// Losslessly merges per-instance [`AgentUsageStatistics`] payloads into one
/// combined cross-instance view when the Usage dashboard is in `All instances`
/// mode.
pub fn merge_usage_statistics(items: Vec<AgentUsageStatistics>) -> Option<AgentUsageStatistics> {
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
    dimension_rows.sort_by(|left, right| {
        right
            .aggregate
            .total_tokens
            .value
            .unwrap_or(0)
            .cmp(&left.aggregate.total_tokens.value.unwrap_or(0))
            .then_with(|| right.aggregate.requests.cmp(&left.aggregate.requests))
            .then_with(|| left.label.cmp(&right.label))
    });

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
            v.nsh_host.as_ref().unwrap().revision
        });
        assert_eq!(rev_after_first_draw, 1);

        // Redrawing with no state or theme changes must not bump snapshot revision.
        draw_window(cx);
        let rev_after_second_draw =
            view.read_with(cx, |v, _| v.nsh_host.as_ref().unwrap().revision);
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
            assert_eq!(host.revision, 2);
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
            assert_eq!(host.revision, 3);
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
}
