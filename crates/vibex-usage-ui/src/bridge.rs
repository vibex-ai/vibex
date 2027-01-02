//! Typed bidirectional bridge between the GPUI desktop host and the embedded
//! Native Shell (`nsh`) Usage Statistics dashboard.

use std::sync::Arc;

use vibex_core::{
    AgentSubscriptionQuota, AgentUsageDimension, AgentUsageRange, AgentUsageSortDirection,
    AgentUsageSortMetric, AgentUsageStatistics, AgentUsageStatisticsRequest,
};
pub use vibex_nsh_ui::ThemeRgba;

/// The time ranges the toolbar offers, in segmented-slider order.
pub const USAGE_RANGES: [AgentUsageRange; 4] = [
    AgentUsageRange::Today,
    AgentUsageRange::Last7Days,
    AgentUsageRange::Last30Days,
    AgentUsageRange::AllTime,
];

/// Locale mirrored from the host application.
pub type UsageLocale = vibex_nsh_ui::NshLocale;

/// Active theme palette pushed from `cx.theme()` so the embedded NSH surface
/// blends seamlessly into the desktop window in both light and dark modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageThemePalette {
    pub dark: bool,
    pub canvas_bg: ThemeRgba,
    pub surface_card: ThemeRgba,
    pub surface_tile: ThemeRgba,
    pub surface_elevated: ThemeRgba,
    pub surface_subtle: ThemeRgba,
    pub surface_hover: ThemeRgba,
    pub surface_active: ThemeRgba,
    pub pill_track: ThemeRgba,
    pub input_bg: ThemeRgba,
    pub border: ThemeRgba,
    pub border_subtle: ThemeRgba,
    pub border_strong: ThemeRgba,
    pub fg: ThemeRgba,
    pub fg_secondary: ThemeRgba,
    pub fg_muted: ThemeRgba,
    pub primary: ThemeRgba,
    pub primary_fg: ThemeRgba,
    pub info: ThemeRgba,
    pub success: ThemeRgba,
    pub warning: ThemeRgba,
    pub danger: ThemeRgba,
    pub chart_grid: ThemeRgba,
    pub chart_series: [ThemeRgba; 5],
    pub chart_categories: [ThemeRgba; 10],
}

pub type UsageAppearance = vibex_nsh_ui::NshUiAppearance;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageFilterKind {
    Agent,
    ModelSource,
    Model,
    Project,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageContentState {
    Loading,
    Empty,
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageTrendView {
    #[default]
    Bars,
    Heatmap,
    Models,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageModelMetric {
    Requests,
    #[default]
    TotalTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageHeatmapMetric {
    #[default]
    Tokens,
    Turns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageRankedTab {
    #[default]
    Models,
    Agents,
    Projects,
    Sessions,
}

/// Complete immutable snapshot projected from the GPUI desktop host into NSH.
///
/// Heavy payloads (`statistics`, `subscription_quotas`) are reference-counted
/// (`Arc`) so cloning across bridge subscribers and NSH reactive signals stays
/// O(1).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageSnapshot {
    pub revision: u64,
    /// Monotonic sequence incremented each time the user navigates into Usage
    /// Statistics so the dashboard replays its staggered entrance reveal.
    pub enter_seq: u64,
    /// Whether Usage Statistics is currently visible on screen. While `false`,
    /// the retained surface parks its reveal channels at their initial hidden
    /// keyframes so returning from the sidebar never flashes stale content.
    pub page_visible: bool,
    pub locale: UsageLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<UsageThemePalette>,
    pub appearance: UsageAppearance,
    pub now_ms: i64,

    pub has_backend: bool,
    pub request: AgentUsageStatisticsRequest,
    pub statistics: Option<Arc<AgentUsageStatistics>>,
    pub loading: bool,
    pub stale: bool,
    pub error: Option<(String, String)>,

    pub subscription_quotas: Arc<[AgentSubscriptionQuota]>,
    pub quotas_loading: bool,
    pub quotas_loaded: bool,
    pub quotas_error: Option<String>,
}

impl Default for UsageSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            enter_seq: 0,
            page_visible: true,
            locale: UsageLocale::En,
            dark_mode: true,
            theme_palette: None,
            appearance: UsageAppearance::default(),
            now_ms: 0,
            has_backend: false,
            request: AgentUsageStatisticsRequest::default(),
            statistics: None,
            loading: false,
            stale: false,
            error: None,
            subscription_quotas: Arc::from([]),
            quotas_loading: false,
            quotas_loaded: false,
            quotas_error: None,
        }
    }
}

/// Typed commands emitted from NSH interactions back to the GPUI host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageCommand {
    ChooseRange(AgentUsageRange),
    ChooseCustomRange {
        start_date: String,
        end_date: String,
    },
    ChooseDimension(AgentUsageDimension),
    ToggleFilter {
        kind: UsageFilterKind,
        id: String,
    },
    ClearFilter(UsageFilterKind),
    ClearAllFilters,
    ApplyTableSort {
        metric: AgentUsageSortMetric,
        direction: AgentUsageSortDirection,
    },
    RefreshAll,
    RefreshQuotas {
        force: bool,
    },
    DismissError,
}

/// Thread-safe bridge connecting the GPUI `UsageView` host and NSH `UsageDashboardRoot`.
pub type UsageBridge = vibex_nsh_ui::NshBridge<Arc<UsageSnapshot>, UsageCommand>;
