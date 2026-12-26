//! Pure formatting, aggregation, axis scaling, label bounding, and quota
//! sorting helpers for the NSH Usage Statistics dashboard.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike as _, Duration, Local, NaiveDate, TimeZone as _};
use vibex_core::{
    AgentQuotaStatus, AgentSubscriptionQuota, AgentUsageAggregate, AgentUsageAnnualDay,
    AgentUsageAnnualProjection, AgentUsageCacheHitRate, AgentUsageCoverageSummary,
    AgentUsageDailyModelUsage, AgentUsageDimension, AgentUsageFilterOption,
    AgentUsageMetricCoverage, AgentUsageMetricValue, AgentUsageRange, AgentUsageTrendBucket,
    AgentUsageTrendMetric,
};

use crate::bridge::{
    USAGE_RANGES, UsageContentState, UsageHeatmapMetric, UsageLocale, UsageModelMetric,
};

pub const USAGE_CHART_HEIGHT: f32 = 196.0;
pub const USAGE_HEATMAP_CELL_MIN_HEIGHT: f32 = 12.0;
pub const USAGE_HEATMAP_CELL_MAX_HEIGHT: f32 = 20.0;
pub const USAGE_HEATMAP_GAP: f32 = 3.0;
pub const USAGE_HEATMAP_MIN_WIDTH: f32 = 840.0;
pub const USAGE_MODEL_CHART_MIN_WIDTH: f32 = 520.0;
pub const USAGE_MODEL_WINDOW_DAYS: usize = 30;
pub const USAGE_SESSION_FILTER_MENU_WIDTH: f32 = 420.0;
pub const USAGE_SESSION_FILTER_LABEL_MAX_WIDTH_UNITS: usize = 48;
pub const USAGE_SUMMARY_TILE_HEIGHT: f32 = 76.0;
pub const USAGE_SUMMARY_METRIC_COUNT: usize = 6;
pub const USAGE_LOADING_TABLE_ROWS: usize = 5;
pub const USAGE_MODEL_LIMIT: usize = 10;
pub const USAGE_OTHER_MODEL_ID: &str = "__vibex_other_models__";
pub const USAGE_AGENT_DEFAULT_MODEL_ID: &str = "__vibex_agent_default_model__";
pub const TREND_LABEL_LIMIT: usize = 8;
pub const TREND_LABEL_STEP: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageHeatmapEntry {
    pub label: String,
    pub value: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageModelIdentity {
    pub id: String,
    pub label: String,
    pub other: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StackedPoint {
    pub y0: f32,
    pub y1: f32,
}

/// Position of `range` in [`USAGE_RANGES`].
pub fn usage_range_index(range: AgentUsageRange) -> usize {
    USAGE_RANGES
        .iter()
        .position(|candidate| *candidate == range)
        .unwrap_or(0)
}

pub fn usage_range_label(range: AgentUsageRange, locale: UsageLocale) -> &'static str {
    match range {
        AgentUsageRange::Today => locale.tr("Today", "今天", "今天"),
        AgentUsageRange::Last7Days => locale.tr("7 days", "7 天", "7 天"),
        AgentUsageRange::Last30Days => locale.tr("30 days", "30 天", "30 天"),
        AgentUsageRange::AllTime => locale.tr("All", "全部", "全部"),
        AgentUsageRange::Custom => locale.tr("Custom", "自定义", "自訂"),
    }
}

pub fn parse_iso_date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()
}

pub fn format_iso_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

pub fn resolve_today_date(now_ms: i64) -> NaiveDate {
    if now_ms > 0
        && let Some(dt) = Local.timestamp_millis_opt(now_ms).single()
    {
        return dt.date_naive();
    }
    Local::now().date_naive()
}

pub fn month_first_day(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

pub fn shift_calendar_month(month_first: NaiveDate, delta_months: i32) -> NaiveDate {
    let base = month_first_day(month_first);
    let total_months = base.year() * 12 + (base.month() as i32 - 1) + delta_months;
    let year = total_months.div_euclid(12);
    let month = (total_months.rem_euclid(12) + 1) as u32;
    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(base)
}

pub fn previous_month_range(today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let this_month_start = month_first_day(today);
    let prev_month_end = this_month_start - Duration::days(1);
    let prev_month_start = month_first_day(prev_month_end);
    (prev_month_start, prev_month_end)
}

/// Returns a stable 42-day (6-week, Monday-first) grid covering `month_first`.
pub fn calendar_month_cells(month_first: NaiveDate) -> Vec<NaiveDate> {
    let first = month_first_day(month_first);
    let offset = first.weekday().num_days_from_monday() as i64;
    let grid_start = first - Duration::days(offset);
    (0..42).map(|i| grid_start + Duration::days(i)).collect()
}

pub fn calendar_weekday_headers(locale: UsageLocale) -> [&'static str; 7] {
    match locale {
        UsageLocale::ZhCn | UsageLocale::ZhTw => ["一", "二", "三", "四", "五", "六", "日"],
        UsageLocale::Ja => ["月", "火", "水", "木", "金", "土", "日"],
        UsageLocale::Ko => ["월", "화", "수", "목", "금", "토", "일"],
        UsageLocale::De => ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"],
        UsageLocale::Fr => ["Lu", "Ma", "Me", "Je", "Ve", "Sa", "Di"],
        UsageLocale::Es => ["Lu", "Ma", "Mi", "Ju", "Vi", "Sá", "Do"],
        UsageLocale::PtBr => ["Se", "Te", "Qa", "Qi", "Sx", "Sá", "Do"],
        UsageLocale::Ru => ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"],
        UsageLocale::En => ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"],
    }
}

pub fn format_calendar_month_title(month_first: NaiveDate, locale: UsageLocale) -> String {
    match locale {
        UsageLocale::ZhCn | UsageLocale::ZhTw | UsageLocale::Ja => {
            format!("{}年{}月", month_first.year(), month_first.month())
        }
        UsageLocale::Ko => format!("{}년 {}월", month_first.year(), month_first.month()),
        _ => format!(
            "{} {}",
            month_label(month_first.month(), locale),
            month_first.year()
        ),
    }
}

pub fn format_custom_range_trigger_label(
    start_date: Option<&str>,
    end_date: Option<&str>,
    today: NaiveDate,
    locale: UsageLocale,
) -> String {
    let (Some(start), Some(end)) = (
        start_date.and_then(parse_iso_date),
        end_date.and_then(parse_iso_date),
    ) else {
        return usage_range_label(AgentUsageRange::Custom, locale).to_string();
    };
    if start == end {
        if start.year() == today.year() {
            format!("{:02}-{:02}", start.month(), start.day())
        } else {
            format_iso_date(start)
        }
    } else if start.year() == end.year() && start.year() == today.year() {
        format!(
            "{:02}-{:02} ~ {:02}-{:02}",
            start.month(),
            start.day(),
            end.month(),
            end.day()
        )
    } else {
        format!("{} ~ {}", format_iso_date(start), format_iso_date(end))
    }
}

pub fn format_custom_range_summary(
    start: NaiveDate,
    end: NaiveDate,
    locale: UsageLocale,
) -> String {
    let days = (end.signed_duration_since(start).num_days() + 1).max(1);
    let span = if start == end {
        format_iso_date(start)
    } else if start.year() == end.year() {
        format!(
            "{:02}-{:02} ~ {:02}-{:02}",
            start.month(),
            start.day(),
            end.month(),
            end.day()
        )
    } else {
        format!("{} ~ {}", format_iso_date(start), format_iso_date(end))
    };
    if days == 1 {
        locale.tr_fmt(
            "{span} · 1 day",
            "{span} · 1 天",
            "{span} · 1 天",
            &[("span", span)],
        )
    } else {
        locale.tr_fmt(
            "{span} · {days} days",
            "{span} · {days} 天",
            "{span} · {days} 天",
            &[("span", span), ("days", days.to_string())],
        )
    }
}

pub fn dimension_label(dimension: AgentUsageDimension, locale: UsageLocale) -> &'static str {
    match dimension {
        AgentUsageDimension::Time => locale.tr("Time", "时间", "時間"),
        AgentUsageDimension::Agent => locale.tr("Agent", "Agent", "Agent"),
        AgentUsageDimension::Project => locale.tr("Project", "项目", "專案"),
        AgentUsageDimension::ModelProvider => locale.tr("Model source", "模型来源", "模型來源"),
        AgentUsageDimension::Model => locale.tr("Model", "模型", "模型"),
    }
}

pub fn dimension_tab_label(dimension: AgentUsageDimension, locale: UsageLocale) -> &'static str {
    match dimension {
        AgentUsageDimension::Time => locale.tr("Time", "时间", "時間"),
        AgentUsageDimension::Agent => locale.tr("Agent", "Agent", "Agent"),
        AgentUsageDimension::Project => locale.tr("Project", "项目", "專案"),
        AgentUsageDimension::ModelProvider => {
            locale.tr("Model provider", "模型供应商", "模型供應商")
        }
        AgentUsageDimension::Model => locale.tr("Model", "模型", "模型"),
    }
}

pub fn toggle_typed<T: PartialEq>(values: &mut Vec<T>, value: T) {
    if let Some(index) = values.iter().position(|current| current == &value) {
        values.remove(index);
    } else {
        values.push(value);
    }
}

pub fn usage_content_state(
    requests: Option<u64>,
    loading: bool,
    has_error: bool,
) -> UsageContentState {
    match requests {
        Some(_) => UsageContentState::Ready,
        None if loading => UsageContentState::Loading,
        None if has_error => UsageContentState::Unavailable,
        None => UsageContentState::Empty,
    }
}

pub fn summary_columns(viewport_width: f32) -> usize {
    if viewport_width >= 1120.0 {
        6
    } else if viewport_width >= 680.0 {
        3
    } else {
        2
    }
}

pub fn quota_grid_columns(viewport_width: f32) -> usize {
    if viewport_width >= 1120.0 {
        3
    } else if viewport_width >= 700.0 {
        2
    } else {
        1
    }
}

/// Bounds a session title to [`USAGE_SESSION_FILTER_LABEL_MAX_WIDTH_UNITS`]
/// width units (ASCII = 1, non-ASCII = 2), appending `...` when truncated.
pub fn bounded_usage_session_filter_label(value: &str) -> String {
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

/// Label a cross-filter trigger shows for its current selection.
pub fn usage_filter_trigger_label(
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
/// real period-over-period percentage change in total tokens.
pub fn compute_period_trend_delta(buckets: &[AgentUsageTrendBucket]) -> Option<f64> {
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

/// Normalizes inclusive `input` tokens to uncached input without
/// double-counting `cache_read` tokens (re-exported from `vibex-core`).
pub use vibex_core::uncached_input_tokens_without_cache_double_count;

/// Partitions `output` into visible output and thought tokens without
/// double-counting adapters whose `output_tokens` already includes
/// `thought_tokens` (such as Antigravity and Codex).
pub fn visible_output_tokens_without_thought_double_count(
    uncached_input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    thought: u64,
    total_reported: Option<u64>,
) -> u64 {
    let normalized_input = uncached_input_tokens_without_cache_double_count(
        uncached_input,
        cache_read,
        cache_write,
        output,
        total_reported,
    );
    let base_sum = normalized_input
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

pub fn metric_coverage_label(
    coverage: AgentUsageMetricCoverage,
    locale: UsageLocale,
) -> &'static str {
    match coverage {
        AgentUsageMetricCoverage::Complete => locale.tr("Reported", "已上报", "已回報"),
        AgentUsageMetricCoverage::Derived => locale.tr(
            "Derived from input + output",
            "由输入 + 输出推导",
            "由輸入 + 輸出推導",
        ),
        AgentUsageMetricCoverage::Partial => locale.tr("Partial", "部分上报", "部分回報"),
        AgentUsageMetricCoverage::Unknown => locale.tr("Not reported", "未上报", "未回報"),
    }
}

pub fn metric_full_value(metric: &AgentUsageMetricValue, locale: UsageLocale) -> String {
    metric
        .value
        .map(format_full_number)
        .unwrap_or_else(|| locale.tr("Unknown", "未知", "未知").to_string())
}

pub fn usage_metric_compact_text(metric: &AgentUsageMetricValue) -> String {
    metric
        .value
        .map(format_compact_number)
        .unwrap_or_else(|| "-".to_string())
}

pub fn metric_detail(metric: &AgentUsageMetricValue, locale: UsageLocale) -> String {
    let cov = metric_coverage_label(metric.coverage, locale).to_string();
    if metric.derived_requests > 0 {
        return locale.tr_fmt(
            "{cov}; known for {known} of {total} requests, including {derived} derived from input + output",
            "{cov}；{total} 个请求中有 {known} 个已知，其中 {derived} 个由输入 + 输出推导",
            "{cov}；{total} 個請求中有 {known} 個已知，其中 {derived} 個由輸入 + 輸出推導",
            &[
                ("cov", cov),
                ("known", metric.known_requests.to_string()),
                ("total", metric.total_requests.to_string()),
                ("derived", metric.derived_requests.to_string()),
            ],
        );
    }
    locale.tr_fmt(
        "{cov}; reported for {known} of {total} requests",
        "{cov}；{total} 个请求中有 {known} 个上报",
        "{cov}；{total} 個請求中有 {known} 個回報",
        &[
            ("cov", cov),
            ("known", metric.known_requests.to_string()),
            ("total", metric.total_requests.to_string()),
        ],
    )
}

pub fn cache_hit_detail(rate: &AgentUsageCacheHitRate, locale: UsageLocale) -> String {
    let cov = metric_coverage_label(rate.coverage, locale).to_string();
    locale.tr_fmt(
        "{cov}; {eligible} of {total} requests eligible; {cached} cached read tokens / {denominator} input + cached read tokens",
        "{cov}；{total} 个请求中有 {eligible} 个可计算；{cached} 缓存读取 Token / {denominator} 输入与缓存读取 Token",
        "{cov}；{total} 個請求中有 {eligible} 個可計算；{cached} 快取讀取 Token / {denominator} 輸入與快取讀取 Token",
        &[
            ("cov", cov),
            ("eligible", rate.eligible_requests.to_string()),
            ("total", rate.total_requests.to_string()),
            ("cached", format_full_number(rate.cached_read_tokens)),
            ("denominator", format_full_number(rate.denominator_tokens)),
        ],
    )
}

pub fn coverage_compact_label(coverage: &AgentUsageCoverageSummary, locale: UsageLocale) -> String {
    if coverage.total_requests > 0 && coverage.complete_requests == coverage.total_requests {
        locale.tr("Complete", "完整", "完整").to_string()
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

pub fn coverage_detail(aggregate: &AgentUsageAggregate, locale: UsageLocale) -> String {
    let c = &aggregate.coverage;
    let reporting = locale.tr_fmt(
        "Reporting: {complete} complete, {partial} partial, {baseline} baseline only, {unreported} unreported, {unsupported} unsupported",
        "上报覆盖：{complete} 完整，{partial} 部分，{baseline} 仅基线，{unreported} 未上报，{unsupported} 不支持",
        "回報覆蓋：{complete} 完整，{partial} 部分，{baseline} 僅基線，{unreported} 未回報，{unsupported} 不支援",
        &[
            ("complete", c.complete_requests.to_string()),
            ("partial", c.partial_requests.to_string()),
            ("baseline", c.baseline_only_requests.to_string()),
            ("unreported", c.unreported_requests.to_string()),
            ("unsupported", c.unsupported_requests.to_string()),
        ],
    );
    format!(
        "{reporting}. {}: {}. {}: {}",
        locale.tr("Thought tokens", "思考 Token", "思考 Token"),
        metric_full_value(&aggregate.thought_tokens, locale),
        locale.tr("Cached write tokens", "缓存写入 Token", "快取寫入 Token"),
        metric_full_value(&aggregate.cached_write_tokens, locale)
    )
}

pub fn format_compact_number(value: u64) -> String {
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

pub fn format_full_number(value: u64) -> String {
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

pub fn format_basis_points(value: Option<u32>) -> String {
    match value {
        Some(value) if value.is_multiple_of(100) => format!("{}%", value / 100),
        Some(value) => format!("{:.1}%", value as f64 / 100.0),
        None => "-".to_string(),
    }
}

pub fn format_timestamp(timestamp_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(timestamp_ms)
        .map(|value| {
            value
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "-".to_string())
}

pub fn full_weekday_label(day_index: usize, locale: UsageLocale) -> &'static str {
    match day_index {
        0 => locale.tr("Mon", "周一", "週一"),
        1 => locale.tr("Tue", "周二", "週二"),
        2 => locale.tr("Wed", "周三", "週三"),
        3 => locale.tr("Thu", "周四", "週四"),
        4 => locale.tr("Fri", "周五", "週五"),
        5 => locale.tr("Sat", "周六", "週六"),
        _ => locale.tr("Sun", "周日", "週日"),
    }
}

pub fn heatmap_weekday_label(row: usize, locale: UsageLocale) -> &'static str {
    match row {
        0 => locale.tr("Mon", "一", "一"),
        2 => locale.tr("Wed", "三", "三"),
        4 => locale.tr("Fri", "五", "五"),
        _ => "",
    }
}

pub fn month_label(month: u32, locale: UsageLocale) -> String {
    const EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const DE: [&str; 12] = [
        "Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez",
    ];
    const FR: [&str; 12] = [
        "Jan", "Fév", "Mar", "Avr", "Mai", "Juin", "Juil", "Aoû", "Sep", "Oct", "Nov", "Déc",
    ];
    const ES: [&str; 12] = [
        "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
    ];
    const PT_BR: [&str; 12] = [
        "Jan", "Fev", "Mar", "Abr", "Mai", "Jun", "Jul", "Ago", "Set", "Out", "Nov", "Dez",
    ];
    const RU: [&str; 12] = [
        "Янв", "Фев", "Мар", "Апр", "Май", "Июн", "Июл", "Авг", "Сен", "Окт", "Ноя", "Дек",
    ];
    let idx = month.saturating_sub(1) as usize;
    match locale {
        UsageLocale::ZhCn | UsageLocale::ZhTw | UsageLocale::Ja => format!("{month}月"),
        UsageLocale::Ko => format!("{month}월"),
        UsageLocale::De => DE.get(idx).copied().unwrap_or_default().to_string(),
        UsageLocale::Fr => FR.get(idx).copied().unwrap_or_default().to_string(),
        UsageLocale::Es => ES.get(idx).copied().unwrap_or_default().to_string(),
        UsageLocale::PtBr => PT_BR.get(idx).copied().unwrap_or_default().to_string(),
        UsageLocale::Ru => RU.get(idx).copied().unwrap_or_default().to_string(),
        UsageLocale::En => EN.get(idx).copied().unwrap_or_default().to_string(),
    }
}

pub fn token_trend_value(requests: u64, value: Option<u64>) -> Option<u64> {
    if requests == 0 { Some(0) } else { value }
}

pub fn trend_value(aggregate: &AgentUsageAggregate, metric: AgentUsageTrendMetric) -> Option<u64> {
    match metric {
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

pub fn usage_heatmap_entries(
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

pub fn heatmap_start_row(entries: &[UsageHeatmapEntry]) -> usize {
    entries
        .first()
        .and_then(|entry| NaiveDate::parse_from_str(&entry.label, "%Y-%m-%d").ok())
        .map(|date| date.weekday().num_days_from_monday() as usize)
        .unwrap_or(0)
}

pub fn heatmap_level(value: Option<u64>, maximum: u64) -> Option<u8> {
    value.map(|value| {
        if value == 0 || maximum == 0 {
            0
        } else {
            ((value as f64 / maximum as f64 * 4.0).ceil() as u8).clamp(1, 4)
        }
    })
}

pub fn heatmap_cell_height(viewport_width: f32, columns: usize) -> f32 {
    let available_matrix_width = (viewport_width - 360.0).max(USAGE_HEATMAP_MIN_WIDTH - 36.0);
    let total_gap = USAGE_HEATMAP_GAP * columns.saturating_sub(1) as f32;
    let width_per_column = (available_matrix_width - total_gap) / columns.max(1) as f32;
    width_per_column
        .clamp(USAGE_HEATMAP_CELL_MIN_HEIGHT, USAGE_HEATMAP_CELL_MAX_HEIGHT)
        .round()
}

pub fn model_metric_value(
    model: &AgentUsageDailyModelUsage,
    metric: UsageModelMetric,
) -> Option<u64> {
    match metric {
        UsageModelMetric::Requests => Some(model.requests),
        UsageModelMetric::TotalTokens => model.total_tokens.value,
    }
}

pub fn model_metric_label(metric: UsageModelMetric, locale: UsageLocale) -> &'static str {
    match metric {
        UsageModelMetric::Requests => locale.tr("Turns", "对话轮次", "對話輪次"),
        UsageModelMetric::TotalTokens => locale.tr("Total tokens", "总 Token", "總 Token"),
    }
}

pub fn usage_model_series_id(model: &AgentUsageDailyModelUsage) -> String {
    model
        .model_id
        .clone()
        .unwrap_or_else(|| USAGE_AGENT_DEFAULT_MODEL_ID.to_string())
}

pub fn recent_model_days(annual: &AgentUsageAnnualProjection) -> &[AgentUsageAnnualDay] {
    let start = annual.days.len().saturating_sub(USAGE_MODEL_WINDOW_DAYS);
    &annual.days[start..]
}

pub fn model_axis_tick_label(index: usize, total: usize, iso_date: &str) -> Option<String> {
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
    Some(text)
}

pub fn ranked_model_identities_for_days(
    days: &[AgentUsageAnnualDay],
    locale: UsageLocale,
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
            label: locale.tr("Other", "其他", "其他").to_string(),
            other: true,
        });
    }
    categories
}

pub fn model_day_value(
    day: &AgentUsageAnnualDay,
    category: &UsageModelIdentity,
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

/// Stacks `series_count` slots per datum. Unknown (`None`) slots contribute zero
/// height so missing values are never fabricated.
pub fn stack_values(buckets: &[Vec<Option<u64>>], series_count: usize) -> Vec<Vec<StackedPoint>> {
    if buckets.is_empty() || series_count == 0 {
        return Vec::new();
    }
    let mut result = vec![Vec::with_capacity(buckets.len()); series_count];
    for bucket in buckets {
        let mut cursor = 0.0_f32;
        for (series_idx, slot) in result.iter_mut().enumerate() {
            let val = bucket
                .get(series_idx)
                .copied()
                .flatten()
                .map(|v| v as f32)
                .unwrap_or(0.0);
            let y0 = cursor;
            let y1 = cursor + val.max(0.0);
            slot.push(StackedPoint { y0, y1 });
            cursor = y1;
        }
    }
    result
}

/// Normalize one day's category values to shares of that day's reported total.
pub fn normalized_shares(values: &[Option<u64>]) -> Vec<f32> {
    let mut shares = vec![0.0; values.len()];
    let total = values
        .iter()
        .flatten()
        .fold(0_u64, |total, value| total.saturating_add(*value));
    if total == 0 {
        return shares;
    }
    let last_reported = values
        .iter()
        .rposition(|value| value.is_some_and(|value| value > 0));
    let mut assigned = 0.0_f32;
    for (index, value) in values.iter().enumerate() {
        let Some(value) = value else {
            continue;
        };
        if *value == 0 {
            continue;
        }
        let share = if Some(index) == last_reported {
            (1.0 - assigned).max(0.0)
        } else {
            *value as f32 / total as f32
        };
        shares[index] = share;
        assigned += share;
    }
    shares
}

/// Round a total up to the next readable Token axis maximum, at least `minimum`.
pub fn nice_axis_upper(value: u64, minimum: u64) -> u64 {
    if value == 0 {
        return minimum;
    }
    let raw_step = value as f64 / 4.0;
    let magnitude = 10_f64.powf(raw_step.log10().floor());
    let normalized = raw_step / magnitude;
    let nice = if normalized <= 1.0 {
        1.0
    } else if normalized <= 2.0 {
        2.0
    } else if normalized <= 2.5 {
        2.5
    } else if normalized <= 5.0 {
        5.0
    } else {
        10.0
    };
    ((nice * magnitude * 4.0).ceil() as u64).max(minimum)
}

pub fn axis_ticks(maximum: u64) -> [u64; 5] {
    let step = maximum / 4;
    [
        maximum,
        step.saturating_mul(3),
        step.saturating_mul(2),
        step,
        0,
    ]
}

pub fn format_token_axis_k(value: u64) -> String {
    fn format_scaled(value: u64, unit: u64, suffix: &str) -> String {
        if value.is_multiple_of(unit) {
            format!("{}{}", value / unit, suffix)
        } else {
            let formatted = format!("{:.2}", value as f64 / unit as f64);
            format!(
                "{}{}",
                formatted.trim_end_matches('0').trim_end_matches('.'),
                suffix
            )
        }
    }
    if value >= 1_000_000_000 {
        format_scaled(value, 1_000_000_000, "B")
    } else if value >= 1_000_000 {
        format_scaled(value, 1_000_000, "M")
    } else {
        format_scaled(value, 1_000, "K")
    }
}

pub fn trend_label_step(bucket_count: usize) -> usize {
    if bucket_count <= TREND_LABEL_LIMIT {
        1
    } else {
        TREND_LABEL_STEP
    }
}

pub fn trend_label_visible(index: usize, bucket_count: usize, step: usize) -> bool {
    bucket_count <= TREND_LABEL_LIMIT
        || index == 0
        || index + 1 == bucket_count
        || index.is_multiple_of(step)
}

pub fn metric_value_text(value: Option<u64>, locale: UsageLocale) -> String {
    value
        .map(format_full_number)
        .unwrap_or_else(|| locale.tr("Unknown", "未知", "未知").to_string())
}

// ---------------------------------------------------------------------------
// Subscription quota helpers
// ---------------------------------------------------------------------------

pub fn quota_is_active(quota: &AgentSubscriptionQuota) -> bool {
    !matches!(
        quota.status,
        AgentQuotaStatus::Unauthenticated | AgentQuotaStatus::Unavailable
    )
}

pub fn quota_sort_rank(status: AgentQuotaStatus) -> u8 {
    match status {
        AgentQuotaStatus::Available => 0,
        AgentQuotaStatus::LocalOnly => 1,
        AgentQuotaStatus::ApiKeyOnly => 2,
        AgentQuotaStatus::Error => 3,
        AgentQuotaStatus::Unauthenticated => 4,
        AgentQuotaStatus::Unavailable => 5,
    }
}

pub fn sorted_visible_quotas(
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

pub fn quota_status_label(status: AgentQuotaStatus, locale: UsageLocale) -> &'static str {
    match status {
        AgentQuotaStatus::Available => locale.tr("Live", "实时额度", "即時額度"),
        AgentQuotaStatus::LocalOnly => locale.tr("Signed in", "已登录", "已登入"),
        AgentQuotaStatus::ApiKeyOnly => locale.tr("API Key", "API Key", "API Key"),
        AgentQuotaStatus::Unauthenticated => locale.tr("Not signed in", "未登录", "未登入"),
        AgentQuotaStatus::Unavailable => locale.tr("Unavailable", "不可用", "不可用"),
        AgentQuotaStatus::Error => locale.tr("Error", "查询失败", "查詢失敗"),
    }
}

pub fn format_balance_amount(amount: f64, currency: &str) -> String {
    match currency.to_ascii_uppercase().as_str() {
        "USD" => format!("${amount:.2}"),
        "CNY" | "RMB" => format!("¥{amount:.2}"),
        "EUR" => format!("€{amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

pub fn format_reset_countdown(
    resets_at_ms: i64,
    now_ms: i64,
    locale: UsageLocale,
) -> Option<String> {
    let now_ms = if now_ms > 0 {
        now_ms
    } else {
        chrono::Utc::now().timestamp_millis()
    };
    let diff_ms = resets_at_ms.saturating_sub(now_ms);
    if diff_ms <= 0 {
        return Some(locale.tr("Resets soon", "即将重置", "即將重置").to_string());
    }
    let total_mins = (diff_ms / 60_000).max(1);
    let days = total_mins / 1440;
    let hours = (total_mins % 1440) / 60;
    let mins = total_mins % 60;

    let span = if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    };

    Some(locale.tr_fmt(
        "Resets in {span}",
        "{span} 后重置",
        "{span} 後重置",
        &[("span", span)],
    ))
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
            cache_hit_rate: AgentUsageCacheHitRate {
                basis_points: Some(2_500),
                cached_read_tokens: requests * 10,
                denominator_tokens: requests * 40,
                eligible_requests: requests,
                total_requests: requests,
                coverage: AgentUsageMetricCoverage::Complete,
            },
            coverage: AgentUsageCoverageSummary {
                complete_requests: requests,
                total_requests: requests,
                ..Default::default()
            },
            last_activity_at_ms: Some(1_700_000_000_000),
        }
    }

    #[test]
    fn usage_range_slider_covers_every_offered_range() {
        for (index, range) in USAGE_RANGES.iter().enumerate() {
            assert_eq!(usage_range_index(*range), index);
            assert!(!usage_range_label(*range, UsageLocale::En).is_empty());
        }
        assert_eq!(USAGE_RANGES.len(), 4);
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

        assert_eq!(usage_filter_trigger_label("Agent", &options, &[]), "Agent");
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
            "Codex"
        );
        assert_eq!(
            usage_filter_trigger_label("Agent", &options, &["gone".to_string()]),
            "Agent (1)"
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
        assert_eq!(metric_full_value(&metric, UsageLocale::En), "12,345,678");
        let detail = metric_detail(&metric, UsageLocale::En);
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
            days: vec![AgentUsageAnnualDay {
                id: "0".to_string(),
                label: "2026-07-31".to_string(),
                start_at_ms: 0,
                end_at_ms: 1,
                requests: 66,
                total_tokens: metric(6_600),
                models,
            }],
        };

        let categories =
            ranked_model_identities_for_days(recent_model_days(&annual), UsageLocale::En);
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
                AgentUsageAnnualDay {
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

        let categories = ranked_model_identities_for_days(recent, UsageLocale::En);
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
        assert_eq!(
            visible_output_tokens_without_thought_double_count(10_000, 0, 0, 3_000, 1_500, None),
            3_000
        );
        // Codex with inclusive input (126,900 incl. 126,321 cached) and inclusive
        // reasoning output (1,000 incl. 400 thought, total 127,900) must avoid
        // double-counting both cached input and thought tokens.
        assert_eq!(
            uncached_input_tokens_without_cache_double_count(
                126_900,
                126_321,
                0,
                1_000,
                Some(127_900),
            ),
            579
        );
        assert_eq!(
            visible_output_tokens_without_thought_double_count(
                126_900,
                126_321,
                0,
                1_000,
                400,
                Some(127_900),
            ),
            600
        );
        assert_eq!(
            visible_output_tokens_without_thought_double_count(
                579,
                126_321,
                0,
                1_000,
                400,
                Some(127_900),
            ),
            600
        );
        // Anthropic exclusive input + exclusive thought remains untouched.
        assert_eq!(
            visible_output_tokens_without_thought_double_count(
                600,
                1_400,
                250,
                90,
                30,
                Some(2_370),
            ),
            90
        );
    }

    #[test]
    fn trend_axis_uses_a_stable_token_scale() {
        assert_eq!(nice_axis_upper(0, 1_000), 1_000);
        assert_eq!(nice_axis_upper(86_700, 1_000), 100_000);
        assert_eq!(axis_ticks(100_000), [100_000, 75_000, 50_000, 25_000, 0]);
        assert_eq!(format_token_axis_k(25_000), "25K");
        assert_eq!(format_token_axis_k(1_500), "1.5K");
        assert_eq!(format_token_axis_k(750), "0.75K");
        assert_eq!(format_token_axis_k(250), "0.25K");
        assert_eq!(format_token_axis_k(2_500_000), "2.5M");
        assert_eq!(format_token_axis_k(120_000_000), "120M");
        assert_eq!(format_token_axis_k(1_250_000_000), "1.25B");
    }

    #[test]
    fn trend_labels_thin_dense_ranges_without_losing_the_ends() {
        assert_eq!(trend_label_step(8), 1);
        assert_eq!(trend_label_step(30), TREND_LABEL_STEP);
        assert!(trend_label_visible(0, 30, TREND_LABEL_STEP));
        assert!(trend_label_visible(29, 30, TREND_LABEL_STEP));
        assert!(trend_label_visible(6, 30, TREND_LABEL_STEP));
        assert!(!trend_label_visible(7, 30, TREND_LABEL_STEP));
        assert!(trend_label_visible(7, 8, 1));
    }

    #[test]
    fn stacked_series_tile_every_bucket_and_keep_unknowns_out_of_the_stack() {
        let buckets = vec![vec![Some(10), Some(5)], vec![None, Some(4)]];
        let stacked = stack_values(&buckets, 2);

        assert_eq!(stacked.len(), 2);
        assert_eq!(stacked[0][0].y0, 0.0);
        assert_eq!(stacked[0][0].y1, 10.0);
        assert_eq!(stacked[1][0].y0, 10.0);
        assert_eq!(stacked[1][0].y1, 15.0);
        assert_eq!(stacked[0][1].y1, 0.0);
        assert_eq!(stacked[1][1].y0, 0.0);
        assert_eq!(stacked[1][1].y1, 4.0);
    }

    #[test]
    fn model_shares_normalize_each_day_and_keep_unknowns_unknown() {
        assert_eq!(normalized_shares(&[Some(3), Some(1)]), [0.75, 0.25]);
        assert_eq!(normalized_shares(&[Some(0), Some(0)]), [0.0, 0.0]);
        assert_eq!(normalized_shares(&[None, Some(0)]), [0.0, 0.0]);
        assert_eq!(normalized_shares(&[None, Some(2), None]), [0.0, 1.0, 0.0]);

        let shares = normalized_shares(&[Some(1), Some(1), Some(1)]);
        assert_eq!(shares.iter().sum::<f32>(), 1.0);
    }

    #[test]
    fn custom_range_calendar_and_label_helpers_handle_boundaries() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        assert_eq!(
            format_custom_range_trigger_label(None, None, today, UsageLocale::ZhCn),
            "自定义"
        );
        assert_eq!(
            format_custom_range_trigger_label(
                Some("2026-12-01"),
                Some("2026-12-16"),
                today,
                UsageLocale::ZhCn
            ),
            "12-01 ~ 12-16"
        );
        assert_eq!(
            format_custom_range_trigger_label(
                Some("2026-12-10"),
                Some("2026-12-10"),
                today,
                UsageLocale::ZhCn
            ),
            "12-10"
        );
        assert_eq!(
            format_custom_range_trigger_label(
                Some("2025-12-20"),
                Some("2026-01-05"),
                today,
                UsageLocale::En
            ),
            "2025-12-20 ~ 2026-01-05"
        );
        assert_eq!(
            previous_month_range(NaiveDate::from_ymd_opt(2026, 1, 15).unwrap()),
            (
                NaiveDate::from_ymd_opt(2025, 12, 1).unwrap(),
                NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(),
            )
        );
        assert_eq!(
            shift_calendar_month(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(), -1),
            NaiveDate::from_ymd_opt(2025, 12, 1).unwrap()
        );
        let cells = calendar_month_cells(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(cells.len(), 42);
        assert_eq!(cells[0].weekday(), chrono::Weekday::Mon);
        assert!(cells.contains(&NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()));
        assert!(cells.contains(&NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()));
    }
}
