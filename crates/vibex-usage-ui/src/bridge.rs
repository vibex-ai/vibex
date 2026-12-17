//! Typed bidirectional bridge between the GPUI desktop host and the embedded
//! Native Shell (`nsh`) Usage Statistics dashboard.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use vibex_core::{
    AgentSubscriptionQuota, AgentUsageDimension, AgentUsageRange, AgentUsageSortDirection,
    AgentUsageSortMetric, AgentUsageStatistics, AgentUsageStatisticsRequest,
};

/// The time ranges the toolbar offers, in segmented-slider order.
pub const USAGE_RANGES: [AgentUsageRange; 4] = [
    AgentUsageRange::Today,
    AgentUsageRange::Last7Days,
    AgentUsageRange::Last30Days,
    AgentUsageRange::AllTime,
];

/// Packed `0xRRGGBBAA` color copied across the GPUI → NSH bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeRgba(pub u32);

/// Locale mirrored from the host application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageLocale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl UsageLocale {
    pub const fn from_shared(locale: vibex_ui::locale::Locale) -> Self {
        match locale {
            vibex_ui::locale::Locale::En => Self::En,
            vibex_ui::locale::Locale::ZhCn => Self::ZhCn,
            vibex_ui::locale::Locale::ZhTw => Self::ZhTw,
            vibex_ui::locale::Locale::Ja => Self::Ja,
            vibex_ui::locale::Locale::Ko => Self::Ko,
            vibex_ui::locale::Locale::De => Self::De,
            vibex_ui::locale::Locale::Fr => Self::Fr,
            vibex_ui::locale::Locale::Es => Self::Es,
            vibex_ui::locale::Locale::PtBr => Self::PtBr,
            vibex_ui::locale::Locale::Ru => Self::Ru,
        }
    }

    pub const fn shared(self) -> vibex_ui::locale::Locale {
        match self {
            Self::En => vibex_ui::locale::Locale::En,
            Self::ZhCn => vibex_ui::locale::Locale::ZhCn,
            Self::ZhTw => vibex_ui::locale::Locale::ZhTw,
            Self::Ja => vibex_ui::locale::Locale::Ja,
            Self::Ko => vibex_ui::locale::Locale::Ko,
            Self::De => vibex_ui::locale::Locale::De,
            Self::Fr => vibex_ui::locale::Locale::Fr,
            Self::Es => vibex_ui::locale::Locale::Es,
            Self::PtBr => vibex_ui::locale::Locale::PtBr,
            Self::Ru => vibex_ui::locale::Locale::Ru,
        }
    }

    pub fn tr(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            other => {
                let shared = vibex_ui::locale_copy::localized(other.shared(), en);
                if shared.is_empty() { en } else { shared }
            }
        }
    }

    pub fn tr_fmt(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut rendered = self.tr(en, zh_cn, zh_tw).to_string();
        for (key, value) in args {
            rendered = rendered.replace(&format!("{{{key}}}"), value);
        }
        rendered
    }
}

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

#[derive(Debug, Clone, PartialEq)]
pub struct UsageAppearance {
    pub interface_font_size_px: u16,
    pub code_font_size_px: u16,
    pub window_scale_percent: u16,
    pub ui_font_family: Option<String>,
    pub code_font_family: Option<String>,
    pub reduced_motion: bool,
}

impl Default for UsageAppearance {
    fn default() -> Self {
        Self {
            interface_font_size_px: 14,
            code_font_size_px: 13,
            window_scale_percent: 100,
            ui_font_family: None,
            code_font_family: None,
            reduced_motion: false,
        }
    }
}

impl UsageAppearance {
    pub fn ui_font_scale(&self) -> f32 {
        self.font_scale() * self.ui_scale()
    }

    /// Proportional interface zoom factor for `nsh_platform_gpui::AppView::set_ui_scale`.
    pub fn ui_scale(&self) -> f32 {
        (self.window_scale_percent.clamp(75, 200) as f32) / 100.0
    }

    /// Relative typography scale for `nsh_platform_gpui::AppView::set_font_scale`
    /// when paired with [`Self::ui_scale`].
    pub fn font_scale(&self) -> f32 {
        (self.interface_font_size_px.clamp(11, 22) as f32) / 14.0
    }
}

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
pub struct UsageBridge {
    latest: Mutex<UsageSnapshot>,
    snapshot_subs: Mutex<Vec<UnboundedSender<UsageSnapshot>>>,
    command_tx: UnboundedSender<UsageCommand>,
    reduced_motion: AtomicBool,
}

impl UsageBridge {
    pub fn new(initial: UsageSnapshot) -> (Arc<Self>, UnboundedReceiver<UsageCommand>) {
        let initial_reduced = initial.appearance.reduced_motion;
        let (command_tx, command_rx) = mpsc::unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            snapshot_subs: Mutex::new(Vec::new()),
            command_tx,
            reduced_motion: AtomicBool::new(initial_reduced),
        });
        (bridge, command_rx)
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion.load(Ordering::Relaxed)
    }

    pub fn push_snapshot(&self, snapshot: UsageSnapshot) {
        self.reduced_motion
            .store(snapshot.appearance.reduced_motion, Ordering::Relaxed);
        if let Ok(mut guard) = self.latest.lock() {
            *guard = snapshot.clone();
        }
        if let Ok(mut subs) = self.snapshot_subs.lock() {
            subs.retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
        }
    }

    pub fn latest_snapshot(&self) -> UsageSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<UsageSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        if let Ok(mut subs) = self.snapshot_subs.lock() {
            subs.push(tx);
        }
        rx
    }

    pub fn send(&self, cmd: UsageCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }
}
