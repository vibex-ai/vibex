//! Desktop-only managed Agent update settings, lifecycle items, and snapshots.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::agent_config::AgentId;

/// How often the desktop background monitor checks Vibex-managed Agents for
/// newer releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentUpdateCheckInterval {
    Every6Hours,
    Every12Hours,
    #[default]
    Daily,
    Weekly,
}

impl AgentUpdateCheckInterval {
    pub const ALL: [Self; 4] = [
        Self::Every6Hours,
        Self::Every12Hours,
        Self::Daily,
        Self::Weekly,
    ];

    pub const fn duration_secs(self) -> u64 {
        match self {
            Self::Every6Hours => 6 * 60 * 60,
            Self::Every12Hours => 12 * 60 * 60,
            Self::Daily => 24 * 60 * 60,
            Self::Weekly => 7 * 24 * 60 * 60,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Every6Hours => "every_6_hours",
            Self::Every12Hours => "every_12_hours",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "every_6_hours" => Self::Every6Hours,
            "every_12_hours" => Self::Every12Hours,
            "weekly" => Self::Weekly,
            _ => Self::Daily,
        }
    }
}

/// Whether and which target version Vibex may automatically install when a
/// managed Agent has no active sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAutoUpdateMode {
    /// Notify only; the user triggers updates explicitly.
    #[default]
    Off,
    /// Automatically upgrade idle managed Agents only up to Vibex's verified
    /// compatibility pin.
    VerifiedOnly,
    /// Automatically upgrade idle managed Agents to the latest upstream
    /// release (one-click rollback to the verified pin remains available).
    Latest,
}

impl AgentAutoUpdateMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::VerifiedOnly => "verified_only",
            Self::Latest => "latest",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "verified_only" => Self::VerifiedOnly,
            "latest" => Self::Latest,
            _ => Self::Off,
        }
    }
}

/// Per-Agent override for managed update checks and auto-updates.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPerAgentUpdatePolicy {
    #[serde(default)]
    pub mode_override: Option<AgentAutoUpdateMode>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub ignored_version: Option<String>,
}

/// Desktop settings governing Vibex-managed Agent update checks, prompts,
/// optional OS notifications, and idle-safe automatic updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdateSettings {
    #[serde(default = "default_true")]
    pub auto_check_enabled: bool,
    #[serde(default)]
    pub check_interval: AgentUpdateCheckInterval,
    #[serde(default = "default_true")]
    pub show_update_prompts: bool,
    #[serde(default)]
    pub notify_os_enabled: bool,
    #[serde(default)]
    pub auto_update_mode: AgentAutoUpdateMode,
    #[serde(default)]
    pub agent_overrides: BTreeMap<String, AgentPerAgentUpdatePolicy>,
}

const fn default_true() -> bool {
    true
}

impl Default for AgentUpdateSettings {
    fn default() -> Self {
        Self {
            auto_check_enabled: true,
            check_interval: AgentUpdateCheckInterval::Daily,
            show_update_prompts: true,
            notify_os_enabled: false,
            auto_update_mode: AgentAutoUpdateMode::Off,
            agent_overrides: BTreeMap::new(),
        }
    }
}

impl AgentUpdateSettings {
    pub fn is_pinned(&self, agent_id: &str) -> bool {
        self.agent_overrides
            .get(agent_id)
            .is_some_and(|policy| policy.pinned)
    }

    pub fn effective_mode(&self, agent_id: &str) -> AgentAutoUpdateMode {
        if self.is_pinned(agent_id) {
            return AgentAutoUpdateMode::Off;
        }
        self.agent_overrides
            .get(agent_id)
            .and_then(|policy| policy.mode_override)
            .unwrap_or(self.auto_update_mode)
    }

    pub fn is_version_ignored(&self, agent_id: &str, available_version: &str) -> bool {
        self.agent_overrides
            .get(agent_id)
            .and_then(|policy| policy.ignored_version.as_deref())
            .is_some_and(|ignored| ignored == available_version)
    }

    pub fn ignore_version(&mut self, agent_id: &str, version: String) {
        self.agent_overrides
            .entry(agent_id.to_string())
            .or_default()
            .ignored_version = Some(version);
    }

    pub fn clear_ignored_version(&mut self, agent_id: &str) {
        if let Some(policy) = self.agent_overrides.get_mut(agent_id) {
            policy.ignored_version = None;
            if policy.mode_override.is_none() && !policy.pinned {
                self.agent_overrides.remove(agent_id);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentUpdateCheckReason {
    Startup,
    Scheduled,
    ManualAll,
    ManualSingle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AgentUpdateItemLifecycle {
    UpdateAvailable,
    PendingIdle { active_sessions: u32 },
    Updating,
    Updated { previous_version: String },
    Failed { code: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdateItem {
    pub agent_id: AgentId,
    pub label: String,
    pub installed_version: String,
    pub available_version: String,
    pub verified_version: Option<String>,
    pub is_verified_target: bool,
    #[serde(default)]
    pub supports_rollback: bool,
    pub requires_node_24: bool,
    pub lifecycle: AgentUpdateItemLifecycle,
}

impl AgentUpdateItem {
    pub fn can_rollback(&self) -> bool {
        self.supports_rollback
            && self
                .verified_version
                .as_deref()
                .is_some_and(|verified| verified != self.installed_version)
    }

    pub fn is_actionable(&self) -> bool {
        !matches!(self.lifecycle, AgentUpdateItemLifecycle::Updated { .. })
    }
}

/// Deduplicated notification batch produced after a check or update cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdateBatchNotice {
    pub notice_seq: u64,
    pub from_manual_check: bool,
    pub newly_available: Vec<AgentUpdateItem>,
    pub auto_updated: Vec<AgentUpdateItem>,
    pub failed: Vec<AgentUpdateItem>,
}

/// Authoritative snapshot of Vibex-managed Agent updates observed by Desktop.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdateSummarySnapshot {
    pub seq: u64,
    pub checking: bool,
    pub last_checked_at_ms: Option<i64>,
    pub managed_installed_count: u32,
    pub items: Vec<AgentUpdateItem>,
    pub last_notice: Option<AgentUpdateBatchNotice>,
}

impl AgentUpdateSummarySnapshot {
    pub fn actionable_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.is_actionable())
            .count()
    }

    pub fn available_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item.lifecycle, AgentUpdateItemLifecycle::UpdateAvailable))
            .count()
    }

    pub fn should_show_entry(&self) -> bool {
        !self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_desktop_notify_only_policy() {
        let settings = AgentUpdateSettings::default();
        assert!(settings.auto_check_enabled);
        assert_eq!(settings.check_interval, AgentUpdateCheckInterval::Daily);
        assert!(settings.show_update_prompts);
        assert!(!settings.notify_os_enabled);
        assert_eq!(settings.auto_update_mode, AgentAutoUpdateMode::Off);
        assert!(settings.agent_overrides.is_empty());

        let decoded: AgentUpdateSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(decoded, settings);
    }

    #[test]
    fn per_agent_overrides_and_ignored_versions_resolve_cleanly() {
        let mut settings = AgentUpdateSettings {
            auto_update_mode: AgentAutoUpdateMode::VerifiedOnly,
            ..Default::default()
        };
        assert_eq!(
            settings.effective_mode("codex"),
            AgentAutoUpdateMode::VerifiedOnly
        );

        settings.agent_overrides.insert(
            "codex".to_string(),
            AgentPerAgentUpdatePolicy {
                mode_override: Some(AgentAutoUpdateMode::Latest),
                pinned: false,
                ignored_version: None,
            },
        );
        assert_eq!(
            settings.effective_mode("codex"),
            AgentAutoUpdateMode::Latest
        );

        settings.agent_overrides.get_mut("codex").unwrap().pinned = true;
        assert!(settings.is_pinned("codex"));
        assert_eq!(settings.effective_mode("codex"), AgentAutoUpdateMode::Off);

        settings.ignore_version("claude", "0.118.1".to_string());
        assert!(settings.is_version_ignored("claude", "0.118.1"));
        assert!(!settings.is_version_ignored("claude", "0.119.0"));

        settings.clear_ignored_version("claude");
        assert!(!settings.is_version_ignored("claude", "0.118.1"));
        assert!(!settings.agent_overrides.contains_key("claude"));
    }
}
