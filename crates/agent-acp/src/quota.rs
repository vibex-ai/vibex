//! ACP v1 account quota telemetry mapping (`quota/status` and
//! `quota/status_update`).
//!
//! Converts the typed `agent-client-protocol-schema` quota pools and meters
//! into Vibex's provider-neutral [`AgentSubscriptionQuota`] snapshot without
//! fabricating missing provider metrics or accepting unsafe URLs.

use agent_client_protocol_schema::v1::{QuotaMeter, QuotaMeterStatus, QuotaPool, QuotaPoolState};
use chrono::DateTime;
use url::Url;
use vibex_core::{
    AgentId, AgentQuotaBalance, AgentQuotaDetailItem, AgentQuotaStatus, AgentQuotaWindow,
    AgentQuotaWindowKind, AgentSubscriptionQuota, builtin_agent_definitions, unix_timestamp_ms,
};

const MAX_QUOTA_POOLS: usize = 32;
const MAX_QUOTA_METERS_PER_POOL: usize = 32;
const MAX_QUOTA_TEXT_LEN: usize = 256;
const MAX_QUOTA_URL_LEN: usize = 2048;

pub(crate) fn convert_acp_quota_pools(
    agent_id: &AgentId,
    pools: &[QuotaPool],
    source: &str,
) -> AgentSubscriptionQuota {
    let mut windows = Vec::new();
    let mut balances = Vec::new();
    let mut details = Vec::new();
    let mut notes = Vec::new();
    let pool_count = pools.len().min(MAX_QUOTA_POOLS);
    let multi_pool = pool_count > 1;

    for pool in pools.iter().take(MAX_QUOTA_POOLS) {
        let pool_id = bounded_quota_text(pool.pool_id.0.as_ref());
        let pool_label = pool
            .label
            .as_deref()
            .map(bounded_quota_text)
            .filter(|value| !value.is_empty());

        if let Some(description) = pool
            .description
            .as_deref()
            .map(bounded_quota_text)
            .filter(|value| !value.is_empty())
        {
            if let Some(label) = pool_label.as_deref() {
                details.push(AgentQuotaDetailItem {
                    label: label.to_string(),
                    value: description.clone(),
                });
            } else {
                notes.push(description);
            }
        }

        if let Some(state) = pool.state.as_ref() {
            match state {
                QuotaPoolState::Exhausted => {
                    let subject = pool_label.as_deref().unwrap_or("Quota pool");
                    notes.push(format!("{subject} is exhausted"));
                }
                QuotaPoolState::Unavailable => {
                    let subject = pool_label.as_deref().unwrap_or("Quota pool");
                    notes.push(format!("{subject} is currently unavailable"));
                }
                QuotaPoolState::Available | QuotaPoolState::Other(_) => {}
                _ => {}
            }
        }

        if let Some(url) = pool.url.as_deref().and_then(validate_quota_url) {
            let label = pool_label
                .as_deref()
                .map(|label| format!("{label} URL"))
                .unwrap_or_else(|| "Usage URL".to_string());
            details.push(AgentQuotaDetailItem { label, value: url });
        }

        for meter in pool.meters.iter().take(MAX_QUOTA_METERS_PER_POOL) {
            if is_pure_balance_meter(meter) {
                if let Some(balance) = convert_balance_meter(pool_label.as_deref(), meter) {
                    balances.push(balance);
                }
                continue;
            }
            if let Some(window) =
                convert_window_meter(&pool_id, pool_label.as_deref(), multi_pool, pool, meter)
            {
                windows.push(window);
            }
        }
    }

    let status = if !windows.is_empty() || !balances.is_empty() {
        AgentQuotaStatus::Available
    } else {
        AgentQuotaStatus::Unavailable
    };
    let note = (!notes.is_empty()).then(|| bounded_quota_text(&notes.join("; ")));

    AgentSubscriptionQuota {
        agent_id: agent_id.clone(),
        agent_label: agent_display_label(agent_id),
        status,
        source: source.to_string(),
        account_label: None,
        plan_label: None,
        auth_mode: None,
        windows,
        balances,
        details,
        note,
        fetched_at_ms: unix_timestamp_ms(),
    }
}

fn is_pure_balance_meter(meter: &QuotaMeter) -> bool {
    let has_window_or_percent = meter.used_percent.is_some()
        || meter.window.is_some()
        || meter.resets_at.is_some()
        || meter.limit.is_some();
    let has_balance_amount =
        finite_non_negative(meter.remaining).is_some() || finite_non_negative(meter.used).is_some();
    let has_currency_unit = meter
        .unit
        .as_deref()
        .map(str::trim)
        .is_some_and(is_currency_or_credit_unit);
    !has_window_or_percent && has_balance_amount && has_currency_unit
}

fn is_currency_or_credit_unit(unit: &str) -> bool {
    (unit.len() == 3 && unit.bytes().all(|byte| byte.is_ascii_uppercase()))
        || unit.eq_ignore_ascii_case("credits")
        || unit.eq_ignore_ascii_case("credit")
}

fn convert_balance_meter(
    pool_label: Option<&str>,
    meter: &QuotaMeter,
) -> Option<AgentQuotaBalance> {
    let total = finite_non_negative(meter.remaining).or_else(|| finite_non_negative(meter.used))?;
    let currency = meter
        .unit
        .as_deref()
        .map(bounded_quota_text)
        .filter(|value| !value.is_empty())?;
    let label = meter
        .label
        .as_deref()
        .map(bounded_quota_text)
        .filter(|value| !value.is_empty())
        .or_else(|| pool_label.map(ToString::to_string))
        .unwrap_or_else(|| bounded_quota_text(meter.meter_id.0.as_ref()));
    Some(AgentQuotaBalance {
        label,
        currency,
        total,
        granted: None,
        topped_up: None,
        used: finite_non_negative(meter.used),
        limit: finite_non_negative(meter.limit),
    })
}

fn convert_window_meter(
    pool_id: &str,
    pool_label: Option<&str>,
    multi_pool: bool,
    pool: &QuotaPool,
    meter: &QuotaMeter,
) -> Option<AgentQuotaWindow> {
    let meter_id = bounded_quota_text(meter.meter_id.0.as_ref());
    let id = if pool_id.is_empty() {
        meter_id.clone()
    } else if meter_id.is_empty() {
        pool_id.to_string()
    } else {
        bounded_quota_text(&format!("{pool_id}:{meter_id}"))
    };
    if id.is_empty() {
        return None;
    }

    let meter_label = meter
        .label
        .as_deref()
        .map(bounded_quota_text)
        .filter(|value| !value.is_empty());
    let label = match (multi_pool, pool_label, meter_label) {
        (true, Some(pool_label), Some(meter_label))
            if !meter_label
                .to_ascii_lowercase()
                .contains(&pool_label.to_ascii_lowercase()) =>
        {
            bounded_quota_text(&format!("{pool_label} · {meter_label}"))
        }
        (_, _, Some(meter_label)) => meter_label,
        (_, Some(pool_label), None) => pool_label.to_string(),
        (_, None, None) => id.clone(),
    };

    let used_amount = finite_non_negative(meter.used);
    let limit_amount = finite_non_negative(meter.limit);
    let remaining_amount = finite_non_negative(meter.remaining);
    let raw_used_percent = meter
        .used_percent
        .filter(|value| value.is_finite() && *value >= 0.0)
        .or_else(|| match (used_amount, limit_amount) {
            (Some(used), Some(limit)) if limit > 0.0 => Some((used / limit) * 100.0),
            _ => None,
        })
        .or_else(|| match (remaining_amount, limit_amount) {
            (Some(remaining), Some(limit)) if limit > 0.0 => {
                Some(((limit - remaining).max(0.0) / limit) * 100.0)
            }
            _ => None,
        })
        .or_else(|| {
            (matches!(meter.status, Some(QuotaMeterStatus::Exceeded))
                || matches!(pool.state, Some(QuotaPoolState::Exhausted)))
            .then_some(100.0)
        });

    let used_percent = raw_used_percent.map(AgentQuotaWindow::clamp_percent);
    let remaining_percent = used_percent.map(|used| AgentQuotaWindow::clamp_percent(100.0 - used));
    let unit = meter
        .unit
        .as_deref()
        .map(bounded_quota_text)
        .filter(|value| !value.is_empty())
        .or_else(|| used_percent.map(|_| "%".to_string()));
    let window_seconds = meter
        .window
        .as_deref()
        .and_then(parse_iso8601_duration_seconds);
    let resets_at_ms = meter.resets_at.as_deref().and_then(parse_rfc3339_ms);

    let has_any_metric = used_percent.is_some()
        || used_amount.is_some()
        || limit_amount.is_some()
        || remaining_amount.is_some()
        || window_seconds.is_some()
        || resets_at_ms.is_some();
    if !has_any_metric {
        return None;
    }

    let detail = match meter.status.as_ref() {
        Some(QuotaMeterStatus::Exceeded) => Some("Limit reached".to_string()),
        Some(QuotaMeterStatus::Warning) => Some("Approaching limit".to_string()),
        _ => None,
    };

    let kind = infer_window_kind(pool_id, &meter_id, &label, unit.as_deref(), window_seconds);

    Some(AgentQuotaWindow {
        id,
        label,
        kind,
        used_percent,
        remaining_percent,
        used_amount,
        limit_amount,
        remaining_amount,
        unit,
        unlimited: false,
        window_seconds,
        resets_at_ms,
        detail,
    })
}

fn infer_window_kind(
    pool_id: &str,
    meter_id: &str,
    label: &str,
    unit: Option<&str>,
    window_seconds: Option<u64>,
) -> AgentQuotaWindowKind {
    let combined = format!("{pool_id} {meter_id} {label}").to_ascii_lowercase();
    if unit.is_some_and(|unit| unit.eq_ignore_ascii_case("requests")) {
        return AgentQuotaWindowKind::RequestQuota;
    }
    if combined.contains("model") || combined.contains("opus") || combined.contains("sonnet") {
        return AgentQuotaWindowKind::ModelQuota;
    }
    if let Some(seconds) = window_seconds {
        if seconds >= 6 * 86_400 {
            return AgentQuotaWindowKind::BillingCycle;
        }
        return AgentQuotaWindowKind::RollingWindow;
    }
    if combined.contains("month") || combined.contains("week") || combined.contains("billing") {
        return AgentQuotaWindowKind::BillingCycle;
    }
    if combined.contains("hour") || combined.contains("rolling") || combined.contains("window") {
        return AgentQuotaWindowKind::RollingWindow;
    }
    AgentQuotaWindowKind::RateLimit
}

/// Parses an ISO 8601 duration string such as `PT5H`, `P7D`, `P1M`, or
/// `P1DT12H30M` into approximate seconds for display/window classification.
pub(crate) fn parse_iso8601_duration_seconds(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix('P')?;
    if rest.is_empty() {
        return None;
    }
    let mut in_time = false;
    let mut number_buf = String::new();
    let mut total_seconds: u64 = 0;
    let mut saw_unit = false;

    for ch in rest.chars() {
        if ch == 'T' {
            if in_time || !number_buf.is_empty() {
                return None;
            }
            in_time = true;
            continue;
        }
        if ch.is_ascii_digit() {
            number_buf.push(ch);
            continue;
        }
        if number_buf.is_empty() {
            return None;
        }
        let value = number_buf.parse::<u64>().ok()?;
        number_buf.clear();
        let multiplier = match (in_time, ch) {
            (false, 'Y') => 365 * 86_400,
            (false, 'M') => 30 * 86_400,
            (false, 'W') => 7 * 86_400,
            (false, 'D') => 86_400,
            (true, 'H') => 3_600,
            (true, 'M') => 60,
            (true, 'S') => 1,
            _ => return None,
        };
        total_seconds = total_seconds.checked_add(value.checked_mul(multiplier)?)?;
        saw_unit = true;
    }

    if !number_buf.is_empty() || !saw_unit || total_seconds == 0 {
        return None;
    }
    Some(total_seconds)
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn finite_non_negative(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value >= 0.0)
}

fn validate_quota_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_QUOTA_URL_LEN
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(parsed.to_string())
}

fn bounded_quota_text(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_QUOTA_TEXT_LEN)
        .collect()
}

fn agent_display_label(agent_id: &AgentId) -> String {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.id == *agent_id)
        .map(|definition| definition.label)
        .unwrap_or_else(|| agent_id.as_str().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol_schema::v1::{
        QuotaMeter, QuotaMeterStatus, QuotaPool, QuotaPoolState,
    };

    #[test]
    fn parses_iso8601_durations_for_common_quota_windows() {
        assert_eq!(parse_iso8601_duration_seconds("PT5H"), Some(5 * 3_600));
        assert_eq!(parse_iso8601_duration_seconds("P7D"), Some(7 * 86_400));
        assert_eq!(parse_iso8601_duration_seconds("P1W"), Some(7 * 86_400));
        assert_eq!(parse_iso8601_duration_seconds("P1M"), Some(30 * 86_400));
        assert_eq!(
            parse_iso8601_duration_seconds("P1DT12H30M"),
            Some(86_400 + 12 * 3_600 + 30 * 60)
        );
        assert_eq!(parse_iso8601_duration_seconds("PT0S"), None);
        assert_eq!(parse_iso8601_duration_seconds("invalid"), None);
    }

    #[test]
    fn converts_windowed_and_balance_quota_pools_faithfully() {
        let agent_id = AgentId::parse("claude").unwrap();
        let plan_pool = QuotaPool::new(
            "plan",
            vec![
                QuotaMeter::new("five_hour")
                    .label("5-hour limit")
                    .used_percent(62.5)
                    .window("PT5H")
                    .resets_at("2026-12-21T20:00:00Z")
                    .status(QuotaMeterStatus::Ok),
                QuotaMeter::new("weekly")
                    .label("Weekly limit")
                    .used_percent(94.0)
                    .window("P7D")
                    .status(QuotaMeterStatus::Warning),
            ],
        )
        .label("Plan usage")
        .state(QuotaPoolState::Available)
        .url("https://claude.ai/settings/usage");
        let extra_pool = QuotaPool::new(
            "extra",
            vec![
                QuotaMeter::new("balance")
                    .label("Extra credits")
                    .remaining(12.5)
                    .unit("USD"),
            ],
        )
        .label("Extra usage")
        .url("javascript:alert(1)");

        let snapshot = convert_acp_quota_pools(
            &agent_id,
            &[plan_pool, extra_pool],
            "acp_quota_status_update",
        );

        assert_eq!(snapshot.status, AgentQuotaStatus::Available);
        assert_eq!(snapshot.source, "acp_quota_status_update");
        assert_eq!(snapshot.windows.len(), 2);
        assert_eq!(snapshot.windows[0].id, "plan:five_hour");
        assert_eq!(
            snapshot.windows[0].kind,
            AgentQuotaWindowKind::RollingWindow
        );
        assert_eq!(snapshot.windows[0].used_percent, Some(62.5));
        assert_eq!(snapshot.windows[0].remaining_percent, Some(37.5));
        assert_eq!(snapshot.windows[0].window_seconds, Some(18_000));
        assert!(snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(snapshot.windows[1].kind, AgentQuotaWindowKind::BillingCycle);
        assert_eq!(
            snapshot.windows[1].detail.as_deref(),
            Some("Approaching limit")
        );
        assert_eq!(snapshot.balances.len(), 1);
        assert_eq!(snapshot.balances[0].currency, "USD");
        assert_eq!(snapshot.balances[0].total, 12.5);
        assert_eq!(snapshot.details.len(), 1);
        assert_eq!(
            snapshot.details[0].value,
            "https://claude.ai/settings/usage"
        );
    }

    #[test]
    fn empty_pools_map_to_unavailable_without_fabricating_metrics() {
        let agent_id = AgentId::parse("codex").unwrap();
        let snapshot = convert_acp_quota_pools(&agent_id, &[], "acp_quota_status");
        assert_eq!(snapshot.status, AgentQuotaStatus::Unavailable);
        assert!(snapshot.windows.is_empty());
        assert!(snapshot.balances.is_empty());
    }

    #[test]
    fn derives_percentage_from_used_and_limit_and_handles_exhausted_state() {
        let agent_id = AgentId::parse("cursor").unwrap();
        let pool = QuotaPool::new(
            "requests",
            vec![
                QuotaMeter::new("fast")
                    .label("Fast requests")
                    .used(250.0)
                    .limit(500.0)
                    .unit("requests"),
                QuotaMeter::new("burst")
                    .label("Burst window")
                    .status(QuotaMeterStatus::Exceeded),
            ],
        )
        .state(QuotaPoolState::Exhausted);

        let snapshot = convert_acp_quota_pools(&agent_id, &[pool], "acp_quota_status_update");
        assert_eq!(snapshot.status, AgentQuotaStatus::Available);
        assert_eq!(snapshot.windows[0].kind, AgentQuotaWindowKind::RequestQuota);
        assert_eq!(snapshot.windows[0].used_percent, Some(50.0));
        assert_eq!(snapshot.windows[1].used_percent, Some(100.0));
        assert_eq!(snapshot.windows[1].remaining_percent, Some(0.0));
        assert!(
            snapshot
                .note
                .as_deref()
                .is_some_and(|note| note.contains("exhausted"))
        );
    }
}
