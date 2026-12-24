//! Native mobile Usage Statistics (`用量统计`) screen.
//!
//! Mobile-adapted counterpart to desktop `vibex-usage-ui` using borderless
//! layered tonal cards, brand icons, and touch-first Canvas visualizations:
//! - Preset time ranges (`Today`, `7 days`, `30 days`, `All`) with active filter
//!   chips and a multi-select filter `bottom_sheet` carrying Agent/Model/Source/
//!   Project icons.
//! - Refined 2x2 KPI summary grid with tinted icon badges and period trend delta.
//! - Unified 3-mode GPU Canvas chart card:
//!   - **Trend**: rounded stacked/total bar chart with tap-to-inspect details.
//!   - **Heatmap**: horizontally scrollable annual activity heatmap with
//!     Tokens/Turns switch, intensity legend, and tap-to-inspect day details.
//!   - **Models**: trailing 30-day 100%-stacked model share chart with
//!     interactive brand legend pills and tap-to-inspect daily breakdown.
//! - Token composition donut card with centered total & color-coded mini bars.
//! - **Collapsed-by-default** Agent subscription quotas accordion card showing a
//!   concise summary line when folded and full progress bars when expanded.
//! - Mobile ranked breakdown card (`Models`, `Agents`, `Projects`, `Sources`)
//!   with brand icons and proportional progress bars.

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
    copy, layout, theme,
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
            Self::ModelSource => copy::text("Source", "来源", "來源"),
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

    pub fn count_for(&self, kind: UsageFilterKindView) -> usize {
        match kind {
            UsageFilterKindView::Agent => self.agent_ids.len(),
            UsageFilterKindView::Model => self.model_ids.len(),
            UsageFilterKindView::ModelSource => self.model_source_ids.len(),
            UsageFilterKindView::Project => self.project_ids.len(),
        }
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
    pub trend_delta_text: Option<String>,
    pub trend_delta_positive: bool,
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

/// One day cell inside the annual activity heatmap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageHeatmapDayView {
    pub date_label: String,
    pub month_label: Option<String>,
    pub tokens: u64,
    pub turns: u64,
    pub tokens_text: String,
}

/// Annual activity heatmap projection for mobile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageHeatmapView {
    /// Monday = 0 .. Sunday = 6 offset for the first day in `days`.
    pub start_weekday: usize,
    pub days: Vec<UsageHeatmapDayView>,
    pub max_tokens: u64,
    pub max_turns: u64,
    pub active_days: usize,
}

/// One ranked model category in the trailing 30-day model share chart.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageModelShareSeriesView {
    pub id: String,
    pub label: String,
    pub is_other: bool,
    pub color_index: usize,
    pub total_tokens: u64,
    pub total_turns: u64,
    pub tokens_share_pct: f32,
    pub turns_share_pct: f32,
}

/// One day column in the trailing 30-day 100%-stacked model share chart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageModelShareDayView {
    pub date_label: String,
    pub short_label: String,
    /// Per-series token counts aligned with `UsageModelShareView::series`.
    pub token_values: Vec<u64>,
    /// Per-series turn counts aligned with `UsageModelShareView::series`.
    pub turn_values: Vec<u64>,
}

/// Trailing 30-day 100%-stacked model share chart projection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageModelShareView {
    pub series: Vec<UsageModelShareSeriesView>,
    pub days: Vec<UsageModelShareDayView>,
}

/// One slice in the token composition donut & legend.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageCompositionSliceView {
    pub label: String,
    pub value: u64,
    pub value_text: String,
    pub share_ratio: f32,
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
    pub remaining_percent: f32,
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
    pub lowest_remaining_percent: Option<f32>,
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
    pub heatmap: UsageHeatmapView,
    pub model_share: UsageModelShareView,
    pub composition: Vec<UsageCompositionSliceView>,
    pub ranked_models: Vec<UsageRankedRowView>,
    pub ranked_agents: Vec<UsageRankedRowView>,
    pub ranked_projects: Vec<UsageRankedRowView>,
    pub ranked_sources: Vec<UsageRankedRowView>,
    pub filter_options: UsageFilterOptionsView,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ChartViewTab {
    #[default]
    Trend,
    Heatmap,
    Models,
}

impl ChartViewTab {
    const ALL: [Self; 3] = [Self::Trend, Self::Heatmap, Self::Models];

    fn label(self) -> &'static str {
        match self {
            Self::Trend => copy::text("Trend", "趋势", "趨勢"),
            Self::Heatmap => copy::text("Heatmap", "热力图", "熱力圖"),
            Self::Models => copy::text("Models", "模型占比", "模型佔比"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TrendMode {
    #[default]
    Stacked,
    Total,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ChartMetricMode {
    #[default]
    Tokens,
    Turns,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HeatmapSpanMode {
    #[default]
    Recent,
    FullYear,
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
    let filter_sheet_search = signal(String::new());
    let chart_tab = signal(ChartViewTab::Trend);
    let trend_mode = signal(TrendMode::Stacked);
    let heatmap_metric = signal(ChartMetricMode::Tokens);
    let heatmap_span = signal(HeatmapSpanMode::Recent);
    let model_share_metric = signal(ChartMetricMode::Tokens);
    let selected_bucket = signal(None::<usize>);
    let selected_heatmap_day = signal(None::<usize>);
    let selected_model_day = signal(None::<usize>);
    let highlight_model_series = signal(None::<usize>);
    let chart_width = signal(340.0_f32);
    let heatmap_width = signal(340.0_f32);
    let model_chart_width = signal(340.0_f32);
    let ranked_tab = signal(UsageRankedTabView::Models);
    let ranked_search = signal(String::new());
    // Collapsed by default so subscription quotas stay compact until tapped.
    let quotas_expanded = signal(false);
    let quotas_show_all = signal(false);

    // Keep tapped indices in-bounds when data updates.
    effect(move || {
        let (b_len, h_len, m_len, s_len) = snapshot.with(|s| {
            (
                s.trend_buckets.len(),
                s.heatmap.days.len(),
                s.model_share.days.len(),
                s.model_share.series.len(),
            )
        });
        if selected_bucket.get_untracked().is_some_and(|i| i >= b_len) {
            selected_bucket.set(None);
        }
        if selected_heatmap_day
            .get_untracked()
            .is_some_and(|i| i >= h_len)
        {
            selected_heatmap_day.set(None);
        }
        if selected_model_day
            .get_untracked()
            .is_some_and(|i| i >= m_len)
        {
            selected_model_day.set(None);
        }
        if highlight_model_series
            .get_untracked()
            .is_some_and(|i| i >= s_len)
        {
            highlight_model_series.set(None);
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
        .px_safe_area()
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
                                    filter_sheet_search.set(String::new());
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
        // Preset time range pills (recessed tonal track)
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
                        .gap(px(3.0))
                        .p(px(3.0))
                        .rounded(px(12.0))
                        .bg(theme::fill)
                        .children(UsageRangeView::ALL.into_iter().map({
                            let on_select_range = on_select_range.clone();
                            move |preset| {
                                let on_select_range = on_select_range.clone();
                                let active = move || range.get() == preset;
                                button()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h(px(32.0))
                                    .rounded(px(9.0))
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
                                                    theme::text_muted()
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
                                        .child(filter_option_icon(
                                            kind,
                                            &chip.id,
                                            &chip.label,
                                            12.0,
                                        ))
                                        .child(
                                            text(chip.label)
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
                    .px(px(theme::SPACING_MD))
                    .pb_safe_area_plus(px(theme::SPACING_XL))
                    .child(
                        layout::centered_column(layout::WIDE_CONTENT_MAX_WIDTH)
                            .gap(px(12.0))
                            // Error banner
                            .child(when(move || error.with(Option::is_some), {
                                let on_clear_error = on_clear_error.clone();
                                move || {
                                    let on_clear_error = on_clear_error.clone();
                                    error_banner(
                                        move || error.get().unwrap_or_default(),
                                        on_clear_error,
                                    )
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

                                    let mut body = view().w_full().flex_col().gap(px(12.0));

                                    if snap.has_data {
                                        // 1. Refined 2x2 KPI summary grid
                                        body = body.child(kpi_summary_grid(&snap.kpis));

                                        // 2. Unified Visualization Card (Trend / Heatmap / Model Share)
                                        body = body.child(visualization_card(
                                            &snap,
                                            chart_tab,
                                            trend_mode,
                                            heatmap_metric,
                                            heatmap_span,
                                            model_share_metric,
                                            selected_bucket,
                                            selected_heatmap_day,
                                            selected_model_day,
                                            highlight_model_series,
                                            chart_width,
                                            heatmap_width,
                                            model_chart_width,
                                        ));

                                        // 3. Token composition donut card
                                        if !snap.composition.is_empty() {
                                            body = body.child(composition_card(
                                                snap.kpis.total_tokens.clone(),
                                                snap.composition.clone(),
                                            ));
                                        }

                                        // 4. Collapsible Subscription Quotas card (collapsed by default)
                                        if !quota_items.is_empty() || q_loading || q_err.is_some() {
                                            body = body.child(quotas_accordion_card(
                                                quota_items.clone(),
                                                q_loading,
                                                q_err.clone(),
                                                quotas_expanded,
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
                                            body = body.child(quotas_accordion_card(
                                                quota_items,
                                                q_loading,
                                                q_err,
                                                quotas_expanded,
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
            ),
        )
        // Filter Bottom Sheet (with Agent / Model / Source / Project icons)
        .child(filter_sheet(
            filter_sheet_open,
            filter_sheet_tab,
            filter_sheet_search,
            snapshot,
            filters,
            on_toggle_filter,
            on_clear_filters,
        ))
}

/// Borderless layered tonal card matching desktop `vibex-usage-ui`.
fn tonal_card() -> View {
    view()
        .w_full()
        .flex_col()
        .rounded(px(theme::RADIUS_GROUP))
        .bg(theme::block_surface)
        .overflow_hidden()
}

fn error_banner(
    message: impl Fn() -> SharedString + 'static,
    on_dismiss: Action,
) -> impl IntoElement {
    view()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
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
        tonal_card()
            .p(px(14.0))
            .gap(px(10.0))
            .child(
                view()
                    .w(px(84.0))
                    .h(px(12.0))
                    .rounded(px(6.0))
                    .bg(theme::fill),
            )
            .child(
                view()
                    .w_full()
                    .h(px(h))
                    .rounded(px(10.0))
                    .bg(theme::block_inset),
            )
    };

    view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(10.0))
                .child(view().flex_1().child(skeleton_card(38.0)))
                .child(view().flex_1().child(skeleton_card(38.0))),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(10.0))
                .child(view().flex_1().child(skeleton_card(38.0)))
                .child(view().flex_1().child(skeleton_card(38.0))),
        )
        .child(skeleton_card(160.0))
        .child(skeleton_card(116.0))
}

fn empty_usage_card() -> impl IntoElement {
    tonal_card()
        .p(px(28.0))
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            view()
                .size(px(48.0))
                .rounded(px(14.0))
                .bg(theme::tint(theme::accent_blue()))
                .items_center()
                .justify_center()
                .child(
                    svg(icon!("chart-column"))
                        .size(px(22.0))
                        .text_color(theme::accent_blue),
                ),
        )
        .child(
            text(copy::text(
                "No usage data in this period",
                "当前时间范围内暂无用量数据",
                "目前時間範圍內尚無用量資料",
            ))
            .text_size(px(theme::font_detail()))
            .font_weight(FontWeight::SEMIBOLD)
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

// ---------------------------------------------------------------------------
// 1. KPI Summary Grid (Borderless tonal tiles with tinted icon badges)
// ---------------------------------------------------------------------------

fn kpi_tile(
    glyph: ImageSrc,
    label: &'static str,
    value: String,
    detail: String,
    delta: Option<(String, bool)>,
    accent: UsageTone,
) -> impl IntoElement {
    let accent_color = accent.color();
    tonal_card()
        .p(px(14.0))
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .min_w(px(0.0))
                        .flex_1()
                        .gap(px(7.0))
                        .child(
                            view()
                                .size(px(24.0))
                                .rounded(px(7.0))
                                .flex_shrink_0()
                                .bg(theme::tint(accent_color))
                                .items_center()
                                .justify_center()
                                .child(svg(glyph).size(px(13.0)).text_color(accent_color)),
                        )
                        .child(
                            text(label)
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_muted),
                        ),
                )
                .children(delta.map(|(delta_text, positive)| {
                    let tone = if positive {
                        UsageTone::Success
                    } else {
                        UsageTone::Warning
                    };
                    status_pill(delta_text, tone)
                })),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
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
                        .text_color(theme::text_muted),
                ),
        )
}

fn kpi_summary_grid(kpis: &UsageSummaryKpisView) -> impl IntoElement {
    let delta = kpis
        .trend_delta_text
        .clone()
        .map(|txt| (txt, kpis.trend_delta_positive));
    view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(10.0))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    icon!("zap"),
                    copy::text("Total tokens", "总 Tokens", "總 Tokens"),
                    kpis.total_tokens.clone(),
                    kpis.total_tokens_detail.clone(),
                    delta,
                    UsageTone::Accent,
                )))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    icon!("activity"),
                    copy::text("Turns", "请求轮次", "請求輪次"),
                    kpis.turns.clone(),
                    kpis.turns_detail.clone(),
                    None,
                    UsageTone::Success,
                ))),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(10.0))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    icon!("gauge"),
                    copy::text("Cache hit", "缓存命中", "快取命中"),
                    kpis.cache_hit_rate.clone(),
                    kpis.cache_hit_detail.clone(),
                    None,
                    UsageTone::Purple,
                )))
                .child(view().flex_1().min_w(px(0.0)).child(kpi_tile(
                    icon!("arrow-up"),
                    copy::text("Output", "输出 Tokens", "輸出 Tokens"),
                    kpis.output_tokens.clone(),
                    kpis.output_detail.clone(),
                    None,
                    UsageTone::Warning,
                ))),
        )
}

// ---------------------------------------------------------------------------
// 2. Unified Visualization Card (Trend | Heatmap | Model Share)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn visualization_card(
    snap: &UsageSnapshotView,
    chart_tab: Signal<ChartViewTab>,
    trend_mode: Signal<TrendMode>,
    heatmap_metric: Signal<ChartMetricMode>,
    heatmap_span: Signal<HeatmapSpanMode>,
    model_share_metric: Signal<ChartMetricMode>,
    selected_bucket: Signal<Option<usize>>,
    selected_heatmap_day: Signal<Option<usize>>,
    selected_model_day: Signal<Option<usize>>,
    highlight_model_series: Signal<Option<usize>>,
    chart_width: Signal<f32>,
    heatmap_width: Signal<f32>,
    model_chart_width: Signal<f32>,
) -> impl IntoElement {
    let tab = chart_tab.get();

    let switcher = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme::fill)
        .children(ChartViewTab::ALL.into_iter().map(move |entry| {
            let active = tab == entry;
            button()
                .test_id(match entry {
                    ChartViewTab::Trend => "usage-chart-tab-trend",
                    ChartViewTab::Heatmap => "usage-chart-tab-heatmap",
                    ChartViewTab::Models => "usage-chart-tab-models",
                })
                .flex_1()
                .min_w(px(0.0))
                .h(px(30.0))
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .bg(if active {
                    theme::block_surface()
                } else {
                    clear_bg()
                })
                .active(|s| s.opacity(0.75))
                .on_press(move || chart_tab.set(entry))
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
                            theme::text_muted()
                        }),
                )
        }));

    let body: AnyElement = match tab {
        ChartViewTab::Trend => render_trend_body(
            snap.trend_buckets.clone(),
            trend_mode,
            selected_bucket,
            chart_width,
        )
        .into_element(),
        ChartViewTab::Heatmap => render_heatmap_body(
            snap.heatmap.clone(),
            heatmap_metric,
            heatmap_span,
            selected_heatmap_day,
            heatmap_width,
        )
        .into_element(),
        ChartViewTab::Models => render_model_share_body(
            snap.model_share.clone(),
            model_share_metric,
            selected_model_day,
            highlight_model_series,
            model_chart_width,
        )
        .into_element(),
    };

    tonal_card()
        .p(px(14.0))
        .gap(px(12.0))
        .child(switcher)
        .child(body)
}

fn render_trend_body(
    buckets: Vec<UsageTrendBucketView>,
    mode_sig: Signal<TrendMode>,
    selected_bucket: Signal<Option<usize>>,
    width_sig: Signal<f32>,
) -> impl IntoElement {
    let buckets_arc: Arc<[UsageTrendBucketView]> = buckets.into();
    let has_values = buckets_arc.iter().any(|b| b.total_tokens > 0);
    let bucket_count = buckets_arc.len();

    let sub_header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(dynamic(move || {
            let mode = mode_sig.get();
            let mut row = view().flex_row().flex_wrap().items_center().gap(px(10.0));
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
        }))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(8.0))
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

    let chart_h = 176.0_f32;
    let axis_left = 40.0_f32;
    let axis_right = 6.0_f32;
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

        let grid_color = theme::foreground().alpha(0.08);
        let label_color = theme::text_muted();
        let c_input = theme::accent_blue();
        let c_output = theme::accent_yellow();
        let c_cache = theme::accent_purple();
        let c_highlight = theme::foreground().alpha(0.06);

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
        let bar_w = (slot_w * 0.58).clamp(4.0, 24.0);
        let bar_r = (bar_w * 0.25).clamp(1.5, 4.0);
        let step = (n / 4).max(1);

        for (i, b) in p_buckets.iter().enumerate() {
            let slot_x = axis_left + i as f32 * slot_w;
            let bar_x = slot_x + (slot_w - bar_w) * 0.5;

            if active_idx == Some(i) {
                let hl_rect = bounds(
                    point(px(slot_x), px(axis_top)),
                    size(px(slot_w), px(plot_h)),
                );
                p = p
                    .fill_color(c_highlight)
                    .begin_path()
                    .round_rect(hl_rect, px(6.0))
                    .fill();
            }

            let alpha = if active_idx.is_some() && active_idx != Some(i) {
                0.38_f32
            } else {
                1.0_f32
            };

            match mode {
                TrendMode::Total => {
                    if b.total_tokens > 0 {
                        let h = ((b.total_tokens as f32 / y_max.max(1) as f32) * plot_h).max(3.0);
                        let y = axis_top + plot_h - h;
                        let r = bounds(point(px(bar_x), px(y)), size(px(bar_w), px(h)));
                        p = p
                            .fill_color(c_input.alpha(alpha))
                            .begin_path()
                            .round_rect(r, px(bar_r))
                            .fill();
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
                        let h = ((b.total_tokens as f32 / y_max.max(1) as f32) * plot_h).max(3.0);
                        let y = axis_top + plot_h - h;
                        let r = bounds(point(px(bar_x), px(y)), size(px(bar_w), px(h)));
                        p = p
                            .fill_color(c_input.alpha(alpha))
                            .begin_path()
                            .round_rect(r, px(bar_r))
                            .fill();
                    } else {
                        let mut acc_h = 0.0_f32;
                        let non_zero: Vec<(u64, Hsla)> =
                            segments.into_iter().filter(|(v, _)| *v > 0).collect();
                        let last_seg = non_zero.len().saturating_sub(1);
                        for (seg_idx, (val, col)) in non_zero.into_iter().enumerate() {
                            let seg_h = ((val as f32 / y_max.max(1) as f32) * plot_h).max(2.0);
                            let y = axis_top + plot_h - acc_h - seg_h;
                            if seg_idx == last_seg {
                                let r = bounds(point(px(bar_x), px(y)), size(px(bar_w), px(seg_h)));
                                p = p
                                    .fill_color(col.alpha(alpha))
                                    .begin_path()
                                    .round_rect(r, px(bar_r.min(seg_h * 0.5)))
                                    .fill();
                            } else {
                                p = p
                                    .fill_style(col.alpha(alpha))
                                    .fill_rect(bar_x, y, bar_w, seg_h);
                            }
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
                        "Tap any bar to inspect period breakdown",
                        "点击任意柱体查看该时段明细",
                        "點擊任意長條檢視該時段明細",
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
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(12.0))
            .bg(theme::block_inset)
            .flex_col()
            .gap(px(4.0))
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

    let mut col = view().w_full().flex_col().gap(px(10.0)).child(sub_header);
    if !has_values || bucket_count == 0 {
        col = col.child(chart_empty_box(copy::text(
            "No trend activity yet",
            "暂无趋势数据",
            "尚無趨勢資料",
        )));
    } else {
        col = col
            .child(
                view()
                    .w_full()
                    .h(px(chart_h))
                    .relative()
                    .on_layout(move |b: &Bounds<Points>| {
                        let w = b.size.width.0;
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
    col
}

// ---------------------------------------------------------------------------
// 2b. Annual Activity Heatmap (Fit-to-width Recent 5M + Scrollable 1Y Canvas)
// ---------------------------------------------------------------------------

const HEATMAP_RECENT_WEEKS: usize = 20;

fn render_heatmap_body(
    heatmap: UsageHeatmapView,
    metric_sig: Signal<ChartMetricMode>,
    span_sig: Signal<HeatmapSpanMode>,
    selected_day: Signal<Option<usize>>,
    width_sig: Signal<f32>,
) -> impl IntoElement {
    let all_days: Arc<[UsageHeatmapDayView]> = heatmap.days.into();
    let total_days = all_days.len();
    let all_start_row = heatmap.start_weekday.min(6);
    let total_active_days = heatmap.active_days;

    let row_count = 7usize;
    let all_columns = (all_start_row + total_days).div_ceil(row_count).max(1);
    let can_switch_span = all_columns > HEATMAP_RECENT_WEEKS;

    // Trailing 20-week window aligned to Monday so recent usage fills the phone
    // width immediately without requiring horizontal scrolling.
    let recent_start_idx = if can_switch_span {
        let first_col = all_columns - HEATMAP_RECENT_WEEKS;
        (first_col * row_count).saturating_sub(all_start_row)
    } else {
        0
    };
    let recent_has_activity = all_days[recent_start_idx..]
        .iter()
        .any(|d| d.tokens > 0 || d.turns > 0);

    let sub_header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(copy::fill(
                "{n} active days",
                "{n} 天活跃",
                "{n} 天活躍",
                &[("n", total_active_days.to_string())],
            ))
            .truncate()
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .text_size(px(theme::font_hint()))
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(theme::text_secondary),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(6.0))
                .children(can_switch_span.then(|| {
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .p(px(2.0))
                        .rounded(px(8.0))
                        .bg(theme::fill)
                        .child(small_mode_chip(
                            copy::text("5M", "近5月", "近5月"),
                            move || span_sig.get() == HeatmapSpanMode::Recent,
                            move || span_sig.set(HeatmapSpanMode::Recent),
                        ))
                        .child(small_mode_chip(
                            copy::text("1Y", "全年", "全年"),
                            move || span_sig.get() == HeatmapSpanMode::FullYear,
                            move || span_sig.set(HeatmapSpanMode::FullYear),
                        ))
                }))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .p(px(2.0))
                        .rounded(px(8.0))
                        .bg(theme::fill)
                        .child(small_mode_chip(
                            copy::text("Tokens", "Tokens", "Tokens"),
                            move || metric_sig.get() == ChartMetricMode::Tokens,
                            move || metric_sig.set(ChartMetricMode::Tokens),
                        ))
                        .child(small_mode_chip(
                            copy::text("Turns", "轮次", "輪次"),
                            move || metric_sig.get() == ChartMetricMode::Turns,
                            move || metric_sig.set(ChartMetricMode::Turns),
                        )),
                ),
        );

    if total_days == 0 {
        return view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
            .child(sub_header)
            .child(chart_empty_box(copy::text(
                "Annual heatmap is unavailable",
                "热力图数据暂不可用",
                "熱力圖資料暫不可用",
            )))
            .into_element();
    }

    let label_left = 20.0_f32;
    let header_top = 18.0_f32;
    let gap = 3.0_f32;
    let cell_h = 13.0_f32;
    let canvas_h = header_top + row_count as f32 * cell_h + (row_count - 1) as f32 * gap + 4.0;

    let canvas_days = all_days.clone();
    let matrix_view = dynamic(move || {
        // When the user only has historical usage older than 5 months, show the
        // full-year view even if `Recent` is selected so active cells are visible.
        let use_full_year = can_switch_span
            && (span_sig.get() == HeatmapSpanMode::FullYear
                || (!recent_has_activity && total_active_days > 0));

        let (window_offset, start_row) = if use_full_year || !can_switch_span {
            (0usize, all_start_row)
        } else {
            (
                recent_start_idx,
                (all_start_row + recent_start_idx) % row_count,
            )
        };
        let slice_len = canvas_days.len().saturating_sub(window_offset);
        let columns = (start_row + slice_len).div_ceil(row_count).max(1);

        let mut window_max_tokens = 0_u64;
        let mut window_max_turns = 0_u64;
        for day in &canvas_days[window_offset..] {
            window_max_tokens = window_max_tokens.max(day.tokens);
            window_max_turns = window_max_turns.max(day.turns);
        }

        // Collect deduplicated month markers along top edge.
        let mut month_markers: Vec<(usize, String)> = Vec::new();
        let mut last_col: Option<usize> = None;
        for col in 0..columns {
            let local_idx = col
                .checked_mul(row_count)
                .and_then(|s| s.checked_sub(start_row));
            let month_opt = local_idx.and_then(|i| {
                let day = canvas_days.get(window_offset + i)?;
                day.month_label.clone().or_else(|| {
                    (col == 0)
                        .then(|| month_label_from_iso_date(&day.date_label))
                        .flatten()
                })
            });
            if let Some(label) = month_opt
                && last_col.is_none_or(|prev| col.saturating_sub(prev) >= 3)
            {
                last_col = Some(col);
                month_markers.push((col, label));
            }
        }
        let month_markers: Arc<[(usize, String)]> = month_markers.into();

        if use_full_year {
            let cell_w = 12.0_f32;
            let full_w = label_left + columns as f32 * (cell_w + gap) + 4.0;
            let p_days = canvas_days.clone();
            let p_months = month_markers;
            let hm_canvas = canvas(move || {
                paint_heatmap_grid(
                    &p_days[window_offset..],
                    window_offset,
                    start_row,
                    columns,
                    &p_months,
                    metric_sig.get(),
                    selected_day.get(),
                    window_max_tokens,
                    window_max_turns,
                    label_left,
                    header_top,
                    cell_w,
                    cell_h,
                    gap,
                )
            });

            let hm_scroll_ref = element_ref();
            let scrolled_once = signal(false);

            scroll()
                .element_ref(&hm_scroll_ref)
                .horizontal()
                .w_full()
                .h(px(canvas_h))
                .child(
                    view()
                        .test_id("usage-heatmap-canvas")
                        .flex_shrink_0()
                        .w(px(full_w))
                        .h(px(canvas_h))
                        .relative()
                        .on_layout(move |b: &Bounds<Points>| {
                            if b.size.width.0 > 0.0 && !scrolled_once.get_untracked() {
                                scrolled_once.set(true);
                                hm_scroll_ref.scroll_to_end(false);
                            }
                        })
                        .on_press(move |event: &PressEvent| {
                            toggle_heatmap_hit(
                                event,
                                label_left,
                                header_top,
                                cell_w,
                                cell_h,
                                gap,
                                columns,
                                start_row,
                                window_offset,
                                slice_len,
                                selected_day,
                            );
                        })
                        .child(hm_canvas.w(px(full_w)).h(px(canvas_h))),
                )
                .into_element()
        } else {
            let p_days = canvas_days.clone();
            let p_months = month_markers;
            let hm_canvas = canvas(move || {
                let w = width_sig.get().max(240.0);
                let avail_w = (w - label_left - 2.0).max(120.0);
                let cell_w = ((avail_w - gap * (columns.saturating_sub(1) as f32))
                    / columns as f32)
                    .clamp(8.0, 16.0);
                paint_heatmap_grid(
                    &p_days[window_offset..],
                    window_offset,
                    start_row,
                    columns,
                    &p_months,
                    metric_sig.get(),
                    selected_day.get(),
                    window_max_tokens,
                    window_max_turns,
                    label_left,
                    header_top,
                    cell_w,
                    cell_h,
                    gap,
                )
            });

            view()
                .test_id("usage-heatmap-canvas")
                .w_full()
                .h(px(canvas_h))
                .relative()
                .on_layout(move |b: &Bounds<Points>| {
                    let w = b.size.width.0;
                    if w.is_finite() && w > 0.0 && (width_sig.get_untracked() - w).abs() > 1.0 {
                        width_sig.set(w);
                    }
                })
                .on_press(move |event: &PressEvent| {
                    let w = width_sig.get_untracked().max(240.0);
                    let avail_w = (w - label_left - 2.0).max(120.0);
                    let cell_w = ((avail_w - gap * (columns.saturating_sub(1) as f32))
                        / columns as f32)
                        .clamp(8.0, 16.0);
                    toggle_heatmap_hit(
                        event,
                        label_left,
                        header_top,
                        cell_w,
                        cell_h,
                        gap,
                        columns,
                        start_row,
                        window_offset,
                        slice_len,
                        selected_day,
                    );
                })
                .child(hm_canvas.size_full())
                .into_element()
        }
    });

    let inspect_days = all_days;
    let inspection = dynamic(move || {
        if let Some(idx) = selected_day.get()
            && let Some(day) = inspect_days.get(idx)
        {
            return view()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(theme::block_inset)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(day.date_label.clone())
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .text_color(theme::foreground),
                )
                .child(
                    text(format!(
                        "{} · {}",
                        day.tokens_text,
                        copy::fill(
                            "{n} turns",
                            "{n} 轮",
                            "{n} 輪",
                            &[("n", day.turns.to_string())],
                        )
                    ))
                    .text_size(px(theme::font_hint()))
                    .tabular_nums()
                    .text_color(theme::text_secondary),
                )
                .into_element();
        }
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(copy::text(
                    "Tap any square for day detail",
                    "点击方块查看单日用量",
                    "點擊方塊檢視單日用量",
                ))
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(theme::font_hint()))
                .text_color(theme::text_muted),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        text(copy::text("Less", "少", "少"))
                            .text_size(px(10.5))
                            .text_color(theme::text_muted),
                    )
                    .children((0_u8..=4).map(|lvl| {
                        view()
                            .size(px(10.0))
                            .rounded(px(2.5))
                            .bg(heatmap_level_color(lvl))
                    }))
                    .child(
                        text(copy::text("More", "多", "多"))
                            .text_size(px(10.5))
                            .text_color(theme::text_muted),
                    ),
            )
            .into_element()
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(sub_header)
        .child(matrix_view)
        .child(inspection)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn paint_heatmap_grid(
    days: &[UsageHeatmapDayView],
    window_offset: usize,
    start_row: usize,
    columns: usize,
    month_markers: &[(usize, String)],
    metric: ChartMetricMode,
    active_idx: Option<usize>,
    max_tokens: u64,
    max_turns: u64,
    label_left: f32,
    header_top: f32,
    cell_w: f32,
    cell_h: f32,
    gap: f32,
) -> Painter {
    let row_count = 7usize;
    let use_turns = metric == ChartMetricMode::Turns || (max_tokens == 0 && max_turns > 0);
    let maximum = if use_turns { max_turns } else { max_tokens };

    let mut p = Painter::new();
    let muted = theme::text_muted();

    // Month labels
    p = p
        .font("10px sans-serif")
        .text_align(CanvasTextAlign::Left)
        .text_baseline(CanvasTextBaseline::Top)
        .fill_style(muted);
    for (col, label) in month_markers {
        let x = label_left + *col as f32 * (cell_w + gap);
        p = p.fill_text(label, x, 1.0);
    }

    // Weekday labels (Mon / Wed / Fri)
    p = p
        .text_align(CanvasTextAlign::Left)
        .text_baseline(CanvasTextBaseline::Middle)
        .fill_style(muted);
    let wd_labels = [
        (0usize, copy::text("M", "一", "一")),
        (2usize, copy::text("W", "三", "三")),
        (4usize, copy::text("F", "五", "五")),
    ];
    for (row, lbl) in wd_labels {
        let y = header_top + row as f32 * (cell_h + gap) + cell_h * 0.5;
        p = p.fill_text(lbl, 0.0, y);
    }

    // Cells
    for col in 0..columns {
        for row in 0..row_count {
            let slot = col * row_count + row;
            let Some(local_idx) = slot.checked_sub(start_row) else {
                continue;
            };
            let Some(day) = days.get(local_idx) else {
                continue;
            };
            let val = if use_turns { day.turns } else { day.tokens };
            let level = heatmap_level(val, maximum);
            let x = label_left + col as f32 * (cell_w + gap);
            let y = header_top + row as f32 * (cell_h + gap);
            let rect = bounds(point(px(x), px(y)), size(px(cell_w), px(cell_h)));

            p = p
                .fill_color(heatmap_level_color(level))
                .begin_path()
                .round_rect(rect, px(3.0))
                .fill();

            if active_idx == Some(window_offset + local_idx) {
                p = p
                    .stroke_color(theme::foreground())
                    .line_width(px(1.5))
                    .begin_path()
                    .round_rect(rect, px(3.0))
                    .stroke();
            }
        }
    }
    p
}

#[allow(clippy::too_many_arguments)]
fn toggle_heatmap_hit(
    event: &PressEvent,
    label_left: f32,
    header_top: f32,
    cell_w: f32,
    cell_h: f32,
    gap: f32,
    columns: usize,
    start_row: usize,
    window_offset: usize,
    slice_len: usize,
    selected_day: Signal<Option<usize>>,
) {
    let rx = event.position.x.0 - label_left;
    let ry = event.position.y.0 - header_top;
    if rx >= 0.0 && ry >= 0.0 {
        let col = (rx / (cell_w + gap)).floor() as usize;
        let row = (ry / (cell_h + gap)).floor() as usize;
        if col < columns && row < 7 {
            let slot = col * 7 + row;
            if let Some(local_idx) = slot.checked_sub(start_row)
                && local_idx < slice_len
            {
                let global_idx = window_offset + local_idx;
                if selected_day.get_untracked() == Some(global_idx) {
                    selected_day.set(None);
                } else {
                    selected_day.set(Some(global_idx));
                }
            }
        }
    }
}

fn month_label_from_iso_date(date_label: &str) -> Option<String> {
    let month: u32 = date_label.get(5..7)?.parse().ok()?;
    let label = match month {
        1 => copy::text("Jan", "1月", "1月"),
        2 => copy::text("Feb", "2月", "2月"),
        3 => copy::text("Mar", "3月", "3月"),
        4 => copy::text("Apr", "4月", "4月"),
        5 => copy::text("May", "5月", "5月"),
        6 => copy::text("Jun", "6月", "6月"),
        7 => copy::text("Jul", "7月", "7月"),
        8 => copy::text("Aug", "8月", "8月"),
        9 => copy::text("Sep", "9月", "9月"),
        10 => copy::text("Oct", "10月", "10月"),
        11 => copy::text("Nov", "11月", "11月"),
        12 => copy::text("Dec", "12月", "12月"),
        _ => return None,
    };
    Some(label.to_string())
}

// ---------------------------------------------------------------------------
// 2c. Trailing 30-Day 100%-Stacked Model Share Chart
// ---------------------------------------------------------------------------

fn render_model_share_body(
    model_share: UsageModelShareView,
    metric_sig: Signal<ChartMetricMode>,
    selected_day: Signal<Option<usize>>,
    highlight_series: Signal<Option<usize>>,
    width_sig: Signal<f32>,
) -> impl IntoElement {
    let series_arc: Arc<[UsageModelShareSeriesView]> = model_share.series.into();
    let days_arc: Arc<[UsageModelShareDayView]> = model_share.days.into();
    let day_count = days_arc.len();

    let sub_header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(copy::text(
                "Last 30 days model share",
                "近 30 天模型占比",
                "近 30 天模型佔比",
            ))
            .text_size(px(theme::font_hint()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::text_secondary),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(8.0))
                .bg(theme::fill)
                .child(small_mode_chip(
                    copy::text("Tokens", "Tokens", "Tokens"),
                    move || metric_sig.get() == ChartMetricMode::Tokens,
                    move || metric_sig.set(ChartMetricMode::Tokens),
                ))
                .child(small_mode_chip(
                    copy::text("Turns", "轮次", "輪次"),
                    move || metric_sig.get() == ChartMetricMode::Turns,
                    move || metric_sig.set(ChartMetricMode::Turns),
                )),
        );

    if series_arc.is_empty() || day_count == 0 {
        return view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
            .child(sub_header)
            .child(chart_empty_box(copy::text(
                "No daily model breakdown available",
                "暂无近 30 天模型占比数据",
                "暫無近 30 天模型佔比資料",
            )))
            .into_element();
    }

    let chart_h = 168.0_f32;
    let axis_left = 34.0_f32;
    let axis_right = 6.0_f32;
    let axis_top = 8.0_f32;
    let axis_bottom = 22.0_f32;

    let p_series = series_arc.clone();
    let p_days = days_arc.clone();
    let ms_canvas = canvas(move || {
        let w = width_sig.get().max(220.0);
        let plot_w = (w - axis_left - axis_right).max(1.0);
        let plot_h = (chart_h - axis_top - axis_bottom).max(1.0);
        let metric = metric_sig.get();
        let active_day = selected_day.get();
        let hl_cat = highlight_series.get();

        let grid_color = theme::foreground().alpha(0.08);
        let label_color = theme::text_muted();
        let c_highlight = theme::foreground().alpha(0.07);

        let mut p = Painter::new();
        p = p
            .font("10px sans-serif")
            .text_align(CanvasTextAlign::Right)
            .text_baseline(CanvasTextBaseline::Middle);

        for (i, pct) in [0_u32, 50, 100].iter().enumerate() {
            let ratio = *pct as f32 / 100.0;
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
                .fill_text(&format!("{pct}%"), axis_left - 5.0, y);
        }

        let n = p_days.len();
        let slot_w = plot_w / n as f32;
        let bar_w = (slot_w * 0.68).clamp(3.0, 18.0);
        let step = (n / 4).max(1);

        for (di, day) in p_days.iter().enumerate() {
            let slot_x = axis_left + di as f32 * slot_w;
            let bar_x = slot_x + (slot_w - bar_w) * 0.5;

            if active_day == Some(di) {
                let hl_rect = bounds(
                    point(px(slot_x), px(axis_top)),
                    size(px(slot_w), px(plot_h)),
                );
                p = p
                    .fill_color(c_highlight)
                    .begin_path()
                    .round_rect(hl_rect, px(4.0))
                    .fill();
            }

            let vals = match metric {
                ChartMetricMode::Tokens => &day.token_values,
                ChartMetricMode::Turns => &day.turn_values,
            };
            let total: u64 = vals.iter().sum();
            if total > 0 {
                let mut acc_h = 0.0_f32;
                let day_alpha = if active_day.is_some() && active_day != Some(di) {
                    0.45_f32
                } else {
                    1.0_f32
                };
                for (si, val) in vals.iter().enumerate() {
                    if *val == 0 {
                        continue;
                    }
                    let seg_h = (*val as f32 / total as f32) * plot_h;
                    let y = axis_top + plot_h - acc_h - seg_h;
                    let cat_color = p_series
                        .get(si)
                        .map(|s| chart_category_color(s.color_index))
                        .unwrap_or_else(theme::accent_blue);
                    let series_alpha = if hl_cat.is_some() && hl_cat != Some(si) {
                        0.18_f32
                    } else {
                        1.0_f32
                    };
                    p = p
                        .fill_style(cat_color.alpha(day_alpha * series_alpha))
                        .fill_rect(bar_x, y, bar_w, seg_h.max(1.0));
                    acc_h += seg_h;
                }
            }

            let show_label = di == 0 || di + 1 == n || (di % step == 0 && di + step / 2 + 1 < n);
            if show_label {
                let cx = slot_x + slot_w * 0.5;
                p = p
                    .fill_style(label_color)
                    .text_align(CanvasTextAlign::Center)
                    .text_baseline(CanvasTextBaseline::Top)
                    .fill_text(&day.short_label, cx, axis_top + plot_h + 6.0);
            }
        }
        p
    });

    // Interactive model legend pills (tap to isolate/highlight a model)
    let legend_series = series_arc.clone();
    let legend = dynamic(move || {
        let metric = metric_sig.get();
        let active_hl = highlight_series.get();
        let mut wrap = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for (idx, s) in legend_series.iter().enumerate() {
            let pct = match metric {
                ChartMetricMode::Tokens => s.tokens_share_pct,
                ChartMetricMode::Turns => s.turns_share_pct,
            };
            let selected = active_hl == Some(idx);
            let dimmed = active_hl.is_some() && !selected;
            let col = chart_category_color(s.color_index);
            wrap = wrap.child(
                button()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded_full()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .bg(if selected {
                        theme::tint(col)
                    } else {
                        theme::fill()
                    })
                    .opacity(if dimmed { 0.45 } else { 1.0 })
                    .active(|st| st.opacity(0.75))
                    .on_press(move || {
                        if highlight_series.get_untracked() == Some(idx) {
                            highlight_series.set(None);
                        } else {
                            highlight_series.set(Some(idx));
                        }
                    })
                    .child(view().size(px(7.0)).rounded_full().flex_shrink_0().bg(col))
                    .children((!s.is_other).then(|| model_brand_icon(&s.id, &s.label, 12.0)))
                    .child(
                        text(format!("{} {:.0}%", short_model_label(&s.label), pct))
                            .text_size(px(11.0))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .tabular_nums()
                            .text_color(if selected {
                                col
                            } else {
                                theme::text_secondary()
                            }),
                    ),
            );
        }
        wrap.into_element()
    });

    let inspect_days = days_arc.clone();
    let inspect_series = series_arc.clone();
    let inspection = dynamic(move || {
        let Some(di) = selected_day.get() else {
            return view()
                .w_full()
                .child(
                    text(copy::text(
                        "Tap a day bar or model chip to focus",
                        "点击柱体查看单日分布，或点击模型标签高亮",
                        "點擊長條檢視單日分佈，或點擊模型標籤高亮",
                    ))
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
                )
                .into_element();
        };
        let Some(day) = inspect_days.get(di) else {
            return view().into_element();
        };
        let metric = metric_sig.get();
        let vals = match metric {
            ChartMetricMode::Tokens => &day.token_values,
            ChartMetricMode::Turns => &day.turn_values,
        };
        let total: u64 = vals.iter().sum();
        let mut parts: Vec<(usize, u64)> = vals
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > 0)
            .map(|(i, v)| (i, *v))
            .collect();
        parts.sort_by_key(|a| std::cmp::Reverse(a.1));

        let summary = if total == 0 {
            copy::text("No activity", "无用量记录", "無用量紀錄").to_string()
        } else {
            parts
                .into_iter()
                .take(3)
                .filter_map(|(si, v)| {
                    let name = inspect_series.get(si)?.label.as_str();
                    let pct = (v as f64 / total as f64) * 100.0;
                    Some(format!("{} {:.0}%", short_model_label(name), pct))
                })
                .collect::<Vec<_>>()
                .join(" · ")
        };

        view()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .bg(theme::block_inset)
            .flex_col()
            .gap(px(2.0))
            .child(
                text(day.date_label.clone())
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .tabular_nums()
                    .text_color(theme::foreground),
            )
            .child(
                text(summary)
                    .text_size(px(theme::font_hint()))
                    .tabular_nums()
                    .text_color(theme::text_secondary),
            )
            .into_element()
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(sub_header)
        .child(
            view()
                .w_full()
                .h(px(chart_h))
                .relative()
                .on_layout(move |b: &Bounds<Points>| {
                    let w = b.size.width.0;
                    if w.is_finite() && w > 0.0 && (width_sig.get_untracked() - w).abs() > 1.0 {
                        width_sig.set(w);
                    }
                })
                .on_press(move |event: &PressEvent| {
                    let w = width_sig.get_untracked().max(220.0);
                    let plot_w = (w - axis_left - axis_right).max(1.0);
                    let rel_x = event.position.x.0 - axis_left;
                    if rel_x >= 0.0 && rel_x <= plot_w && day_count > 0 {
                        let idx = ((rel_x / plot_w) * day_count as f32).floor() as usize;
                        let clamped = idx.min(day_count - 1);
                        if selected_day.get_untracked() == Some(clamped) {
                            selected_day.set(None);
                        } else {
                            selected_day.set(Some(clamped));
                        }
                    }
                })
                .child(ms_canvas.size_full()),
        )
        .child(legend)
        .child(inspection)
        .into_element()
}

// ---------------------------------------------------------------------------
// 3. Token Composition Donut Card
// ---------------------------------------------------------------------------

fn composition_card(
    total_label: String,
    slices: Vec<UsageCompositionSliceView>,
) -> impl IntoElement {
    let slices_arc: Arc<[UsageCompositionSliceView]> = slices.into();
    let total: u64 = slices_arc.iter().map(|s| s.value).sum();
    let donut_size = 104.0_f32;

    let p_slices = slices_arc.clone();
    let donut = canvas(move || {
        let mut p = Painter::new();
        let cx = donut_size * 0.5;
        let cy = donut_size * 0.5;
        let radius = 40.0_f32;
        let stroke = 11.0_f32;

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

    let mut rows = view().flex_1().min_w(px(0.0)).flex_col().gap(px(9.0));
    for slice in slices_arc.iter() {
        let col = slice.tone.color();
        let ratio = slice.share_ratio.clamp(0.03, 1.0);
        rows = rows.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(3.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(view().size(px(7.0)).rounded_full().flex_shrink_0().bg(col))
                        .child(
                            text(slice.label.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        )
                        .child(
                            text(slice.value_text.clone())
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(theme::foreground),
                        )
                        .child(
                            view().w(px(34.0)).flex_row().justify_end().child(
                                text(slice.share_text.clone())
                                    .text_size(px(11.0))
                                    .tabular_nums()
                                    .text_color(theme::text_muted),
                            ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(3.5))
                        .rounded_full()
                        .bg(theme::fill)
                        .overflow_hidden()
                        .child(view().h_full().w(Percentage(ratio)).rounded_full().bg(col)),
                ),
        );
    }

    tonal_card()
        .p(px(14.0))
        .gap(px(12.0))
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
                .gap(px(16.0))
                .child(
                    view()
                        .size(px(donut_size))
                        .flex_shrink_0()
                        .relative()
                        .items_center()
                        .justify_center()
                        .child(donut.size_full())
                        .child(
                            view()
                                .absolute()
                                .inset(px(0.0))
                                .items_center()
                                .justify_center()
                                .flex_col()
                                .child(
                                    text(total_label)
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .tabular_nums()
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(copy::text("Total", "总量", "總量"))
                                        .text_size(px(10.0))
                                        .text_color(theme::text_muted),
                                ),
                        ),
                )
                .child(rows),
        )
}

// ---------------------------------------------------------------------------
// 4. Collapsible Subscription Quotas Card (Collapsed by default!)
// ---------------------------------------------------------------------------

fn quotas_accordion_card(
    items: Vec<UsageQuotaCardView>,
    loading: bool,
    error: Option<SharedString>,
    expanded: Signal<bool>,
    show_all: Signal<bool>,
    on_refresh: Action,
) -> impl IntoElement {
    let is_expanded = expanded.get();
    let active_count = items.iter().filter(|q| q.active).count();
    let inactive_count = items.len().saturating_sub(active_count);
    let tightest_remaining: Option<f32> = items
        .iter()
        .filter(|q| q.active)
        .filter_map(|q| q.lowest_remaining_percent)
        .min_by(|a, b| a.total_cmp(b));

    let summary_text = if loading && items.is_empty() {
        copy::text(
            "Checking Agent quotas…",
            "正在获取订阅额度…",
            "正在取得訂閱額度…",
        )
        .to_string()
    } else if active_count > 0 {
        if let Some(min_pct) = tightest_remaining {
            copy::fill(
                "{n} active · min {pct}% left",
                "{n} 个活跃 · 最低剩余 {pct}%",
                "{n} 個活躍 · 最低剩餘 {pct}%",
                &[
                    ("n", active_count.to_string()),
                    ("pct", format!("{min_pct:.0}")),
                ],
            )
        } else {
            copy::fill(
                "{n} active subscriptions",
                "{n} 个活跃订阅",
                "{n} 個活躍訂閱",
                &[("n", active_count.to_string())],
            )
        }
    } else {
        copy::text(
            "Tap to inspect Agent quotas",
            "点击展开查看订阅额度",
            "點擊展開檢視訂閱額度",
        )
        .to_string()
    };

    let pill_badge = tightest_remaining.map(|pct| {
        let tone = if pct <= 15.0 {
            UsageTone::Danger
        } else if pct <= 35.0 {
            UsageTone::Warning
        } else {
            UsageTone::Success
        };
        (format!("{pct:.0}%"), tone)
    });

    let mut card = tonal_card().child(
        button()
            .test_id("usage-quotas-toggle")
            .w_full()
            .min_h(px(58.0))
            .px(px(14.0))
            .py(px(12.0))
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .active(|s| s.bg(theme::row_pressed_bg()))
            .on_press(move || expanded.update(|v| *v = !*v))
            .child(
                view()
                    .size(px(34.0))
                    .rounded(px(10.0))
                    .flex_shrink_0()
                    .bg(theme::tint(theme::accent_success()))
                    .items_center()
                    .justify_center()
                    .child(
                        svg(icon!("gauge"))
                            .size(px(16.0))
                            .text_color(theme::accent_success),
                    ),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        text(copy::text("Subscription quotas", "订阅额度", "訂閱額度"))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground),
                    )
                    .child(
                        text(summary_text)
                            .truncate()
                            .text_size(px(theme::font_hint()))
                            .tabular_nums()
                            .text_color(theme::text_muted),
                    ),
            )
            .children(pill_badge.map(|(lbl, tone)| status_pill(lbl, tone)))
            .child(
                svg(if is_expanded {
                    icon!("chevron-up")
                } else {
                    icon!("chevron-down")
                })
                .size(px(15.0))
                .flex_shrink_0()
                .text_color(theme::text_muted),
            ),
    );

    if !is_expanded {
        return card;
    }

    let show_inactive = show_all.get() || active_count == 0;
    let visible: Vec<UsageQuotaCardView> = items
        .into_iter()
        .filter(|q| show_inactive || q.active)
        .collect();

    let mut content = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .px(px(14.0))
        .pb(px(14.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(when(
                    move || inactive_count > 0 && active_count > 0,
                    move || {
                        action::link(
                            move || {
                                if show_all.get() {
                                    copy::text("Active only", "仅活跃", "僅活躍").to_string()
                                } else {
                                    copy::fill(
                                        "Show all ({n})",
                                        "显示全部 ({n})",
                                        "顯示全部 ({n})",
                                        &[("n", (active_count + inactive_count).to_string())],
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
                        .rounded(px(8.0))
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
                                copy::text("Refresh quotas", "刷新额度", "重新整理額度")
                            })
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_secondary),
                        ),
                ),
        );

    if let Some(err) = error {
        content = content.child(
            text(err)
                .text_size(px(theme::font_hint()))
                .text_color(theme::accent_red),
        );
    }

    if visible.is_empty() {
        content = content.child(
            text(copy::text(
                "No active Agent subscription quotas detected.",
                "未检测到活跃的 Agent 订阅额度。",
                "未偵測到活躍的 Agent 訂閱額度。",
            ))
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        );
    } else {
        for item in visible {
            content = content.child(quota_agent_row(item));
        }
    }

    card = card.child(content);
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
        .rounded(px(12.0))
        .bg(theme::block_inset)
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .bg(theme::block_surface)
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(agent_brand_icon(&item.agent_id, 16.0)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(item.agent_label)
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .children((!header_meta.is_empty()).then(|| {
                            text(header_meta.join(" · "))
                                .truncate()
                                .text_size(px(11.0))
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
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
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
        box_view = box_view.child(text(note).text_size(px(11.0)).text_color(theme::text_muted));
    }

    box_view
}

// ---------------------------------------------------------------------------
// 5. Ranked Breakdown Card (Brand icons + proportional bars)
// ---------------------------------------------------------------------------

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

    let mut card = tonal_card()
        .p(px(14.0))
        .gap(px(12.0))
        .child(
            text(copy::text("Breakdown", "排行明细", "排行明細"))
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
        // Recessed segmented tabs
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .p(px(3.0))
                .rounded(px(10.0))
                .bg(theme::fill)
                .children(UsageRankedTabView::ALL.into_iter().map(move |entry| {
                    let active = tab == entry;
                    button()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(30.0))
                        .rounded(px(7.0))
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
                                    theme::text_muted()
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
            view().w_full().py(px(20.0)).items_center().child(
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
        let mut rows_col = view().w_full().flex_col().gap(px(14.0)).pt(px(2.0));
        for (idx, row) in filtered.into_iter().enumerate() {
            let ratio = row.share_ratio.clamp(0.03, 1.0);
            let bar_col = chart_category_color(idx);
            let row_icon = match tab {
                UsageRankedTabView::Models => model_brand_icon(&row.id, &row.label, 15.0),
                UsageRankedTabView::Agents => {
                    let id = row.agent_brand.as_deref().unwrap_or(&row.id);
                    agent_brand_icon(id, 15.0)
                }
                UsageRankedTabView::Projects => svg(icon!("folder"))
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(theme::text_secondary)
                    .into_element(),
                UsageRankedTabView::Sources => source_brand_icon(&row.id, &row.label, 15.0),
            };
            rows_col = rows_col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        view()
                            .size(px(30.0))
                            .rounded(px(9.0))
                            .flex_shrink_0()
                            .bg(theme::block_inset)
                            .items_center()
                            .justify_center()
                            .child(row_icon),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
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
                                    .h(px(4.0))
                                    .rounded_full()
                                    .bg(theme::fill)
                                    .overflow_hidden()
                                    .child(
                                        view()
                                            .h_full()
                                            .w(Percentage(ratio))
                                            .rounded_full()
                                            .bg(bar_col),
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
                                            .text_size(px(11.0))
                                            .tabular_nums()
                                            .text_color(theme::text_muted),
                                    )
                                    .child(
                                        text(row.share_text.clone())
                                            .text_size(px(11.0))
                                            .tabular_nums()
                                            .text_color(theme::text_muted),
                                    ),
                            ),
                    ),
            );
        }
        card = card.child(rows_col);
    }

    card
}

// ---------------------------------------------------------------------------
// 6. Filter Usage Bottom Sheet (with Agent / Model / Source / Project icons)
// ---------------------------------------------------------------------------

fn filter_sheet(
    open: Signal<bool>,
    active_tab: Signal<UsageFilterKindView>,
    search_sig: Signal<String>,
    snapshot: Signal<UsageSnapshotView>,
    filters: Signal<UsageActiveFiltersView>,
    on_toggle: Rc<dyn Fn(UsageFilterKindView, String)>,
    on_clear: Action,
) -> impl IntoElement {
    bottom_sheet(
        move || open.get(),
        move || {
            dismiss_keyboard();
            open.set(false);
        },
        view()
            .w_full()
            .flex_col()
            .child(sheet_header(
                copy::text("Filter usage", "筛选用量", "篩選用量"),
                move || {
                    dismiss_keyboard();
                    open.set(false);
                },
            ))
            .child(
                sheet_body()
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .p(px(3.0))
                            .rounded(px(10.0))
                            .bg(theme::fill)
                            .children(UsageFilterKindView::ALL.into_iter().map(move |kind| {
                                let selected = move || active_tab.get() == kind;
                                button()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h(px(32.0))
                                    .rounded(px(7.0))
                                    .items_center()
                                    .justify_center()
                                    .flex_row()
                                    .gap(px(4.0))
                                    .bg(move || {
                                        if selected() {
                                            theme::block_surface()
                                        } else {
                                            clear_bg()
                                        }
                                    })
                                    .on_press(move || {
                                        search_sig.set(String::new());
                                        active_tab.set(kind);
                                    })
                                    .child(
                                        text(move || {
                                            let c = filters.with(|f| f.count_for(kind));
                                            if c > 0 {
                                                format!("{} ({c})", kind.label())
                                            } else {
                                                kind.label().to_string()
                                            }
                                        })
                                        .truncate()
                                        .text_size(px(theme::font_hint()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(
                                            move || {
                                                if selected() {
                                                    theme::foreground()
                                                } else {
                                                    theme::text_muted()
                                                }
                                            },
                                        ),
                                    )
                            })),
                    )
                    .child(when(
                        move || {
                            let kind = active_tab.get();
                            snapshot.with(|s| s.filter_options.for_kind(kind).len() > 6)
                        },
                        move || {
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
                                        copy::text("Search options", "搜索选项", "搜尋選項"),
                                    )
                                    .flex_1(),
                                )
                        },
                    ))
                    .child(scroll().w_full().max_h(px(330.0)).child(dynamic({
                        let on_toggle = on_toggle.clone();
                        move || {
                            let kind = active_tab.get();
                            let query = search_sig.get().trim().to_ascii_lowercase();
                            let options: Vec<UsageFilterOptionView> = snapshot.with(|s| {
                                s.filter_options
                                    .for_kind(kind)
                                    .iter()
                                    .filter(|o| {
                                        query.is_empty()
                                            || o.label.to_ascii_lowercase().contains(&query)
                                            || o.id.to_ascii_lowercase().contains(&query)
                                    })
                                    .cloned()
                                    .collect()
                            });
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
                            let mut card = tonal_card();
                            for (i, opt) in options.into_iter().enumerate() {
                                if i > 0 {
                                    card = card.child(
                                        view()
                                            .h(px(1.0))
                                            .ml(px(54.0))
                                            .mr(px(14.0))
                                            .bg(theme::hairline),
                                    );
                                }
                                let is_checked = active.contains(kind, &opt.id);
                                let on_toggle = on_toggle.clone();
                                let opt_id = opt.id.clone();
                                card = card.child(
                                    button()
                                        .w_full()
                                        .min_h(px(50.0))
                                        .px(px(14.0))
                                        .py(px(9.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(11.0))
                                        .active(|s| s.bg(theme::row_pressed_bg()))
                                        .on_press(move || on_toggle(kind, opt_id.clone()))
                                        .child(
                                            view()
                                                .size(px(30.0))
                                                .rounded(px(9.0))
                                                .flex_shrink_0()
                                                .bg(if is_checked {
                                                    theme::tint(theme::accent_blue())
                                                } else {
                                                    theme::block_inset()
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(filter_option_icon(
                                                    kind, &opt.id, &opt.label, 16.0,
                                                )),
                                        )
                                        .child(
                                            text(opt.label)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(if is_checked {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(theme::foreground),
                                        )
                                        .child(
                                            view()
                                                .size(px(22.0))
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
                                    dismiss_keyboard();
                                    open.set(false);
                                })
                                .flex_1(),
                            ),
                    ),
            ),
    )
}

// ---------------------------------------------------------------------------
// Helpers & Brand Icon Resolvers
// ---------------------------------------------------------------------------

fn chart_empty_box(msg: &'static str) -> impl IntoElement {
    view()
        .w_full()
        .h(px(110.0))
        .rounded(px(12.0))
        .bg(theme::block_inset)
        .items_center()
        .justify_center()
        .child(
            text(msg)
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_muted),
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
                .text_size(px(11.0))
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
                .text_size(px(11.0))
                .text_color(theme::text_muted),
        )
}

fn status_pill(label: String, tone: UsageTone) -> impl IntoElement {
    let fg = tone.color();
    view()
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(theme::tint(fg))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(fg),
        )
}

fn filter_option_icon(kind: UsageFilterKindView, id: &str, label: &str, size: f32) -> AnyElement {
    match kind {
        UsageFilterKindView::Agent => agent_brand_icon(id, size),
        UsageFilterKindView::Model => model_brand_icon(id, label, size),
        UsageFilterKindView::ModelSource => source_brand_icon(id, label, size),
        UsageFilterKindView::Project => svg(icon!("folder"))
            .size(px(size))
            .flex_shrink_0()
            .text_color(theme::text_secondary)
            .into_element(),
    }
}

fn agent_brand_icon(agent_id: &str, size: f32) -> AnyElement {
    let src = vibex_brands::agent_mark(agent_id)
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("bot"));
    svg(src)
        .size(px(size))
        .flex_shrink_0()
        .text_color(theme::foreground)
        .into_element()
}

fn model_brand_icon(model_id: &str, model_label: &str, size: f32) -> AnyElement {
    let src = vibex_brands::model_mark(model_id)
        .or_else(|| vibex_brands::model_mark(model_label))
        .or_else(|| vibex_brands::agent_mark(model_id))
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("sparkles"));
    svg(src)
        .size(px(size))
        .flex_shrink_0()
        .text_color(theme::foreground)
        .into_element()
}

fn source_brand_icon(source_id: &str, source_label: &str, size: f32) -> AnyElement {
    let combined = format!("{source_id} {source_label}");
    let src = vibex_brands::agent_mark(&combined)
        .or_else(|| vibex_brands::model_mark(&combined))
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("server"));
    svg(src)
        .size(px(size))
        .flex_shrink_0()
        .text_color(theme::foreground)
        .into_element()
}

fn heatmap_level(value: u64, maximum: u64) -> u8 {
    if value == 0 || maximum == 0 {
        0
    } else {
        ((value as f64 / maximum as f64 * 4.0).ceil() as u8).clamp(1, 4)
    }
}

fn heatmap_level_color(level: u8) -> Hsla {
    let base = theme::accent_blue();
    match level {
        0 => theme::foreground().alpha(0.08),
        1 => base.alpha(0.32),
        2 => base.alpha(0.54),
        3 => base.alpha(0.76),
        _ => base.alpha(0.98),
    }
}

fn chart_category_color(index: usize) -> Hsla {
    const TOKENS: [&str; 10] = [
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
    theme::color_token_or(TOKENS[index % TOKENS.len()], theme::accent_blue)
}

fn short_model_label(label: &str) -> String {
    let trimmed = label.trim();
    if trimmed.chars().count() <= 18 {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(17).collect();
        format!("{head}…")
    }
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
