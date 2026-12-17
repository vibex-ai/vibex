//! Native subscription account and quota contracts for supported Agents.
//!
//! Each supported Agent CLI exposes a different subset of account identity,
//! rolling rate-limit windows, billing-cycle entitlements, model quotas, or
//! credit balances. These contracts represent whatever each Agent natively
//! provides without fabricating missing values or exposing secret credentials.

use serde::{Deserialize, Serialize};

use crate::AgentId;

/// Collection outcome for an Agent's native subscription account and quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentQuotaStatus {
    /// Live quota, rate-limit, or balance telemetry was collected.
    Available,
    /// Native account or plan metadata was found locally, without live quota metrics.
    LocalOnly,
    /// Native configuration uses a direct API key rather than a subscription account.
    ApiKeyOnly,
    /// No native account credentials were detected on this machine.
    Unauthenticated,
    /// Native CLI or quota endpoint is unavailable or unsupported.
    Unavailable,
    /// Probing native quota telemetry failed.
    Error,
}

impl AgentQuotaStatus {
    pub fn has_account_presence(self) -> bool {
        matches!(self, Self::Available | Self::LocalOnly | Self::ApiKeyOnly)
    }
}

/// Semantic category for a single Agent quota or rate-limit window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentQuotaWindowKind {
    RollingWindow,
    BillingCycle,
    ModelQuota,
    RequestQuota,
    RateLimit,
}

/// One quota, rate-limit, or allowance bucket reported by an Agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuotaWindow {
    pub id: String,
    pub label: String,
    pub kind: AgentQuotaWindowKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default)]
    pub unlimited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AgentQuotaWindow {
    pub fn clamp_percent(value: f64) -> f64 {
        if !value.is_finite() {
            0.0
        } else {
            value.clamp(0.0, 100.0)
        }
    }

    pub fn from_used_percent(
        id: impl Into<String>,
        label: impl Into<String>,
        kind: AgentQuotaWindowKind,
        used_percent: f64,
    ) -> Self {
        let used = Self::clamp_percent(used_percent);
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            used_percent: Some(used),
            remaining_percent: Some(Self::clamp_percent(100.0 - used)),
            used_amount: None,
            limit_amount: None,
            remaining_amount: None,
            unit: Some("%".to_string()),
            unlimited: false,
            window_seconds: None,
            resets_at_ms: None,
            detail: None,
        }
    }

    pub fn from_remaining_percent(
        id: impl Into<String>,
        label: impl Into<String>,
        kind: AgentQuotaWindowKind,
        remaining_percent: f64,
    ) -> Self {
        let remaining = Self::clamp_percent(remaining_percent);
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            used_percent: Some(Self::clamp_percent(100.0 - remaining)),
            remaining_percent: Some(remaining),
            used_amount: None,
            limit_amount: None,
            remaining_amount: None,
            unit: Some("%".to_string()),
            unlimited: false,
            window_seconds: None,
            resets_at_ms: None,
            detail: None,
        }
    }

    pub fn effective_remaining_percent(&self) -> Option<f64> {
        if self.unlimited {
            return Some(100.0);
        }
        if let Some(remaining) = self.remaining_percent {
            return Some(Self::clamp_percent(remaining));
        }
        if let Some(used) = self.used_percent {
            return Some(Self::clamp_percent(100.0 - used));
        }
        if let (Some(remaining), Some(limit)) = (self.remaining_amount, self.limit_amount)
            && limit > 0.0
        {
            return Some(Self::clamp_percent((remaining / limit) * 100.0));
        }
        if let (Some(used), Some(limit)) = (self.used_amount, self.limit_amount)
            && limit > 0.0
        {
            return Some(Self::clamp_percent((1.0 - used / limit) * 100.0));
        }
        None
    }

    pub fn effective_used_percent(&self) -> Option<f64> {
        if self.unlimited {
            return Some(0.0);
        }
        if let Some(used) = self.used_percent {
            return Some(Self::clamp_percent(used));
        }
        if let Some(remaining) = self.remaining_percent {
            return Some(Self::clamp_percent(100.0 - remaining));
        }
        if let (Some(used), Some(limit)) = (self.used_amount, self.limit_amount)
            && limit > 0.0
        {
            return Some(Self::clamp_percent((used / limit) * 100.0));
        }
        if let (Some(remaining), Some(limit)) = (self.remaining_amount, self.limit_amount)
            && limit > 0.0
        {
            return Some(Self::clamp_percent((1.0 - remaining / limit) * 100.0));
        }
        None
    }
}

/// Account credit balance or spend cap reported natively by an Agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuotaBalance {
    pub label: String,
    pub currency: String,
    pub total: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topped_up: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
}

/// Supplementary non-secret metadata entry reported by an Agent collector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuotaDetailItem {
    pub label: String,
    pub value: String,
}

/// Snapshot of one Agent's native logged-in account and subscription quota.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSubscriptionQuota {
    pub agent_id: AgentId,
    pub agent_label: String,
    pub status: AgentQuotaStatus,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<String>,
    #[serde(default)]
    pub windows: Vec<AgentQuotaWindow>,
    #[serde(default)]
    pub balances: Vec<AgentQuotaBalance>,
    #[serde(default)]
    pub details: Vec<AgentQuotaDetailItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub fetched_at_ms: i64,
}

impl AgentSubscriptionQuota {
    pub fn primary_window(&self) -> Option<&AgentQuotaWindow> {
        self.windows.first()
    }

    pub fn lowest_remaining_percent(&self) -> Option<f64> {
        self.windows
            .iter()
            .filter(|window| !window.unlimited)
            .filter_map(AgentQuotaWindow::effective_remaining_percent)
            .min_by(|left, right| left.total_cmp(right))
    }

    /// Returns the most constrained non-unlimited quota window, falling back to
    /// [`Self::primary_window`] when no percentage window is available.
    pub fn tightest_window(&self) -> Option<&AgentQuotaWindow> {
        self.windows
            .iter()
            .filter(|window| !window.unlimited)
            .filter_map(|window| {
                window
                    .effective_remaining_percent()
                    .map(|remaining| (window, remaining))
            })
            .min_by(|(_, left), (_, right)| left.total_cmp(right))
            .map(|(window, _)| window)
            .or_else(|| self.primary_window())
    }
}

/// Lifecycle transition reported for an Agent's subscription quota window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentQuotaLimitNoticeKind {
    /// Usage crossed 90% of the window allowance.
    Warning90,
    /// Usage reached 100% and requests may be blocked until reset.
    Exhausted,
    /// A previously warned or exhausted window reset and quota is available again.
    Recovered,
}

/// Deduplicated quota-threshold notice pushed from the authoritative runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuotaLimitNotice {
    pub agent_id: AgentId,
    pub agent_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    pub window_id: String,
    pub window_label: String,
    pub kind: AgentQuotaLimitNoticeKind,
    /// Rounded used percentage (`0..=100`).
    pub used_percent: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
    pub observed_at_ms: i64,
}

/// Snapshot of subscription quotas across all supported user-visible Agents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSubscriptionQuotaList {
    pub items: Vec<AgentSubscriptionQuota>,
    pub fetched_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_window_derives_consistent_used_and_remaining_percents() {
        let from_used = AgentQuotaWindow::from_used_percent(
            "five_hour",
            "5h window",
            AgentQuotaWindowKind::RollingWindow,
            32.5,
        );
        assert_eq!(from_used.effective_used_percent(), Some(32.5));
        assert_eq!(from_used.effective_remaining_percent(), Some(67.5));

        let from_remaining = AgentQuotaWindow::from_remaining_percent(
            "model",
            "Model quota",
            AgentQuotaWindowKind::ModelQuota,
            120.0,
        );
        assert_eq!(from_remaining.effective_remaining_percent(), Some(100.0));
        assert_eq!(from_remaining.effective_used_percent(), Some(0.0));

        let amount_based = AgentQuotaWindow {
            id: "premium".to_string(),
            label: "Premium requests".to_string(),
            kind: AgentQuotaWindowKind::BillingCycle,
            used_percent: None,
            remaining_percent: None,
            used_amount: Some(75.0),
            limit_amount: Some(300.0),
            remaining_amount: Some(225.0),
            unit: Some("requests".to_string()),
            unlimited: false,
            window_seconds: None,
            resets_at_ms: None,
            detail: None,
        };
        assert_eq!(amount_based.effective_used_percent(), Some(25.0));
        assert_eq!(amount_based.effective_remaining_percent(), Some(75.0));
    }

    #[test]
    fn subscription_quota_roundtrips_json() {
        let snapshot = AgentSubscriptionQuota {
            agent_id: AgentId::parse("claude").unwrap(),
            agent_label: "Claude Code".to_string(),
            status: AgentQuotaStatus::Available,
            source: "oauth_api".to_string(),
            account_label: Some("dev@example.com".to_string()),
            plan_label: Some("Max".to_string()),
            auth_mode: Some("OAuth".to_string()),
            windows: vec![AgentQuotaWindow::from_used_percent(
                "five_hour",
                "5h window",
                AgentQuotaWindowKind::RollingWindow,
                18.0,
            )],
            balances: Vec::new(),
            details: vec![AgentQuotaDetailItem {
                label: "Tier".to_string(),
                value: "default_claude_max_5x".to_string(),
            }],
            note: None,
            fetched_at_ms: 1_700_000_000_000,
        };
        let encoded = serde_json::to_string(&snapshot).unwrap();
        let decoded: AgentSubscriptionQuota = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, snapshot);
        assert_eq!(decoded.lowest_remaining_percent(), Some(82.0));
    }
}
