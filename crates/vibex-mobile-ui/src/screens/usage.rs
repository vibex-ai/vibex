//! Native mobile Usage Statistics (`用量统计`) screen.
//!
//! Mobile-adapted counterpart to desktop `vibex-usage-ui`:
//! - Preset time ranges (`Today`, `7 days`, `30 days`, `All`) instead of desktop's
//!   dual-calendar custom range popover.
//! - Multi-select cross-filters (Agent, Model, Source, Project) presented in a
//!   native `bottom_sheet` instead of anchored desktop dropdowns.
//! - 2x2 KPI summary grid, GPU-accelerated `nsh` Canvas stacked bar trend chart
//!   with tap-to-inspect bucket details (instead of hover-only tooltips), and a
//!   GPU Canvas token composition donut chart.
//! - Live Agent subscription quota cards with progress bars, reset countdowns,
//!   and on-demand force refresh.
//! - Mobile-friendly ranked breakdown cards (`Models`, `Agents`, `Projects`,
//!   `Sources`) replacing desktop's 7-column wide table.

use std::{
    f32::consts::{FRAC_PI_2, TAU},
    rc::Rc,
    sync::Arc,
};

use nsh_base::button;
use nsh_core::{
    canvas::{CanvasTextAlign, CanvasTextBaseline},
    element::{ImageSrc, Painter, canvas},
    prelude::*,
};

use crate::{
    copy, theme,
    ui::{
        action, field,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
};

/// Semantic accent tone for usage badges, bars, and quota windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UsageTone {
    #[default]
    Neutral,
    Success,
    Warning,
    Danger,
    Accent,
    Purple,
    Cyan,
}

impl UsageTone {
    pub(crate) fn color(self) -> Hsla {
        match self {
            Self::Neutral => theme::text_muted(),
            Self::Success => theme::accent_success(),
            Self::Warning => theme::accent_yellow(),
            Self::Danger => theme::accent_red(),
            Self::Accent => theme::accent_blue(),
            Self::Purple => theme::accent_purple(),
            Self::Cyan => theme::accent_cyan(),
        }
    }
}

/// Time range presets offered on mobile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UsageRangeView {
    Today,
    #[default]
    Last7Days,
    Last30Days,
    AllTime,
}

impl UsageRangeView {
    pub const ALL: [Self; 4] = [
        Self::Today,
        Self::Last7Days,
        Self::Last30Days,
        Self::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => copy::text("Today", "今天", "今天"),
            Self::Last7Days => copy::text("7 days", "7 天", "7 天"),
            Self::Last30Days => copy::text("30 days", "30 天", "30 天"),
            Self::AllTime => copy::text("All", "全部", "全部"),
        }
    }
}

/// Filter category presented inside the mobile Usage filter sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UsageFilterKindView {
    Agent,
    Model,
    ModelSource,
    Project,
}

impl UsageFilterKindView {
    pub const ALL: [Self; 4] = [Self::Agent, Self::Model, Self::ModelSource, Self::Project];

    pub fn label(self) -> &'static str {
        match self {
            Self::Agent => copy::text("Agent", "Agent", "Agent"),
            Self::Model => copy::text("Model", "模型", "模型"),
            Self::ModelSource => copy::text("Model source", "模型来源", "模型來源"),
            Self::Project => copy::text("Project", "项目", "專案"),
        }
    }
}

/// One selectable filter option returned by the authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageFilterOptionView {
    pub id: String,
    pub label: String,
}

/// Available filter choices grouped by category.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageFilterOptionsView {
    pub agents: Vec<UsageFilterOptionView>,
    pub models: Vec<UsageFilterOptionView>,
    pub model_sources: Vec<UsageFilterOptionView>,
    pub projects: Vec<UsageFilterOptionView>,
}

impl UsageFilterOptionsView {
    pub fn for_kind(&self, kind: UsageFilterKindView) -> &[UsageFilterOptionView] {
        match kind {
            UsageFilterKindView::Agent => &self.agents,
            UsageFilterKindView::Model => &self.models,
            UsageFilterKindView::ModelSource => &self.model_sources,
            UsageFilterKindView::Project => &self.projects,
        }
    }
}

/// Active filter chip displayed below the range bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageActiveFilterChipView {
    pub kind: UsageFilterKindView,
    pub id: String,
    pub label: String,
}

/// Currently applied filter selections.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageActiveFiltersView {
    pub agent_ids: Vec<String>,
    pub model_ids: Vec<String>,
    pub model_source_ids: Vec<String>,
    pub project_ids: Vec<String>,
    pub chips: Vec<UsageActiveFilterChipView>,
}

impl UsageActiveFiltersView {
    pub fn contains(&self, kind: UsageFilterKindView, id: &str) -> bool {
        let slice = match kind {
            UsageFilterKindView::Agent => &self.agent_ids,
            UsageFilterKindView::Model => &self.model_ids,
            UsageFilterKindView::ModelSource => &self.model_source_ids,
            UsageFilterKindView::Project => &self.project_ids,
        };
        slice.iter().any(|v| v == id)
    }

    pub fn count(&self) -> usize {
        self.chips.len()
    }
}

/// Top 2x2 KPI summary numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageSummaryKpisView {
    pub total_tokens: String,
    pub total_tokens_detail: String,
    pub turns: String,
    pub turns_detail: String,
    pub cache_hit_rate: String,
    pub cache_hit_detail: String,
    pub output_tokens: String,
    pub output_detail: String,
}

/// One bucket along the trend chart X-axis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageTrendBucketView {
    pub label: String,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub requests: u64,
    pub total_text: String,
    pub input_text: String,
    pub output_text: String,
    pub cached_text: String,
}

/// One slice in the token composition donut & legend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageCompositionSliceView {
    pub label: String,
    pub value: u64,
    pub value_text: String,
    pub share_text: String,
    pub tone: UsageTone,
}

/// Ranked breakdown tab on mobile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UsageRankedTabView {
    #[default]
    Models,
    Agents,
    Projects,
    Sources,
}

impl UsageRankedTabView {
    pub const ALL: [Self; 4] = [Self::Models, Self::Agents, Self::Projects, Self::Sources];

    pub fn label(self) -> &'static str {
        match self {
            Self::Models => copy::text("Models", "模型", "模型"),
            Self::Agents => copy::text("Agents", "Agent", "Agent"),
            Self::Projects => copy::text("Projects", "项目", "專案"),
            Self::Sources => copy::text("Sources", "来源", "來源"),
        }
    }
}

/// One ranked breakdown row rendered with a proportional bar.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRankedRowView {
    pub id: String,
    pub label: String,
    pub secondary_label: Option<String>,
    pub total_text: String,
    pub detail_text: String,
    pub share_ratio: f32,
    pub share_text: String,
    pub requests: u64,
    pub agent_brand: Option<String>,
}

/// One rolling or billing quota window for an Agent subscription.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageQuotaWindowView {
    pub label: String,
    pub used_percent: f32,
    pub remaining_text: String,
    pub reset_text: Option<String>,
    pub tone: UsageTone,
    pub unlimited: bool,
}

/// One reported credit balance for an Agent subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageQuotaBalanceView {
    pub label: String,
    pub amount_text: String,
}

/// Subscription quota card for one Agent.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageQuotaCardView {
    pub agent_id: String,
    pub agent_label: String,
    pub status_label: String,
    pub status_tone: UsageTone,
    pub active: bool,
    pub account_label: Option<String>,
    pub plan_label: Option<String>,
    pub windows: Vec<UsageQuotaWindowView>,
    pub balances: Vec<UsageQuotaBalanceView>,
    pub note: Option<String>,
}

/// Projected usage payload consumed by [`usage_page`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageSnapshotView {
    pub has_data: bool,
    pub range_subtitle: String,
    pub kpis: UsageSummaryKpisView,
    pub trend_buckets: Vec<UsageTrendBucketView>,
    pub composition: Vec<UsageCompositionSliceView>,
    pub ranked_models: Vec<UsageRankedRowView>,
    pub ranked_agents: Vec<UsageRankedRowView>,
    pub ranked_projects: Vec<UsageRankedRowView>,
    pub ranked_sources: Vec<UsageRankedRowView>,
    pub filter_options: UsageFilterOptionsView,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TrendMode {
    #[default]
    Stacked,
    Total,
}

type Action = Rc<dyn Fn()>;

/// Reactive state and callbacks for the mobile Usage Statistics page.
#[derive(Clone)]
pub struct UsageHost {
    pub open: Signal<bool>,
    pub loading: Signal<bool>,
    pub stale: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub runtime_label: Signal<Option<SharedString>>,
    pub range: Signal<UsageRangeView>,
    pub filters: Signal<UsageActiveFiltersView>,
    pub snapshot: Signal<UsageSnapshotView>,
    pub quotas: Signal<Vec<UsageQuotaCardView>>,
    pub quotas_loading: Signal<bool>,
    pub quotas_error: Signal<Option<SharedString>>,
    pub on_open: Action,
    pub on_close: Action,
    pub on_refresh: Action,
    pub on_refresh_quotas: Action,
    pub on_select_range: Rc<dyn Fn(UsageRangeView)>,
    pub on_toggle_filter: Rc<dyn Fn(UsageFilterKindView, String)>,
    pub on_clear_filters: Action,
    pub on_clear_error: Action,
}

impl UsageHost {
    /// Inert placeholder host used by headless fixture tests.
    pub fn empty() -> Self {
        let noop: Action = Rc::new(|| {});
        Self {
            open: signal(false),
            loading: signal(false),
            stale: signal(false),
            error: signal(None),
            runtime_label: signal(None),
            range: signal(UsageRangeView::Last7Days),
            filters: signal(UsageActiveFiltersView::default()),
            snapshot: signal(UsageSnapshotView::default()),
            quotas: signal(Vec::new()),
            quotas_loading: signal(false),
            quotas_error: signal(None),
            on_open: noop.clone(),
            on_close: noop.clone(),
            on_refresh: noop.clone(),
            on_refresh_quotas: noop.clone(),
            on_select_range: Rc::new(|_| {}),
            on_toggle_filter: Rc::new(|_, _| {}),
            on_clear_filters: noop.clone(),
            on_clear_error: noop,
        }
    }
}

/// Full-height native mobile Usage Statistics page mounted in `ShellPage::Home`.
pub fn usage_page(host: UsageHost) -> impl IntoElement {
    let loading = host.loading;
    let stale = host.stale;
    let error = host.error;
    let runtime_label = host.runtime_label;
    let range = host.range;
    let filters = host.filters;
    let snapshot = host.snapshot;
    let quotas = host.quotas;
    let quotas_loading = host.quotas_loading;
    let quotas_error = host.quotas_error;

    // Local presentation state (strictly UI-only).
    let filter_sheet_open = signal(false);
    let filter_sheet_tab = signal(UsageFilterKindView::Agent);
    let trend_mode = signal(TrendMode::Stacked);
    let selected_bucket = signal(None::<usize>);
    let chart_width = signal(340.0_f32);
    let ranked_tab = signal(UsageRankedTabView::Models);
    let ranked_search = signal(String::new());
    let quotas_show_all = signal(false);

    // Clear selected bucket when range or snapshot changes.
    effect(move || {
        let count = snapshot.with(|s| s.trend_buckets.len());
        if let Some(idx) = selected_bucket.get_untracked()
            && idx >= count
        {
            selected_bucket.set(None);
        }
    });

    let on_close = host.on_close.clone();
    let on_refresh = host.on_refresh.clone();
    let on_refresh_quotas = host.on_refresh_quotas.clone();
    let on_select_range = host.on_select_range.clone();
    let on_toggle_filter = host.on_toggle_filter.clone();
    let on_clear_filters = host.on_clear_filters.clone();
    let on_clear_error = host.on_clear_error.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .bg(theme::block_page)
        .pt_safe_area()
        .pb_keyboard_plus(px(theme::SPACING_SM))
        .test_id("usage-page")
        // Header bar: Back + Title/Subtitle + Filter + Refresh
        .child(
            view()
                .flex_shrink_0()
                .min_h(px(theme::HEADER_HEIGHT))
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    surface::round_button(
                        icon!("chevron-left"),
                        copy::text("Back", "返回", "返回"),
                        move || {
                            dismiss_keyboard();
                            if filter_sheet_open.get_untracked() {
                                filter_sheet_open.set(false);
                            } else {
                                on_close();
                            }
                        },
                    )
                    .test_id("usage-back-button"),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(copy::text("Usage Statistics", "用量统计", "用量統計"))
                                .truncate()
                                .text_size(px(theme::font_heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                let span = snapshot.with(|s| s.range_subtitle.clone());
                                let host_name = runtime_label.get();
                                let is_stale = stale.get();
                                let mut parts = Vec::new();
                                if let Some(name) = host_name
                                    && !name.is_empty()
                                {
                                    parts.push(name.to_string());
                                }
                                if !span.is_empty() {
                                    parts.push(span);
                                }
                                if is_stale {
                                    parts.push(
                                        copy::text("Updating", "待刷新", "待更新").to_string(),
                                    );
                                }
                                if parts.is_empty() {
                                    range.get().label().to_string()
                                } else {
                                    parts.join(" · ")
                                }
                            })
                            .truncate()
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted),
                        ),
                )
                .child(
                    view()
                        .relative()
                        .child(
                            surface::round_button(
                                icon!("funnel"),
                                copy::text("Filters", "筛选", "篩選"),
                                move || {
                                    dismiss_keyboard();
                                    filter_sheet_open.set(true);
                                },
                            )
                            .test_id("usage-filter-button"),
                        )
                        .child(when(
                            move || filters.with(|f| f.count() > 0),
                            move || {
                                view()
                                    .absolute()
                                    .top(px(1.0))
                                    .right(px(1.0))
                                    .min_w(px(16.0))
                                    .h(px(16.0))
                                    .px(px(4.0))
                                    .rounded_full()
                                    .bg(theme::accent_blue)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(move || filters.with(|f| f.count().to_string()))
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::primary_foreground),
                                    )
                            },
                        )),
                )
                .child(
                    surface::round_button(
                        icon!("refresh"),
                        copy::text("Refresh", "刷新", "重新整理"),
                        move || on_refresh(),
                    )
                    .disabled(move || loading.get())
                    .test_id("usage-refresh-button"),
                ),
        )
        // Preset time range pills
        .child(
            view()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .p(px(3.0))
                        .rounded(px(theme::RADIUS_BUTTON))
                        .bg(theme::fill)
                        .children(UsageRangeView::ALL.into_iter().map({
                            let on_select_range = on_select_range.clone();
                            move |preset| {
                                let on_select_range = on_select_range.clone();
                                let active = move || range.get() == preset;
                                button()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h(px(34.0))
                                    .rounded(px(theme::RADIUS_CARD))
                                    .items_center()
                                    .justify_center()
                                    .bg(move || {
                                        if active() {
                                            theme::block_surface()
                                        } else {
                                            clear_bg()
                                        }
                                    })
                                    .active(|s| s.opacity(0.75))
                                    .on_press(move || {
                                        selected_bucket.set(None);
                                        on_select_range(preset);
                                    })
                                    .child(
                                        text(preset.label())
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                if active() {
                                                    theme::foreground()
                                                } else {
                                                    theme::text_secondary()
                                                }
                                            }),
                                    )
                            }
                        })),
                ),
        )
        // Active filter chips bar (only when filters are set)
        .child(when(move || filters.with(|f| f.count() > 0), {
            let on_toggle_filter = on_toggle_filter.clone();
            let on_clear_filters = on_clear_filters.clone();
            move || {
                let on_toggle_filter = on_toggle_filter.clone();
                let on_clear_filters = on_clear_filters.clone();
                dynamic(move || {
                    let chips = filters.with(|f| f.chips.clone());
                    let on_toggle_filter = on_toggle_filter.clone();
                    let on_clear_filters = on_clear_filters.clone();
                    scroll()
                        .horizontal()
                        .flex_shrink_0()
                        .px(px(theme::SPACING_MD))
                        .pb(px(theme::SPACING_SM))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .children(chips.into_iter().map(move |chip| {
                                    let on_toggle_filter = on_toggle_filter.clone();
                                    let kind = chip.kind;
                                    let id = chip.id.clone();
                                    button()
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .rounded_full()
                                        .bg(theme::tint(theme::accent_blue()))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .active(|s| s.opacity(0.7))
                                        .on_press(move || on_toggle_filter(kind, id.clone()))
                                        .child(
                                            text(format!("{}: {}", kind.label(), chip.label))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::accent_blue),
                                        )
                                        .child(
                                            svg(icon!("x"))
                                                .size(px(11.0))
                                                .text_color(theme::accent_blue),
                                        )
                                }))
                                .child(
                                    button()
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .rounded_full()
                                        .bg(theme::fill)
                                        .items_center()
                                        .justify_center()
                                        .active(|s| s.opacity(0.7))
                                        .on_press(move || on_clear_filters())
                                        .child(
                                            text(copy::text("Clear", "清除", "清除"))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_secondary),
                                        ),
                                ),
                        )
                        .into_element()
                })
            }
        }))
        // Scrollable dashboard content
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(theme::SPACING_MD))
                    .px(px(theme::SPACING_MD))
                    .pb_safe_area_plus(px(theme::SPACING_XL))
                    // Error banner
                    .child(when(move || error.with(Option::is_some), {
                        let on_clear_error = on_clear_error.clone();
                        move || {
                            let on_clear_error = on_clear_error.clone();
                            error_banner(move || error.get().unwrap_or_default(), on_clear_error)
                        }
                    }))
                    // Main content
                    .child(dynamic({
                        let on_refresh_quotas = on_refresh_quotas.clone();
                        move || {
                            let snap = snapshot.get();
                            let is_loading = loading.get();
                            let quota_items = quotas.get();
                            let q_loading = quotas_loading.get();
                            let q_err = quotas_error.get();

                            if !snap.has_data && is_loading {
                                return loading_placeholder().into_element();
                            }

                            let mut body = view().w_full().flex_col().gap(px(theme::SPACING_MD));

                            if snap.has_data {
                                // 1. KPI Summary 2x2 grid
                                body = body.child(kpi_summary_grid(&snap.kpis));

                                // 2. Trend chart card
                                body = body.child(trend_chart_card(
                                    snap.trend_buckets.clone(),
                                    trend_mode,
                                    selected_bucket,
                                    chart_width,
                                ));

                                // 3. Token composition donut card
                                if !snap.composition.is_empty() {
                                    body = body.child(composition_card(snap.composition.clone()));
                                }

                                // 4. Subscription Quotas card
                                if !quota_items.is_empty() || q_loading || q_err.is_some() {
                                    body = body.child(quotas_card(
                                        quota_items.clone(),
                                        q_loading,
                                        q_err.clone(),
                                        quotas_show_all,
                                        on_refresh_quotas.clone(),
                                    ));
                                }

                                // 5. Ranked breakdown card
                                body = body.child(ranked_breakdown_card(
                                    snap.clone(),
                                    ranked_tab,
                                    ranked_search,
                                ));
                            } else {
                                if !quota_items.is_empty() || q_loading || q_err.is_some() {
                                    body = body.child(quotas_card(
                                        quota_items,
                                        q_loading,
                                        q_err,
                                        quotas_show_all,
                                        on_refresh_quotas.clone(),
                                    ));
                                }
                                body = body.child(empty_usage_card());
                            }

                            body.into_element()
                        }
                    })),
            ),
        )
        // Filter Bottom Sheet
        .child(filter_sheet(
            filter_sheet_open,
            filter_sheet_tab,
            snapshot,
            filters,
            on_toggle_filter,
            on_clear_filters,
        ))
}

fn error_banner(
    message: impl Fn() -> SharedString + 'static,
    on_dismiss: Action,
) -> impl IntoElement {
    view()
        .w_full()
        .px(px(theme::SPACING_MD))
        .py(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::tint(theme::accent_red()))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(
            svg(icon!("triangle-alert"))
                .size(px(16.0))
                .flex_shrink_0()
                .text_color(theme::accent_red),
        )
        .child(
            text(message)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .text_color(theme::accent_red),
        )
        .child(
            button()
                .size(px(28.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .on_press(move || on_dismiss())
                .child(svg(icon!("x")).size(px(14.0)).text_color(theme::accent_red)),
        )
}

fn loading_placeholder() -> impl IntoElement {
    let skeleton_card = |h: f32| {
        surface::card()
            .p(px(theme::SPACING_MD))
            .gap(px(theme::SPACING_SM))
            .child(
                view()
                    .w(px(96.0))
                    .h(px(12.0))
                    .rounded(px(6.0))
                    .bg(theme::fill),
            )
            .child(
                view()
                    .w_full()
                    .h(px(h))
                    .rounded(px(8.0))
                    .bg(theme::block_inset),
            )
    };

    view()
        .w_full()
        .flex_col()
        .gap(px(theme::SPACING_MD))
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(view().flex_1().child(skeleton_card(36.0)))
                .child(view().flex_1().child(skeleton_card(36.0))),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(view().flex_1().child(skeleton_card(36.0)))
                .child(view().flex_1().child(skeleton_card(36.0))),
        )
        .child(skeleton_card(140.0))
        .child(skeleton_card(120.0))
}

fn empty_usage_card() -> impl IntoElement {
    surface::card()
        .p(px(theme::SPACING_XL))
        .items_center()
        .justify_center()
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .size(px(44.0))
                .rounded_full()
                .bg(theme::fill)
                .items_center()
                .justify_center()
                .child(
                    svg(icon!("chart-column"))
                        .size(px(20.0))
                        .text_color(theme::text_muted),
                ),
        )
        .child(
            text(copy::text(
                "No usage data in this period",
                "当前时间范围内暂无用量数据",
                "目前時間範圍內尚無用量資料",
            ))
            .text_size(px(theme::font_detail()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::foreground),
        )
        .child(
            text(copy::text(
                "Run a session or switch to a wider time range.",
                "运行一次会话，或切换到更长的时间范围查看。",
                "執行一次工作階段，或切換至更長的時間範圍查看。",
            ))
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        )
}

fn kpi_tile(
    label: &'static str,
    value: String,
    detail: String,
    accent: UsageTone,
) -> impl IntoElement {
    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .size(px(7.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(accent.color()),
                )
                .child(
                    text(label)
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted),
                ),
        )
        .child(
            text(value)
                .truncate()
                .text_size(px(theme::font_title()))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(theme::foreground),
        )
        .child(
            text(detail)
                .truncate()
                .text_size(px(theme::font_hint()))
                .tabular_nums()
                .text_color(theme::text_secondary),
        )
}

fn kpi_summary_grid(kpis: &UsageSummaryKpisView) -> impl IntoElement {
    view()
        .w_full()
        .flex_col()
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    copy::text("Total tokens", "总 Tokens", "總 Tokens"),
                    kpis.total_tokens.clone(),
                    kpis.total_tokens_detail.clone(),
                    UsageTone::Accent,
                )))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    copy::text("Turns", "请求轮次", "請求輪次"),
                    kpis.turns.clone(),
                    kpis.turns_detail.clone(),
                    UsageTone::Success,
                ))),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    copy::text("Cache hit", "缓存命中率", "快取命中率"),
                    kpis.cache_hit_rate.clone(),
                    kpis.cache_hit_detail.clone(),
                    UsageTone::Purple,
                )))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    copy::text("Output", "输出 Tokens", "輸出 Tokens"),
                    kpis.output_tokens.clone(),
                    kpis.output_detail.clone(),
                    UsageTone::Warning,
                ))),
        )
}

fn trend_chart_card(
    buckets: Vec<UsageTrendBucketView>,
    mode_sig: Signal<TrendMode>,
    selected_bucket: Signal<Option<usize>>,
    width_sig: Signal<f32>,
) -> impl IntoElement {
    let buckets_arc: Arc<[UsageTrendBucketView]> = buckets.into();
    let has_values = buckets_arc.iter().any(|b| b.total_tokens > 0);
    let bucket_count = buckets_arc.len();

    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(theme::SPACING_SM))
        .child(
            text(copy::text("Token trend", "用量趋势", "用量趨勢"))
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .p(px(2.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .child(small_mode_chip(
                    copy::text("Split", "构成", "構成"),
                    move || mode_sig.get() == TrendMode::Stacked,
                    move || mode_sig.set(TrendMode::Stacked),
                ))
                .child(small_mode_chip(
                    copy::text("Total", "总量", "總量"),
                    move || mode_sig.get() == TrendMode::Total,
                    move || mode_sig.set(TrendMode::Total),
                )),
        );

    let legend = dynamic(move || {
        let mode = mode_sig.get();
        let mut row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0));
        if mode == TrendMode::Total {
            row = row.child(legend_dot(
                copy::text("Total", "总量", "總量"),
                theme::accent_blue(),
            ));
        } else {
            row = row
                .child(legend_dot(
                    copy::text("Input", "输入", "輸入"),
                    theme::accent_blue(),
                ))
                .child(legend_dot(
                    copy::text("Output", "输出", "輸出"),
                    theme::accent_yellow(),
                ))
                .child(legend_dot(
                    copy::text("Cache", "缓存", "快取"),
                    theme::accent_purple(),
                ));
        }
        row.into_element()
    });

    let chart_h = 168.0_f32;
    let axis_left = 40.0_f32;
    let axis_right = 8.0_f32;
    let axis_top = 10.0_f32;
    let axis_bottom = 22.0_f32;

    let p_buckets = buckets_arc.clone();
    let chart_canvas = canvas(move || {
        let w = width_sig.get().max(220.0);
        let plot_w = (w - axis_left - axis_right).max(1.0);
        let plot_h = (chart_h - axis_top - axis_bottom).max(1.0);
        let mode = mode_sig.get();
        let active_idx = selected_bucket.get();

        let mut max_val: u64 = 0;
        for b in p_buckets.iter() {
            let v = match mode {
                TrendMode::Total => b.total_tokens,
                TrendMode::Stacked => {
                    (b.input_tokens + b.output_tokens + b.cached_tokens).max(b.total_tokens)
                }
            };
            max_val = max_val.max(v);
        }
        let y_max = nice_axis_upper(max_val, 1_000);

        let grid_color = theme::hairline();
        let label_color = theme::text_muted();
        let c_input = theme::accent_blue();
        let c_output = theme::accent_yellow();
        let c_cache = theme::accent_purple();
        let c_highlight = theme::foreground().alpha(0.08);

        let mut p = Painter::new();
        p = p
            .font("10px sans-serif")
            .text_align(CanvasTextAlign::Right)
            .text_baseline(CanvasTextBaseline::Middle);

        let ticks = [0_u64, y_max / 2, y_max];
        for (i, tick) in ticks.iter().enumerate() {
            let ratio = *tick as f32 / y_max.max(1) as f32;
            let y = axis_top + plot_h * (1.0 - ratio);
            p = p
                .save()
                .begin_path()
                .stroke_style(grid_color)
                .line_width(1.0);
            if i > 0 {
                p = p.line_dash(&[px(3.0), px(3.0)]);
            }
            p = p
                .move_to(axis_left, y)
                .line_to(axis_left + plot_w, y)
                .stroke()
                .restore()
                .fill_style(label_color)
                .fill_text(&format_axis_compact(*tick), axis_left - 6.0, y);
        }

        if p_buckets.is_empty() {
            return p;
        }

        let n = p_buckets.len();
        let slot_w = plot_w / n as f32;
        let bar_w = (slot_w * 0.62).clamp(4.0, 26.0);

        // X-axis label step: at most ~5 labels on mobile width
        let step = (n / 4).max(1);

        for (i, b) in p_buckets.iter().enumerate() {
            let slot_x = axis_left + i as f32 * slot_w;
            let bar_x = slot_x + (slot_w - bar_w) * 0.5;

            if active_idx == Some(i) {
                p = p
                    .fill_style(c_highlight)
                    .fill_rect(slot_x, axis_top, slot_w, plot_h);
            }

            let alpha = if active_idx.is_some() && active_idx != Some(i) {
                0.45_f32
            } else {
                1.0_f32
            };

            match mode {
                TrendMode::Total => {
                    if b.total_tokens > 0 {
                        let h = ((b.total_tokens as f32 / y_max.max(1) as f32) * plot_h).max(2.0);
                        let y = axis_top + plot_h - h;
                        p = p
                            .fill_style(c_input.alpha(alpha))
                            .fill_rect(bar_x, y, bar_w, h);
                    }
                }
                TrendMode::Stacked => {
                    let segments = [
                        (b.input_tokens, c_input),
                        (b.output_tokens, c_output),
                        (b.cached_tokens, c_cache),
                    ];
                    let sum: u64 = segments.iter().map(|(v, _)| *v).sum();
                    if sum == 0 && b.total_tokens > 0 {
                        let h = ((b.total_tokens as f32 / y_max.max(1) as f32) * plot_h).max(2.0);
                        let y = axis_top + plot_h - h;
                        p = p
                            .fill_style(c_input.alpha(alpha))
                            .fill_rect(bar_x, y, bar_w, h);
                    } else {
                        let mut acc_h = 0.0_f32;
                        for (val, col) in segments {
                            if val == 0 {
                                continue;
                            }
                            let seg_h = ((val as f32 / y_max.max(1) as f32) * plot_h).max(1.5);
                            let y = axis_top + plot_h - acc_h - seg_h;
                            p = p
                                .fill_style(col.alpha(alpha))
                                .fill_rect(bar_x, y, bar_w, seg_h);
                            acc_h += seg_h;
                        }
                    }
                }
            }

            let show_label = i == 0 || i + 1 == n || (i % step == 0 && i + step / 2 + 1 < n);
            if show_label {
                let cx = slot_x + slot_w * 0.5;
                p = p
                    .fill_style(label_color)
                    .text_align(CanvasTextAlign::Center)
                    .text_baseline(CanvasTextBaseline::Top)
                    .fill_text(&b.label, cx, axis_top + plot_h + 6.0);
            }
        }

        p
    });

    let inspect_buckets = buckets_arc.clone();
    let inspection_strip = dynamic(move || {
        let Some(idx) = selected_bucket.get() else {
            return view()
                .w_full()
                .child(
                    text(copy::text(
                        "Tap a bar to inspect details",
                        "点击柱状图查看具体时段明细",
                        "點擊長條圖檢視該時段明細",
                    ))
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
                )
                .into_element();
        };
        let Some(b) = inspect_buckets.get(idx) else {
            return view().into_element();
        };
        view()
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(theme::RADIUS_CARD))
            .bg(theme::fill)
            .flex_col()
            .gap(px(3.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(format!("{} · {}", b.label, b.total_text))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(theme::foreground),
                    )
                    .child(
                        text(copy::fill(
                            "{n} turns",
                            "{n} 轮",
                            "{n} 輪",
                            &[("n", b.requests.to_string())],
                        ))
                        .text_size(px(theme::font_hint()))
                        .tabular_nums()
                        .text_color(theme::text_muted),
                    ),
            )
            .child(
                text(format!(
                    "{} {} · {} {} · {} {}",
                    copy::text("In", "输入", "輸入"),
                    b.input_text,
                    copy::text("Out", "输出", "輸出"),
                    b.output_text,
                    copy::text("Cache", "缓存", "快取"),
                    b.cached_text,
                ))
                .text_size(px(theme::font_hint()))
                .tabular_nums()
                .text_color(theme::text_secondary),
            )
            .into_element()
    });

    let mut card = surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_SM))
        .child(header)
        .child(legend);

    if !has_values || bucket_count == 0 {
        card = card.child(
            view()
                .w_full()
                .h(px(110.0))
                .items_center()
                .justify_center()
                .child(
                    text(copy::text(
                        "No trend activity yet",
                        "暂无趋势数据",
                        "尚無趨勢資料",
                    ))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_muted),
                ),
        );
    } else {
        card = card
            .child(
                view()
                    .w_full()
                    .h(px(chart_h))
                    .relative()
                    .on_layout(move |bounds: &Bounds<Points>| {
                        let w = bounds.size.width.0;
                        if w.is_finite() && w > 0.0 && (width_sig.get_untracked() - w).abs() > 1.0 {
                            width_sig.set(w);
                        }
                    })
                    .on_press(move |event: &PressEvent| {
                        let w = width_sig.get_untracked().max(220.0);
                        let plot_w = (w - axis_left - axis_right).max(1.0);
                        let rel_x = event.position.x.0 - axis_left;
                        if rel_x >= 0.0 && rel_x <= plot_w && bucket_count > 0 {
                            let idx = ((rel_x / plot_w) * bucket_count as f32).floor() as usize;
                            let clamped = idx.min(bucket_count - 1);
                            if selected_bucket.get_untracked() == Some(clamped) {
                                selected_bucket.set(None);
                            } else {
                                selected_bucket.set(Some(clamped));
                            }
                        }
                    })
                    .child(chart_canvas.size_full()),
            )
            .child(inspection_strip);
    }

    card
}

fn composition_card(slices: Vec<UsageCompositionSliceView>) -> impl IntoElement {
    let slices_arc: Arc<[UsageCompositionSliceView]> = slices.into();
    let total: u64 = slices_arc.iter().map(|s| s.value).sum();
    let donut_size = 92.0_f32;

    let p_slices = slices_arc.clone();
    let donut = canvas(move || {
        let mut p = Painter::new();
        let cx = donut_size * 0.5;
        let cy = donut_size * 0.5;
        let radius = 36.0_f32;
        let stroke = 12.0_f32;

        if total == 0 {
            p = p
                .begin_path()
                .stroke_style(theme::fill())
                .line_width(stroke)
                .arc(cx, cy, radius, 0.0, TAU)
                .stroke();
            return p;
        }

        let mut start = -FRAC_PI_2;
        for slice in p_slices.iter() {
            if slice.value == 0 {
                continue;
            }
            let sweep = (slice.value as f32 / total as f32) * TAU;
            p = p
                .begin_path()
                .stroke_style(slice.tone.color())
                .line_width(stroke)
                .arc(cx, cy, radius, start, start + sweep)
                .stroke();
            start += sweep;
        }
        p
    });

    let mut rows = view().flex_1().min_w(px(0.0)).flex_col().gap(px(8.0));
    for slice in slices_arc.iter() {
        rows = rows.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .size(px(8.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(slice.tone.color()),
                )
                .child(
                    text(slice.label.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_secondary),
                )
                .child(
                    text(slice.value_text.clone())
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme::foreground),
                )
                .child(
                    view().w(px(40.0)).flex_row().justify_end().child(
                        text(slice.share_text.clone())
                            .text_size(px(theme::font_hint()))
                            .tabular_nums()
                            .text_color(theme::text_muted),
                    ),
                ),
        );
    }

    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_MD))
        .child(
            text(copy::text("Token composition", "Token 构成", "Token 構成"))
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_LG))
                .child(
                    view()
                        .size(px(donut_size))
                        .flex_shrink_0()
                        .child(donut.size_full()),
                )
                .child(rows),
        )
}

fn quotas_card(
    items: Vec<UsageQuotaCardView>,
    loading: bool,
    error: Option<SharedString>,
    show_all: Signal<bool>,
    on_refresh: Action,
) -> impl IntoElement {
    let active_count = items.iter().filter(|q| q.active).count();
    let inactive_count = items.len().saturating_sub(active_count);
    let show_inactive = show_all.get() || active_count == 0;
    let visible: Vec<UsageQuotaCardView> = items
        .into_iter()
        .filter(|q| show_inactive || q.active)
        .collect();

    let mut card = surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(copy::text("Subscription quotas", "订阅额度", "訂閱額度"))
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(when(
                            move || inactive_count > 0 && active_count > 0,
                            move || {
                                action::link(
                                    move || {
                                        if show_all.get() {
                                            copy::text("Active only", "仅活跃", "僅活躍")
                                                .to_string()
                                        } else {
                                            copy::fill(
                                                "All ({n})",
                                                "全部 ({n})",
                                                "全部 ({n})",
                                                &[(
                                                    "n",
                                                    (active_count + inactive_count).to_string(),
                                                )],
                                            )
                                        }
                                    },
                                    move || show_all.update(|v| *v = !*v),
                                )
                            },
                        ))
                        .child(
                            button()
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(theme::RADIUS_CONTROL))
                                .bg(theme::fill)
                                .disabled(move || loading)
                                .items_center()
                                .justify_center()
                                .active(|s| s.opacity(0.7))
                                .on_press(move || on_refresh())
                                .child(
                                    text(if loading {
                                        copy::text("Refreshing…", "刷新中…", "更新中…")
                                    } else {
                                        copy::text("Refresh", "刷新", "重新整理")
                                    })
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text_secondary),
                                ),
                        ),
                ),
        );

    if let Some(err) = error {
        card = card.child(
            text(err)
                .text_size(px(theme::font_hint()))
                .text_color(theme::accent_red),
        );
    }

    if visible.is_empty() {
        card = card.child(
            text(if loading {
                copy::text(
                    "Checking Agent quotas…",
                    "正在获取订阅额度…",
                    "正在取得訂閱額度…",
                )
            } else {
                copy::text(
                    "No active Agent subscription quotas detected.",
                    "未检测到活跃的 Agent 订阅额度。",
                    "未偵測到活躍的 Agent 訂閱額度。",
                )
            })
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        );
    } else {
        let mut list = view().w_full().flex_col().gap(px(theme::SPACING_SM));
        for item in visible {
            list = list.child(quota_agent_row(item));
        }
        card = card.child(list);
    }

    card
}

fn quota_agent_row(item: UsageQuotaCardView) -> impl IntoElement {
    let mut header_meta = Vec::new();
    if let Some(plan) = item.plan_label.as_deref()
        && !plan.is_empty()
    {
        header_meta.push(plan.to_string());
    }
    if let Some(acct) = item.account_label.as_deref()
        && !acct.is_empty()
    {
        header_meta.push(acct.to_string());
    }

    let mut box_view = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::block_inset)
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(agent_brand_icon(&item.agent_id, 18.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(item.agent_label)
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .children((!header_meta.is_empty()).then(|| {
                            text(header_meta.join(" · "))
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted)
                        })),
                )
                .child(status_pill(item.status_label, item.status_tone)),
        );

    for window in item.windows {
        let fill_pct = if window.unlimited {
            0.0_f32
        } else {
            window.used_percent.clamp(0.0, 100.0) / 100.0
        };
        let bar_color = window.tone.color();
        box_view = box_view.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(window.label)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        )
                        .child(
                            text(match window.reset_text {
                                Some(reset) if !reset.is_empty() => {
                                    format!("{} · {}", window.remaining_text, reset)
                                }
                                _ => window.remaining_text,
                            })
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(theme::foreground),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .bg(theme::fill)
                        .overflow_hidden()
                        .child(
                            view()
                                .h_full()
                                .w(Percentage(fill_pct))
                                .rounded_full()
                                .bg(bar_color),
                        ),
                ),
        );
    }

    if !item.balances.is_empty() {
        let mut bal_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0));
        for bal in item.balances {
            bal_row = bal_row.child(
                text(format!("{}: {}", bal.label, bal.amount_text))
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .tabular_nums()
                    .text_color(theme::text_secondary),
            );
        }
        box_view = box_view.child(bal_row);
    }

    if let Some(note) = item.note
        && !note.is_empty()
    {
        box_view = box_view.child(
            text(note)
                .text_size(px(theme::font_hint()))
                .text_color(theme::text_muted),
        );
    }

    box_view
}

fn ranked_breakdown_card(
    snap: UsageSnapshotView,
    tab_sig: Signal<UsageRankedTabView>,
    search_sig: Signal<String>,
) -> impl IntoElement {
    let tab = tab_sig.get();
    let query = search_sig.get().trim().to_ascii_lowercase();
    let source_rows: &[UsageRankedRowView] = match tab {
        UsageRankedTabView::Models => &snap.ranked_models,
        UsageRankedTabView::Agents => &snap.ranked_agents,
        UsageRankedTabView::Projects => &snap.ranked_projects,
        UsageRankedTabView::Sources => &snap.ranked_sources,
    };
    let filtered: Vec<&UsageRankedRowView> = source_rows
        .iter()
        .filter(|row| {
            query.is_empty()
                || row.label.to_ascii_lowercase().contains(&query)
                || row
                    .secondary_label
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_lowercase().contains(&query))
        })
        .take(25)
        .collect();

    let mut card = surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_SM))
        .child(
            text(copy::text("Breakdown", "排行明细", "排行明細"))
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
        // Segmented tabs
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .p(px(3.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .children(UsageRankedTabView::ALL.into_iter().map(move |entry| {
                    let active = tab == entry;
                    button()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(30.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .bg(if active {
                            theme::block_surface()
                        } else {
                            clear_bg()
                        })
                        .active(|s| s.opacity(0.75))
                        .on_press(move || tab_sig.set(entry))
                        .child(
                            text(entry.label())
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    theme::foreground()
                                } else {
                                    theme::text_secondary()
                                }),
                        )
                })),
        );

    if source_rows.len() > 6 {
        card = card.child(
            surface::field_pill()
                .child(
                    svg(icon!("search"))
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme::text_muted),
                )
                .child(
                    field::text_field_bare(
                        search_sig,
                        copy::text("Filter rows", "搜索明细", "搜尋明細"),
                    )
                    .flex_1(),
                ),
        );
    }

    if filtered.is_empty() {
        card = card.child(
            view()
                .w_full()
                .py(px(theme::SPACING_LG))
                .items_center()
                .child(
                    text(copy::text(
                        "No matching entries",
                        "暂无匹配条目",
                        "無符合項目",
                    ))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_muted),
                ),
        );
    } else {
        let mut rows_col = view().w_full().flex_col().gap(px(12.0)).pt(px(4.0));
        for (idx, row) in filtered.into_iter().enumerate() {
            let ratio = row.share_ratio.clamp(0.02, 1.0);
            rows_col = rows_col.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                text(format!("{}", idx + 1))
                                    .w(px(18.0))
                                    .text_size(px(theme::font_hint()))
                                    .tabular_nums()
                                    .text_color(theme::text_muted),
                            )
                            .children(
                                row.agent_brand
                                    .as_deref()
                                    .map(|brand| agent_brand_icon(brand, 15.0)),
                            )
                            .child(
                                text(row.label.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(row.total_text.clone())
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tabular_nums()
                                    .text_color(theme::foreground),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(5.0))
                            .rounded_full()
                            .bg(theme::fill)
                            .overflow_hidden()
                            .child(
                                view()
                                    .h_full()
                                    .w(Percentage(ratio))
                                    .rounded_full()
                                    .bg(theme::accent_blue),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(row.detail_text.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .tabular_nums()
                                    .text_color(theme::text_muted),
                            )
                            .child(
                                text(row.share_text.clone())
                                    .text_size(px(theme::font_hint()))
                                    .tabular_nums()
                                    .text_color(theme::text_muted),
                            ),
                    ),
            );
        }
        card = card.child(rows_col);
    }

    card
}

fn filter_sheet(
    open: Signal<bool>,
    active_tab: Signal<UsageFilterKindView>,
    snapshot: Signal<UsageSnapshotView>,
    filters: Signal<UsageActiveFiltersView>,
    on_toggle: Rc<dyn Fn(UsageFilterKindView, String)>,
    on_clear: Action,
) -> impl IntoElement {
    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .w_full()
            .flex_col()
            .child(sheet_header(
                copy::text("Filter usage", "筛选用量", "篩選用量"),
                move || open.set(false),
            ))
            .child(
                sheet_body()
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .p(px(3.0))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(theme::fill)
                            .children(UsageFilterKindView::ALL.into_iter().map(move |kind| {
                                let selected = move || active_tab.get() == kind;
                                button()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h(px(32.0))
                                    .rounded(px(6.0))
                                    .items_center()
                                    .justify_center()
                                    .bg(move || {
                                        if selected() {
                                            theme::block_surface()
                                        } else {
                                            clear_bg()
                                        }
                                    })
                                    .on_press(move || active_tab.set(kind))
                                    .child(
                                        text(kind.label())
                                            .truncate()
                                            .text_size(px(theme::font_hint()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                if selected() {
                                                    theme::foreground()
                                                } else {
                                                    theme::text_secondary()
                                                }
                                            }),
                                    )
                            })),
                    )
                    .child(scroll().w_full().max_h(px(320.0)).child(dynamic({
                        let on_toggle = on_toggle.clone();
                        move || {
                            let kind = active_tab.get();
                            let options =
                                snapshot.with(|s| s.filter_options.for_kind(kind).to_vec());
                            let active = filters.get();
                            let on_toggle = on_toggle.clone();
                            if options.is_empty() {
                                return sheet_card()
                                    .p(px(theme::SPACING_LG))
                                    .items_center()
                                    .child(
                                        text(copy::text(
                                            "No options available",
                                            "暂无可选项",
                                            "暫無可選項",
                                        ))
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                    )
                                    .into_element();
                            }
                            let mut card = sheet_card();
                            for (i, opt) in options.into_iter().enumerate() {
                                if i > 0 {
                                    card = card.child(
                                        view()
                                            .h(px(1.0))
                                            .mx(px(surface::ROW_INSET))
                                            .bg(theme::hairline),
                                    );
                                }
                                let is_checked = active.contains(kind, &opt.id);
                                let on_toggle = on_toggle.clone();
                                let opt_id = opt.id.clone();
                                card = card.child(
                                    button()
                                        .w_full()
                                        .min_h(px(46.0))
                                        .px(px(surface::ROW_INSET))
                                        .py(px(10.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(10.0))
                                        .active(|s| s.bg(theme::row_pressed_bg()))
                                        .on_press(move || on_toggle(kind, opt_id.clone()))
                                        .child(
                                            text(opt.label)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_detail()))
                                                .text_color(theme::foreground),
                                        )
                                        .child(
                                            view()
                                                .size(px(20.0))
                                                .rounded_full()
                                                .items_center()
                                                .justify_center()
                                                .bg(if is_checked {
                                                    theme::accent_blue()
                                                } else {
                                                    theme::fill()
                                                })
                                                .children(is_checked.then(|| {
                                                    svg(icon!("check"))
                                                        .size(px(12.0))
                                                        .text_color(theme::primary_foreground)
                                                })),
                                        ),
                                );
                            }
                            card.into_element()
                        }
                    })))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                action::tonal(
                                    copy::text("Clear all", "清空筛选", "清空篩選"),
                                    move || on_clear(),
                                )
                                .disabled(move || filters.with(|f| f.count() == 0))
                                .flex_1(),
                            )
                            .child(
                                action::solid(copy::text("Done", "完成", "完成"), move || {
                                    open.set(false)
                                })
                                .flex_1(),
                            ),
                    ),
            ),
    )
}

fn small_mode_chip(
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .items_center()
        .justify_center()
        .bg(move || {
            if selected() {
                theme::block_surface()
            } else {
                clear_bg()
            }
        })
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected() {
                        theme::foreground()
                    } else {
                        theme::text_muted()
                    }
                }),
        )
}

fn clear_bg() -> Hsla {
    rgba(0x00000000).into()
}

fn legend_dot(label: &'static str, color: Hsla) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(view().size(px(7.0)).rounded_full().bg(color))
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .text_color(theme::text_muted),
        )
}

fn status_pill(label: String, tone: UsageTone) -> impl IntoElement {
    let fg = tone.color();
    view()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(theme::tint(fg))
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg),
        )
}

fn agent_brand_icon(agent_id: &str, size: f32) -> impl IntoElement {
    let src = vibex_brands::agent_mark(agent_id)
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("bot"));
    svg(src)
        .size(px(size))
        .flex_shrink_0()
        .text_color(theme::foreground)
}

fn nice_axis_upper(max_value: u64, min_step: u64) -> u64 {
    if max_value == 0 {
        return min_step;
    }
    let exp = (max_value as f64).log10().floor() as u32;
    let base = 10_u64.pow(exp);
    for mult in [1_u64, 2, 5, 10] {
        let candidate = base.saturating_mul(mult);
        if candidate >= max_value {
            return candidate.max(min_step);
        }
    }
    max_value
}

fn format_axis_compact(value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{}K", value / 1_000)
    } else {
        value.to_string()
    }
}
