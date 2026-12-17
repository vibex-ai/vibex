//! Platform-neutral Agent readiness projections, quota notice formatting, and
//! zero-Agent starter onboarding offers shared across Desktop, TUI, and Mobile.

use crate::locale::Locale;
use vibex_core::{
    AgentAccountKind, AgentAuthContext, AgentAuthContextStatus, AgentId, AgentQuotaLimitNotice,
    AgentQuotaLimitNoticeKind, AgentQuotaStatus, AgentSnapshotEntry, AgentSubscriptionQuota,
    ResolvedAgentProgramOrigin,
};

/// High-level runtime origin badge for an Agent installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOriginBadge {
    UserCli,
    UserCliWithManagedAdapter,
    ManagedCopy,
    Custom,
    Unavailable,
}

impl AgentOriginBadge {
    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::UserCli => locale.text("Local CLI", "本机 CLI", "本機 CLI"),
            Self::UserCliWithManagedAdapter => {
                locale.text("Local + Bridge", "本机 + 桥接", "本機 + 橋接")
            }
            Self::ManagedCopy => locale.text("Vibex Managed", "Vibex 托管", "Vibex 託管"),
            Self::Custom => locale.text("Custom", "自定义", "自訂"),
            Self::Unavailable => locale.text("Not Installed", "未安装", "未安裝"),
        }
    }
}

/// Semantic severity tone for an Agent's tightest quota window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentQuotaTone {
    Unknown,
    Healthy,
    Warning,
    Critical,
}

/// Cross-surface readiness summary projected from Agent catalog, Tier-0/1
/// authentication state, and live subscription quota snapshots.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentReadinessSummary {
    pub agent_id: AgentId,
    pub origin_badge: AgentOriginBadge,
    pub account_kind: Option<AgentAccountKind>,
    pub plan_capsule: Option<String>,
    pub account_label: Option<String>,
    pub tightest_window_label: Option<String>,
    pub tightest_remaining_percent: Option<f64>,
    pub tightest_resets_at_ms: Option<i64>,
    pub quota_tone: AgentQuotaTone,
    pub needs_sign_in: bool,
    pub is_ready: bool,
    /// Non-intrusive terminal upgrade command hint for a user-managed CLI
    /// (e.g. `brew upgrade claude-code` or `npm i -g @openai/codex@latest`).
    /// Vibex never mutates user package managers automatically.
    pub upgrade_command: Option<String>,
}

impl AgentReadinessSummary {
    /// Returns a compact localized text pill for remaining quota (e.g. `72% left`).
    pub fn remaining_label(&self, locale: Locale) -> Option<String> {
        let remaining = self.tightest_remaining_percent?;
        let pct = remaining.round().clamp(0.0, 100.0) as u8;
        if pct == 0 {
            return Some(
                locale
                    .text("Quota exhausted", "额度已耗尽", "額度已耗盡")
                    .to_string(),
            );
        }
        Some(locale.text_filled(
            "{pct}% left",
            "剩余 {pct}%",
            "剩餘 {pct}%",
            &[("pct", pct.to_string())],
        ))
    }

    /// Formats a compact relative reset hint from `now_ms`, if a reset timestamp is known.
    pub fn reset_hint(&self, now_ms: i64, locale: Locale) -> Option<String> {
        let resets_at_ms = self.tightest_resets_at_ms?;
        let remaining_ms = resets_at_ms.saturating_sub(now_ms);
        if remaining_ms <= 0 {
            return Some(
                locale
                    .text("Resets soon", "即将重置", "即將重置")
                    .to_string(),
            );
        }
        let total_minutes = (remaining_ms / 60_000).max(1);
        let duration = if total_minutes >= 24 * 60 {
            let days = total_minutes / (24 * 60);
            let hours = (total_minutes % (24 * 60)) / 60;
            if hours > 0 {
                format!("{days}d {hours}h")
            } else {
                format!("{days}d")
            }
        } else if total_minutes >= 60 {
            let hours = total_minutes / 60;
            let mins = total_minutes % 60;
            if mins > 0 {
                format!("{hours}h {mins}m")
            } else {
                format!("{hours}h")
            }
        } else {
            format!("{total_minutes}m")
        };
        Some(locale.text_filled(
            "Resets in {duration}",
            "{duration} 后重置",
            "{duration} 後重置",
            &[("duration", duration)],
        ))
    }
}

/// Projects an [`AgentReadinessSummary`] without requiring any platform-specific UI types.
pub fn project_agent_readiness_summary(
    agent: &AgentSnapshotEntry,
    auth_context: Option<&AgentAuthContext>,
    quota: Option<&AgentSubscriptionQuota>,
) -> AgentReadinessSummary {
    let origin_badge = match &agent.resolved_origin {
        Some(ResolvedAgentProgramOrigin::UserCli { .. }) => AgentOriginBadge::UserCli,
        Some(ResolvedAgentProgramOrigin::UserCliWithManagedAdapter { .. }) => {
            AgentOriginBadge::UserCliWithManagedAdapter
        }
        Some(ResolvedAgentProgramOrigin::ManagedCopy { .. }) => AgentOriginBadge::ManagedCopy,
        Some(ResolvedAgentProgramOrigin::Custom { .. }) => AgentOriginBadge::Custom,
        Some(ResolvedAgentProgramOrigin::Unavailable { .. }) => AgentOriginBadge::Unavailable,
        None => {
            if !agent.installed {
                AgentOriginBadge::Unavailable
            } else if agent.managed_install.managed {
                AgentOriginBadge::ManagedCopy
            } else {
                AgentOriginBadge::UserCli
            }
        }
    };

    let upgrade_command = match &agent.resolved_origin {
        Some(ResolvedAgentProgramOrigin::UserCli { install_method, .. }) => {
            install_method.upgrade_command(agent.id.as_str())
        }
        Some(ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
            cli_install_method, ..
        }) => cli_install_method.upgrade_command(agent.id.as_str()),
        _ => None,
    };

    let account_kind =
        auth_context
            .and_then(|ctx| ctx.account_kind)
            .or_else(|| match quota.map(|q| q.status) {
                Some(AgentQuotaStatus::ApiKeyOnly) => Some(AgentAccountKind::ApiKey),
                Some(AgentQuotaStatus::Available | AgentQuotaStatus::LocalOnly) => {
                    Some(AgentAccountKind::Subscription)
                }
                _ => None,
            });

    let plan_capsule = auth_context
        .and_then(|ctx| non_empty(ctx.plan_label.as_deref()))
        .or_else(|| quota.and_then(|q| non_empty(q.plan_label.as_deref())))
        .or_else(|| auth_context.and_then(|ctx| non_empty(ctx.plan_tier.as_deref())))
        .map(ToString::to_string)
        .or_else(|| match account_kind {
            Some(AgentAccountKind::Gateway) => Some("Gateway".to_string()),
            Some(AgentAccountKind::ApiKey) => Some("API Key".to_string()),
            Some(AgentAccountKind::ExternalCloud) => Some("Cloud".to_string()),
            _ => None,
        });

    let account_label = auth_context
        .and_then(|ctx| {
            non_empty(ctx.account_email.as_deref())
                .or_else(|| non_empty(ctx.account_hint.as_deref()))
        })
        .or_else(|| quota.and_then(|q| non_empty(q.account_label.as_deref())))
        .map(ToString::to_string);

    let tightest = quota.and_then(AgentSubscriptionQuota::tightest_window);
    let tightest_window_label = tightest.map(|w| w.label.clone());
    let tightest_remaining_percent = tightest.and_then(|w| {
        w.remaining_percent
            .or_else(|| w.used_percent.map(|used| (100.0 - used).clamp(0.0, 100.0)))
    });
    let tightest_resets_at_ms = tightest.and_then(|w| w.resets_at_ms);

    let quota_tone = match tightest_remaining_percent {
        None => AgentQuotaTone::Unknown,
        Some(remaining) if remaining <= 10.0 => AgentQuotaTone::Critical,
        Some(remaining) if remaining <= 25.0 => AgentQuotaTone::Warning,
        Some(_) => AgentQuotaTone::Healthy,
    };

    let needs_sign_in = match auth_context.map(|ctx| ctx.status) {
        Some(AgentAuthContextStatus::AuthenticationRequired) => true,
        Some(AgentAuthContextStatus::Authenticated) => false,
        Some(
            AgentAuthContextStatus::Unverified
            | AgentAuthContextStatus::Verifying
            | AgentAuthContextStatus::Unavailable,
        )
        | None => quota.is_some_and(|q| q.status == AgentQuotaStatus::Unauthenticated),
    };

    let is_ready =
        agent.installed && origin_badge != AgentOriginBadge::Unavailable && !needs_sign_in;

    AgentReadinessSummary {
        agent_id: agent.id.clone(),
        origin_badge,
        account_kind,
        plan_capsule,
        account_label,
        tightest_window_label,
        tightest_remaining_percent,
        tightest_resets_at_ms,
        quota_tone,
        needs_sign_in,
        is_ready,
        upgrade_command,
    }
}

/// Formats a gentle, localized `config-notice` message when an upgraded or
/// restored Agent CLI no longer supports a previously selected option value
/// (such as `mode` or `reasoning_effort`) and Vibex fell back cleanly.
pub fn format_runtime_config_degradation_notice(
    option_label: &str,
    requested_value: &str,
    effective_value: Option<&str>,
    locale: Locale,
) -> String {
    match effective_value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(effective) => locale.text_filled(
            "Option \"{option}\" value \"{requested}\" is no longer supported by this CLI; using \"{effective}\" instead.",
            "当前 CLI 不再支持「{option}」选项值「{requested}」，已自动回退为「{effective}」。",
            "目前 CLI 不再支援「{option}」選項值「{requested}」，已自動回退為「{effective}」。",
            &[
                ("option", option_label.to_string()),
                ("requested", requested_value.to_string()),
                ("effective", effective.to_string()),
            ],
        ),
        None => locale.text_filled(
            "Option \"{option}\" value \"{requested}\" is no longer supported by this CLI; using the CLI default instead.",
            "当前 CLI 不再支持「{option}」选项值「{requested}」，已改用 CLI 默认设置。",
            "目前 CLI 不再支援「{option}」選項值「{requested}」，已改用 CLI 預設設定。",
            &[
                ("option", option_label.to_string()),
                ("requested", requested_value.to_string()),
            ],
        ),
    }
}

/// Formats a concise localized title for a proactive quota threshold notice.
pub fn format_quota_limit_notice_title(notice: &AgentQuotaLimitNotice, locale: Locale) -> String {
    match notice.kind {
        AgentQuotaLimitNoticeKind::Warning90 => locale.text_filled(
            "{agent} quota nearly full",
            "{agent} 额度即将用完",
            "{agent} 額度即將用完",
            &[("agent", notice.agent_label.clone())],
        ),
        AgentQuotaLimitNoticeKind::Exhausted => locale.text_filled(
            "{agent} quota exhausted",
            "{agent} 额度已耗尽",
            "{agent} 額度已耗盡",
            &[("agent", notice.agent_label.clone())],
        ),
        AgentQuotaLimitNoticeKind::Recovered => locale.text_filled(
            "{agent} quota restored",
            "{agent} 额度已恢复",
            "{agent} 額度已恢復",
            &[("agent", notice.agent_label.clone())],
        ),
    }
}

/// Formats a concise localized body line for a proactive quota threshold notice.
pub fn format_quota_limit_notice_body(notice: &AgentQuotaLimitNotice, locale: Locale) -> String {
    let used = notice.used_percent.min(100);
    let remaining = 100u8.saturating_sub(used);
    match notice.kind {
        AgentQuotaLimitNoticeKind::Warning90 => locale.text_filled(
            "{window}: {used}% used ({remaining}% left).",
            "{window}：已使用 {used}%（剩余 {remaining}%）。",
            "{window}：已使用 {used}%（剩餘 {remaining}%）。",
            &[
                ("window", notice.window_label.clone()),
                ("used", used.to_string()),
                ("remaining", remaining.to_string()),
            ],
        ),
        AgentQuotaLimitNoticeKind::Exhausted => locale.text_filled(
            "{window} has reached 100%. Switch Agent or wait for reset.",
            "{window} 已达到 100%，可切换其他 Agent 或等待重置。",
            "{window} 已達到 100%，可切換其他 Agent 或等待重置。",
            &[("window", notice.window_label.clone())],
        ),
        AgentQuotaLimitNoticeKind::Recovered => locale.text_filled(
            "{window} has reset ({remaining}% available).",
            "{window} 已恢复可用（剩余 {remaining}%）。",
            "{window} 已恢復可用（剩餘 {remaining}%）。",
            &[
                ("window", notice.window_label.clone()),
                ("remaining", remaining.to_string()),
            ],
        ),
    }
}

/// Dual-path onboarding recommendation shown when zero Agents are added yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZeroAgentInstallOffer {
    pub agent_id: &'static str,
    pub label: &'static str,
    pub tagline_en: &'static str,
    pub tagline_zh_cn: &'static str,
    pub tagline_zh_tw: &'static str,
    pub managed_hint_en: &'static str,
    pub managed_hint_zh_cn: &'static str,
    pub managed_hint_zh_tw: &'static str,
    pub official_install_command: &'static str,
    pub supports_managed_install: bool,
}

impl ZeroAgentInstallOffer {
    pub fn tagline(self, locale: Locale) -> &'static str {
        locale.text(self.tagline_en, self.tagline_zh_cn, self.tagline_zh_tw)
    }

    pub fn managed_hint(self, locale: Locale) -> &'static str {
        locale.text(
            self.managed_hint_en,
            self.managed_hint_zh_cn,
            self.managed_hint_zh_tw,
        )
    }
}

const RECOMMENDED_ZERO_AGENT_OFFERS: &[ZeroAgentInstallOffer] = &[
    ZeroAgentInstallOffer {
        agent_id: "claude",
        label: "Claude Code",
        tagline_en: "Anthropic subscription or API key",
        tagline_zh_cn: "支持 Anthropic 订阅或 API Key",
        tagline_zh_tw: "支援 Anthropic 訂閱或 API Key",
        managed_hint_en: "Vibex managed runtime (~15 MB)",
        managed_hint_zh_cn: "Vibex 托管运行时（约 15 MB）",
        managed_hint_zh_tw: "Vibex 託管執行環境（約 15 MB）",
        official_install_command: "npm install -g @anthropic-ai/claude-code",
        supports_managed_install: true,
    },
    ZeroAgentInstallOffer {
        agent_id: "codex",
        label: "Codex CLI",
        tagline_en: "ChatGPT Plus/Pro or OpenAI API",
        tagline_zh_cn: "支持 ChatGPT Plus/Pro 或 OpenAI API",
        tagline_zh_tw: "支援 ChatGPT Plus/Pro 或 OpenAI API",
        managed_hint_en: "Vibex managed runtime (~20 MB)",
        managed_hint_zh_cn: "Vibex 托管运行时（约 20 MB）",
        managed_hint_zh_tw: "Vibex 託管執行環境（約 20 MB）",
        official_install_command: "npm install -g @openai/codex",
        supports_managed_install: true,
    },
    ZeroAgentInstallOffer {
        agent_id: "gemini",
        label: "Gemini CLI",
        tagline_en: "Google account free tier or API key",
        tagline_zh_cn: "支持 Google 账号免费额度或 API Key",
        tagline_zh_tw: "支援 Google 帳號免費額度或 API Key",
        managed_hint_en: "Vibex managed runtime (~18 MB)",
        managed_hint_zh_cn: "Vibex 托管运行时（约 18 MB）",
        managed_hint_zh_tw: "Vibex 託管執行環境（約 18 MB）",
        official_install_command: "npm install -g @google/gemini-cli",
        supports_managed_install: true,
    },
    ZeroAgentInstallOffer {
        agent_id: "opencode",
        label: "OpenCode",
        tagline_en: "Multi-provider local coding Agent",
        tagline_zh_cn: "多模型本地编程 Agent",
        tagline_zh_tw: "多模型本機程式設計 Agent",
        managed_hint_en: "Vibex managed runtime (~25 MB)",
        managed_hint_zh_cn: "Vibex 托管运行时（约 25 MB）",
        managed_hint_zh_tw: "Vibex 託管執行環境（約 25 MB）",
        official_install_command: "npm install -g opencode-ai",
        supports_managed_install: true,
    },
];

/// Returns the curated starter Agents for the zero-Agent cold start surface.
pub fn recommended_zero_agent_install_offers() -> &'static [ZeroAgentInstallOffer] {
    RECOMMENDED_ZERO_AGENT_OFFERS
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use vibex_core::{
        AgentAuthContextId, AgentConfigStatus, AgentInstallStatus, AgentManagedInstallState,
        AgentProgramPreference, AgentQuotaWindow, AgentQuotaWindowKind, AgentRuntimeKind,
        AgentRuntimeStatus, AgentSourceKind, CliInstallMethod,
    };

    use super::*;

    fn sample_agent(origin: Option<ResolvedAgentProgramOrigin>) -> AgentSnapshotEntry {
        AgentSnapshotEntry {
            id: AgentId::parse("claude").unwrap(),
            label: "Claude Code".to_string(),
            description: None,
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Builtin,
            added: true,
            enabled: true,
            order_index: 0,
            installed: !matches!(origin, Some(ResolvedAgentProgramOrigin::Unavailable { .. })),
            configured: true,
            install_status: AgentInstallStatus::Installed,
            managed_install: AgentManagedInstallState::default(),
            program_preference: AgentProgramPreference::PreferUser,
            resolved_origin: origin,
            config_status: AgentConfigStatus::Configured,
            runtime_status: AgentRuntimeStatus::Ready,
            command: None,
            env: BTreeMap::new(),
            params: serde_json::Value::Null,
            models: Vec::new(),
            modes: Vec::new(),
            capability_hints: Vec::new(),
            native_config_paths: Vec::new(),
            diagnostics: Vec::new(),
            discovered_at_ms: None,
            updated_at_ms: None,
            deleted_at_ms: None,
        }
    }

    fn sample_auth(
        status: AgentAuthContextStatus,
        account_kind: Option<AgentAccountKind>,
        plan_label: Option<&str>,
    ) -> AgentAuthContext {
        AgentAuthContext {
            id: AgentAuthContextId::new(),
            agent_id: AgentId::parse("claude").unwrap(),
            status,
            account_hint: Some("dev@example.com".to_string()),
            authenticated_via_method: None,
            revision: 1,
            last_verified_at_ms: Some(1_000),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            account_kind,
            plan_label: plan_label.map(ToString::to_string),
            plan_tier: None,
            account_email: Some("dev@example.com".to_string()),
            sign_in_expires_at_ms: None,
            verification_source: None,
        }
    }

    fn sample_quota(used_percent: f64, resets_at_ms: Option<i64>) -> AgentSubscriptionQuota {
        let mut window = AgentQuotaWindow::from_used_percent(
            "five_hour",
            "5-hour window",
            AgentQuotaWindowKind::RollingWindow,
            used_percent,
        );
        window.resets_at_ms = resets_at_ms;
        AgentSubscriptionQuota {
            agent_id: AgentId::parse("claude").unwrap(),
            agent_label: "Claude Code".to_string(),
            status: AgentQuotaStatus::Available,
            source: "oauth".to_string(),
            account_label: Some("dev@example.com".to_string()),
            plan_label: Some("Max 20x".to_string()),
            auth_mode: Some("oauth".to_string()),
            windows: vec![window],
            balances: Vec::new(),
            details: Vec::new(),
            note: None,
            fetched_at_ms: 1_000,
        }
    }

    #[test]
    fn readiness_projects_user_cli_plan_and_quota_tones() {
        let agent = sample_agent(Some(
            ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                cli_path: "/usr/local/bin/claude".to_string(),
                cli_version: Some("1.0.0".to_string()),
                cli_install_method: CliInstallMethod::NpmGlobal,
                adapter_path: "/home/u/.vibex/adapter".to_string(),
                adapter_version: None,
            },
        ));
        let auth = sample_auth(
            AgentAuthContextStatus::Authenticated,
            Some(AgentAccountKind::Subscription),
            Some("Max 20x"),
        );

        let healthy = project_agent_readiness_summary(
            &agent,
            Some(&auth),
            Some(&sample_quota(28.0, Some(3_601_000))),
        );
        assert_eq!(
            healthy.origin_badge,
            AgentOriginBadge::UserCliWithManagedAdapter
        );
        assert_eq!(healthy.plan_capsule.as_deref(), Some("Max 20x"));
        assert_eq!(healthy.quota_tone, AgentQuotaTone::Healthy);
        assert!(!healthy.needs_sign_in);
        assert!(healthy.is_ready);
        assert_eq!(
            healthy.remaining_label(Locale::En).as_deref(),
            Some("72% left")
        );
        assert_eq!(
            healthy.remaining_label(Locale::ZhCn).as_deref(),
            Some("剩余 72%")
        );
        assert_eq!(
            healthy.reset_hint(1_000, Locale::En).as_deref(),
            Some("Resets in 1h")
        );

        let warning =
            project_agent_readiness_summary(&agent, Some(&auth), Some(&sample_quota(80.0, None)));
        assert_eq!(warning.quota_tone, AgentQuotaTone::Warning);

        let critical =
            project_agent_readiness_summary(&agent, Some(&auth), Some(&sample_quota(95.0, None)));
        assert_eq!(critical.quota_tone, AgentQuotaTone::Critical);
    }

    #[test]
    fn readiness_flags_sign_in_without_breaking_optimistic_unverified() {
        let agent = sample_agent(Some(ResolvedAgentProgramOrigin::ManagedCopy {
            binary_path: "/home/u/.vibex/bin/claude".to_string(),
            version: None,
        }));
        let unverified = sample_auth(AgentAuthContextStatus::Unverified, None, None);
        let summary_unverified = project_agent_readiness_summary(&agent, Some(&unverified), None);
        assert!(!summary_unverified.needs_sign_in);
        assert!(summary_unverified.is_ready);

        let requires_auth = sample_auth(AgentAuthContextStatus::AuthenticationRequired, None, None);
        let summary_needs_auth =
            project_agent_readiness_summary(&agent, Some(&requires_auth), None);
        assert!(summary_needs_auth.needs_sign_in);
        assert!(!summary_needs_auth.is_ready);
    }

    #[test]
    fn quota_limit_notice_copy_localizes_all_transitions() {
        let notice = AgentQuotaLimitNotice {
            agent_id: AgentId::parse("claude").unwrap(),
            agent_label: "Claude Code".to_string(),
            account_label: Some("dev@example.com".to_string()),
            window_id: "five_hour".to_string(),
            window_label: "5-hour window".to_string(),
            kind: AgentQuotaLimitNoticeKind::Warning90,
            used_percent: 92,
            resets_at_ms: None,
            observed_at_ms: 1_000,
        };
        assert!(format_quota_limit_notice_title(&notice, Locale::En).contains("nearly full"));
        assert!(format_quota_limit_notice_title(&notice, Locale::ZhCn).contains("即将用完"));
        assert!(format_quota_limit_notice_body(&notice, Locale::ZhCn).contains("92%"));
    }

    #[test]
    fn recommended_zero_agent_offers_cover_the_four_starter_agents() {
        let offers = recommended_zero_agent_install_offers();
        let ids: Vec<&str> = offers.iter().map(|offer| offer.agent_id).collect();
        assert_eq!(ids, vec!["claude", "codex", "gemini", "opencode"]);
        assert!(
            offers
                .iter()
                .all(|offer| !offer.official_install_command.is_empty())
        );
    }

    #[test]
    fn readiness_projects_upgrade_command_and_formats_config_degradation_notice() {
        let agent = sample_agent(Some(
            ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                cli_path: "/opt/homebrew/bin/claude".to_string(),
                cli_version: Some("1.0.0".to_string()),
                cli_install_method: vibex_core::CliInstallMethod::Homebrew,
                adapter_path: "/home/u/.vibex/adapters/claude".to_string(),
                adapter_version: None,
            },
        ));
        let summary = project_agent_readiness_summary(&agent, None, None);
        assert_eq!(
            summary.upgrade_command.as_deref(),
            Some("brew upgrade claude-code")
        );

        let en = format_runtime_config_degradation_notice(
            "mode",
            "legacy_fast",
            Some("default"),
            Locale::En,
        );
        assert!(en.contains("legacy_fast") && en.contains("default"));

        let zh = format_runtime_config_degradation_notice("推理强度", "ultra", None, Locale::ZhCn);
        assert!(zh.contains("ultra") && zh.contains("默认"));
    }
}
