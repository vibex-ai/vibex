//! Desktop Usage Statistics (`用量统计`) Native Shell (`nsh`) host.
//!
//! Mounts [`vibex_usage_ui::UsageDashboardRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, pushing dirty-gated immutable [`UsageSnapshot`]
//! updates (with `Arc`-shared payloads) over a typed [`UsageBridge`] and
//! executing [`UsageCommand`] actions against [`BackendFacade`].
//!
//! All legacy GPUI Kit Usage Statistics views, tables, dropdowns, and plot
//! renderers have been removed.

use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{
    AppContext as _, Context, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Task, Window, div,
};
use gpui_component::ActiveTheme as _;
use vibex_backend::BackendFacade;
use vibex_core::{
    AgentId, AgentSubscriptionQuota, AgentUsageDimension, AgentUsageRange, AgentUsageSortDirection,
    AgentUsageSortMetric, AgentUsageStatistics, AgentUsageStatisticsRequest, ProjectId,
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
    last_font_scale: f32,
    last_nsh_locale: Option<nsh_core::platform::Locale>,
    last_locale: UsageLocale,
    last_appearance: UsageAppearance,
    text_system_font_count: usize,
    revision: u64,
}

pub struct UsageView {
    backend: Option<BackendFacade>,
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
            backend: None,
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
        self.backend = Some(backend);
        self.subscription_quotas = Arc::from([]);
        self.quotas_loaded = false;
        self.quotas_error = None;
        self.mark_dirty();
        self.refresh(cx);
        self.refresh_quotas(false, cx);
    }

    pub fn clear_backend(&mut self, cx: &mut Context<Self>) {
        self.backend = None;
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
        let Some(backend) = self.backend.clone() else {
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
        if self.request.range != range {
            self.request.range = range;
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
        let iface_px = f32::from(t.font_size).round().clamp(11.0, 22.0) as u16;
        let mono_px = f32::from(t.mono_font_size).round().clamp(10.0, 22.0) as u16;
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
            window_scale_percent: 100,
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
            has_backend: self.backend.is_some(),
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
        let font_scale = appearance.ui_font_scale();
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
                app_id: "ai.vibex.usage".to_owned(),
                appearance: nsh_appearance,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let overrides_init = theme_overrides_json.clone();
            let nsh_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(options, window, cx);
                let mut root =
                    nsh_platform_gpui::Root::of::<UsageDashboardRoot>().app_id("ai.vibex.usage");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
                let _ = view.set_theme_overrides(Some(&overrides_init), cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(nsh_locale, cx);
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use vibex_core::{
        AgentUsageAggregate, AgentUsageCacheHitRate, AgentUsageCoverageSummary,
        AgentUsageEffectiveRange, AgentUsageFilterOptions, AgentUsageMetricCoverage,
        AgentUsageMetricValue, AgentUsageStatistics,
    };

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

    #[gpui::test]
    fn usage_view_mounts_nsh_host_and_skips_redundant_snapshot_pushes(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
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
    }

    #[gpui::test]
    fn usage_view_handles_nsh_commands_for_range_dimension_filters_and_sort(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (view, cx) = cx.add_window_view(|_, _| UsageView::new());

        view.update(cx, |this, cx| {
            this.handle_nsh_command(UsageCommand::ChooseRange(AgentUsageRange::Last7Days), cx);
            assert_eq!(this.request.range, AgentUsageRange::Last7Days);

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

    #[gpui::test]
    fn usage_view_pushes_updated_statistics_snapshot_when_state_changes(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (view, cx) = cx.add_window_view(|_, _| UsageView::new());

        draw_window(cx);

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
}
