//! Repo Steward binding, automation policy editor, health/budget bar, and live
//! audit run stream for the desktop NSH Repo Hub.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    AutomationRuleMode, BotExpressionState, BotId, ForgeAutomationRun, ForgeKind,
    ForgeStewardWorkflow, RepoAutomationPolicy, RepoStewardBinding, ReviewStrictness,
    StewardAuthIdentity, StewardWatchScope, StewardWorkflowStage,
};
use vibex_ui::{
    ForgeStatusTone, StewardActivityFilter, StewardHealthSummary, StewardPendingOffer,
    StewardPolicyPreset, StewardPolicyRuleKey, StewardRuleGroup, automation_event_kind_label,
    automation_policy_decision_label, automation_rule_mode_label, automation_run_status_label,
    automation_run_status_tone, format_compact_tokens, format_micro_usd,
    parse_automation_entity_target, project_steward_health, project_steward_status,
    review_strictness_label, steward_offer_kind_label, steward_offer_kind_tone,
    steward_watch_scope_description, steward_watch_scope_label, steward_workflow_sort_rank,
    steward_workflow_stage_label, steward_workflow_stage_step, steward_workflow_stage_tone,
};

use crate::{
    bot_avatar::bot_avatar_3d,
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot, ForgeStewardBotOption},
    controls::{
        danger_btn, empty_state, forge_tone_color, format_relative_time, ghost_btn, icon_btn,
        muted_chip, primary_btn, secondary_btn, spinning_icon_btn, status_pill, toggle_switch,
    },
    icons,
    theme::{ForgeTheme, with_alpha},
};

const DEFAULT_POLL_SECS: u32 = 120;
const DEFAULT_BUDGET_MICRO_USD: Option<u64> = Some(10_000_000);
const DEFAULT_MAX_WORKERS: u32 = 2;
const STEWARD_STAGE_MAX_W: f32 = 780.0;
const STEWARD_STAGE_PAD_X: f32 = 32.0;
const STEWARD_STAGE_PAD_TOP: f32 = 28.0;
const STEWARD_STAGE_PAD_BOTTOM: f32 = 40.0;

/// Local reactive draft state for editing the active repository's Steward
/// binding & automation policy before committing via `ForgeHubCommand::BindRepoSteward`.
#[derive(Clone, Copy)]
pub struct StewardDraftSignals {
    pub selected_bot_id: Signal<Option<BotId>>,
    pub also_grant_project: Signal<bool>,
    pub policy: Signal<RepoAutomationPolicy>,
    pub poll_interval_secs: Signal<u32>,
    pub daily_budget_micro_usd: Signal<Option<u64>>,
    pub max_concurrent_workers: Signal<u32>,
    pub confirm_unbind: Signal<bool>,
    pub activity_filter: Signal<StewardActivityFilter>,
}

impl StewardDraftSignals {
    pub fn new() -> Self {
        Self {
            selected_bot_id: signal(None),
            also_grant_project: signal(true),
            policy: signal(StewardPolicyPreset::Balanced.to_policy()),
            poll_interval_secs: signal(DEFAULT_POLL_SECS),
            daily_budget_micro_usd: signal(DEFAULT_BUDGET_MICRO_USD),
            max_concurrent_workers: signal(DEFAULT_MAX_WORKERS),
            confirm_unbind: signal(false),
            activity_filter: signal(StewardActivityFilter::All),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ForgeHubSnapshot) {
        self.confirm_unbind.set(false);
        if let Some(binding) = snap.steward_binding.as_ref() {
            self.selected_bot_id.set(Some(binding.bot_id.clone()));
            self.also_grant_project
                .set(binding.primary_project_id.is_some());
            self.policy.set(binding.policy.clone());
            self.poll_interval_secs.set(binding.poll_interval_secs);
            self.daily_budget_micro_usd
                .set(binding.daily_budget_micro_usd);
            self.max_concurrent_workers
                .set(binding.max_concurrent_workers);
        } else {
            let preferred_bot = snap
                .steward_bots
                .iter()
                .find(|b| b.is_repo_steward_template && !b.paused)
                .or_else(|| snap.steward_bots.iter().find(|b| !b.paused))
                .or_else(|| snap.steward_bots.first())
                .map(|b| b.id.clone());
            self.selected_bot_id.set(preferred_bot);
            self.also_grant_project.set(true);
            self.policy.set(StewardPolicyPreset::Balanced.to_policy());
            self.poll_interval_secs.set(DEFAULT_POLL_SECS);
            self.daily_budget_micro_usd.set(DEFAULT_BUDGET_MICRO_USD);
            self.max_concurrent_workers.set(DEFAULT_MAX_WORKERS);
        }
    }

    fn is_dirty(&self, binding: Option<&RepoStewardBinding>) -> bool {
        let Some(binding) = binding else {
            return true;
        };
        let bot_changed = self.selected_bot_id.get().as_ref() != Some(&binding.bot_id);
        let grant_changed = self.also_grant_project.get() != binding.primary_project_id.is_some();
        let policy_changed = self.policy.get() != binding.policy;
        let poll_changed = self.poll_interval_secs.get() != binding.poll_interval_secs;
        let budget_changed = self.daily_budget_micro_usd.get() != binding.daily_budget_micro_usd;
        let workers_changed = self.max_concurrent_workers.get() != binding.max_concurrent_workers;
        bot_changed
            || grant_changed
            || policy_changed
            || poll_changed
            || budget_changed
            || workers_changed
    }
}

impl Default for StewardDraftSignals {
    fn default() -> Self {
        Self::new()
    }
}

/// Renders the full-width Repo Steward Automation Console (health, live workflows,
/// and policy on the left; pending approvals + live audit stream on the right).
pub fn render_steward_console(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    draft: StewardDraftSignals,
) -> AnyElement {
    let locale = snap.locale;

    if snap.all_projects_scope || snap.repo.is_none() {
        let b_scope = bridge;
        return view()
            .flex_1()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .p(px(32.0))
            .child(
                view()
                    .max_w(px(380.0))
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        view()
                            .size(px(44.0))
                            .rounded(px(12.0))
                            .bg(theme.surface_subtle)
                            .items_center()
                            .justify_center()
                            .child(svg(icons::bot()).size(px(20.0)).text_color(theme.fg_muted)),
                    )
                    .child(
                        text(locale.tr(
                            "Select a Single Repository",
                            "请选择单个仓库",
                            "請選擇單一倉庫",
                        ))
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                    )
                    .child(
                        text(locale.tr(
                            "Repo Steward bindings and automation policies are configured per repository.",
                            "仓库管家绑定与自动化策略按单个仓库维度配置。",
                            "倉庫管家綁定與自動化策略依單一倉庫維度設定。",
                        ))
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(theme.fg_muted),
                    )
                    .child(if snap.all_projects_scope {
                        secondary_btn(
                            locale.tr("Switch to Current Repo", "切换到当前仓库", "切換至目前倉庫"),
                            Some(icons::git_branch()),
                            false,
                            theme,
                            move || b_scope.send(ForgeHubCommand::SetAllProjectsScope(false)),
                        )
                        .into_element()
                    } else {
                        view().into_element()
                    }),
            )
            .into_element();
    }

    let left_pane = render_config_column(snap, theme, bridge.clone(), draft);
    let right_pane = render_activity_column(snap, theme, bridge, draft);

    view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_row()
        .child(
            view()
                .flex_1()
                .min_w(px(440.0))
                .min_h(px(0.0))
                .h_full()
                .flex_col()
                .bg(theme.canvas_bg)
                .child(left_pane),
        )
        .child(
            view()
                .w(px(388.0))
                .flex_shrink_0()
                .min_h(px(0.0))
                .h_full()
                .border_l(px(1.0))
                .border_color(theme.border_subtle)
                .bg(theme.sidebar_bg)
                .child(right_pane),
        )
        .into_element()
}

fn render_config_column(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let shared_locale = locale.shared();
    let binding = snap.steward_binding.as_ref();
    let bound_bot = binding.and_then(|b| snap.steward_bots.iter().find(|opt| opt.id == b.bot_id));
    let bound_bot_name = bound_bot.map(|opt| opt.name.as_str());
    let summary = project_steward_status(
        binding,
        bound_bot_name,
        &snap.steward_runs,
        snap.now_ms,
        shared_locale,
    );
    let health = project_steward_health(
        &summary,
        binding,
        &snap.steward_workflows,
        &snap.steward_runs,
        snap.steward_active_worker_count,
        snap.steward_pending_offers.len(),
        snap.steward_quota_resume_at_ms,
        snap.now_ms,
        shared_locale,
    );
    let repo_name = snap
        .repo
        .as_ref()
        .map(|r| r.full_name())
        .unwrap_or_default();

    let draft_policy = draft.policy.get();
    let active_preset = StewardPolicyPreset::infer_from_policy(&draft_policy);
    let selected_bot = draft.selected_bot_id.get();
    let also_grant = draft.also_grant_project.get();
    let poll_secs = draft.poll_interval_secs.get();
    let daily_budget = draft.daily_budget_micro_usd.get();
    let max_workers = draft.max_concurrent_workers.get();
    let dirty = draft.is_dirty(binding);
    let confirm_unbind = draft.confirm_unbind.get();
    let saving = snap.steward_saving;

    let mut content = view()
        .w_full()
        .max_w(px(STEWARD_STAGE_MAX_W))
        .min_w(px(0.0))
        .flex_col()
        .gap(px(16.0));

    // 1. Health, Worker Occupancy & Budget Overview Card
    content = content.child(render_health_card(
        &repo_name,
        &summary,
        &health,
        binding,
        bound_bot,
        confirm_unbind,
        saving,
        theme,
        locale,
        bridge.clone(),
        draft,
    ));

    // 2. Live Steward Workflows Pipeline (shown whenever workflows exist)
    if !snap.steward_workflows.is_empty() {
        content = content.child(render_workflows_card(
            &snap.steward_workflows,
            &health,
            snap.now_ms,
            theme,
            locale,
            bridge.clone(),
        ));
    }

    // 3. Primary Steward Bot Selection Card
    content = content.child(render_bot_selector_card(
        snap,
        selected_bot.as_ref(),
        also_grant,
        &draft_policy,
        poll_secs,
        daily_budget,
        max_workers,
        saving,
        theme,
        bridge.clone(),
        draft,
    ));

    // 3.5. GitHub Execution Identity Card (Personal gh CLI vs GitHub App [bot])
    let resolved_login = binding
        .and_then(|b| b.account_login.as_deref())
        .or_else(|| {
            snap.readiness
                .as_ref()
                .and_then(|r| r.active_login.as_deref())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if snap
        .repo
        .as_ref()
        .is_some_and(|r| r.kind == ForgeKind::GitHub)
    {
        content = content.child(render_github_identity_card(
            snap,
            binding,
            resolved_login,
            saving || snap.github_app_saving,
            theme,
            bridge.clone(),
        ));
    }

    // 4. Policy Presets & Rule Matrix Card
    content = content.child(render_policy_card(
        &draft_policy,
        active_preset,
        !also_grant,
        resolved_login,
        poll_secs,
        daily_budget,
        max_workers,
        theme,
        locale,
        draft,
    ));

    // 5. Save / Reset Action Bar
    let can_save = selected_bot.is_some() && !saving && (dirty || binding.is_none());
    let b_save = bridge;
    let snap_for_reset = snap.clone();
    let save_label = if binding.is_some() {
        locale.tr("Save Policy", "保存策略", "儲存策略")
    } else {
        locale.tr("Assign Steward", "指派仓库管家", "指派倉庫管家")
    };

    let mut footer = view()
        .w_full()
        .pt(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            text(if saving {
                locale.tr("Saving changes", "正在保存更改", "正在儲存變更")
            } else if dirty && binding.is_some() {
                locale.tr(
                    "Unsaved policy changes",
                    "存在未保存的策略更改",
                    "存在未儲存的策略變更",
                )
            } else if binding.is_some() {
                locale.tr(
                    "Policy synced with runtime",
                    "策略已与运行时同步",
                    "策略已與執行時同步",
                )
            } else {
                locale.tr(
                    "Select or create a Bot to enable repository automation",
                    "选择或创建 Bot 以启用仓库自动化",
                    "選擇或建立 Bot 以啟用倉庫自動化",
                )
            })
            .text_size(px(12.0))
            .text_color(if dirty && binding.is_some() {
                theme.warning
            } else {
                theme.fg_muted
            }),
        );

    let mut footer_btns = view().flex_row().items_center().gap(px(8.0));
    if dirty && binding.is_some() {
        footer_btns = footer_btns.child(secondary_btn(
            locale.tr("Reset", "重置", "重設"),
            None,
            saving,
            theme,
            move || draft.sync_from_snapshot(&snap_for_reset),
        ));
    }
    footer_btns = footer_btns.child(primary_btn(
        save_label,
        Some(icons::shield_check()),
        !can_save,
        theme,
        move || {
            if let Some(bot_id) = draft.selected_bot_id.get_untracked() {
                b_save.send(ForgeHubCommand::BindRepoSteward {
                    bot_id,
                    also_grant_project: draft.also_grant_project.get_untracked(),
                    policy: draft.policy.get_untracked(),
                    poll_interval_secs: draft.poll_interval_secs.get_untracked(),
                    daily_budget_micro_usd: draft.daily_budget_micro_usd.get_untracked(),
                    max_concurrent_workers: draft.max_concurrent_workers.get_untracked(),
                });
            }
        },
    ));
    footer = footer.child(footer_btns);
    content = content.child(footer);

    scroll().flex_1().min_h(px(0.0)).size_full().child(
        view()
            .w_full()
            .flex_col()
            .items_center()
            .px(px(STEWARD_STAGE_PAD_X))
            .pt(px(STEWARD_STAGE_PAD_TOP))
            .pb(px(STEWARD_STAGE_PAD_BOTTOM))
            .child(content),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_health_card(
    repo_name: &str,
    summary: &vibex_ui::StewardStatusSummary,
    health: &StewardHealthSummary,
    binding: Option<&RepoStewardBinding>,
    bound_bot: Option<&ForgeStewardBotOption>,
    confirm_unbind: bool,
    saving: bool,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    bridge: Arc<ForgeHubBridge>,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let tone_color = forge_tone_color(health.effective_tone, theme);

    let subtitle_text = match (binding, bound_bot) {
        (Some(active_binding), Some(bot)) => match active_binding.human_owner_login() {
            Some(owner) if active_binding.auth_identity.is_github_app() => {
                format!("{} · {repo_name} · Owner @{owner}", bot.name)
            }
            _ => format!("{} · {repo_name}", bot.name),
        },
        _ => repo_name.to_string(),
    };

    let mut title_block = view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .min_w(px(0.0))
        .flex_1();

    if let (Some(active_binding), Some(bot)) = (binding, bound_bot) {
        let expr = if !active_binding.enabled || bot.paused {
            BotExpressionState::Paused
        } else {
            BotExpressionState::Idle
        };
        title_block = title_block.child(bot_avatar_3d(&bot.avatar, expr, 34.0, theme.dark));
    }

    title_block = title_block.child(
        view()
            .flex_col()
            .gap(px(3.0))
            .min_w(px(0.0))
            .flex_1()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr("Repo Steward", "仓库管家", "倉庫管家"))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(status_pill(
                        health.effective_status_label.clone(),
                        tone_color,
                        theme.dark,
                    ))
                    .child(
                        if let Some(bot_login) = binding.and_then(|b| b.auth_identity.bot_login()) {
                            status_pill(bot_login.to_string(), theme.info, theme.dark)
                                .into_element()
                        } else {
                            view().into_element()
                        },
                    )
                    .child(
                        if binding.is_some_and(|b| {
                            b.policy.watch_scope == StewardWatchScope::AuthoredByMe
                        }) {
                            muted_chip(locale.tr("Contributor", "贡献者", "貢獻者"), theme)
                                .into_element()
                        } else {
                            view().into_element()
                        },
                    )
                    .child(if summary.remote_only {
                        muted_chip(locale.tr("Remote-only", "仅远程模式", "僅遠端模式"), theme)
                            .into_element()
                    } else {
                        view().into_element()
                    }),
            )
            .child(
                text(subtitle_text)
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            ),
    );

    let mut header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(title_block);

    if let Some(binding) = binding {
        let enabled = binding.enabled;
        let b_toggle = bridge.clone();
        let b_unbind = bridge;
        let mut actions = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0();

        actions = actions.child(secondary_btn(
            if enabled {
                locale.tr("Pause", "暂停", "暫停")
            } else {
                locale.tr("Resume", "恢复", "恢復")
            },
            Some(if enabled {
                icons::pause()
            } else {
                icons::play()
            }),
            saving,
            theme,
            move || b_toggle.send(ForgeHubCommand::SetRepoStewardEnabled(!enabled)),
        ));

        if confirm_unbind {
            actions = actions
                .child(danger_btn(
                    locale.tr("Confirm Unbind", "确认解绑", "確認解除綁定"),
                    saving,
                    theme,
                    move || {
                        draft.confirm_unbind.set(false);
                        b_unbind.send(ForgeHubCommand::UnbindRepoSteward);
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    saving,
                    theme,
                    move || draft.confirm_unbind.set(false),
                ));
        } else {
            actions = actions.child(ghost_btn(
                locale.tr("Unbind", "解绑", "解除綁定"),
                Some(icons::trash()),
                false,
                saving,
                theme,
                move || draft.confirm_unbind.set(true),
            ));
        }

        header_row = header_row.child(actions);
    }

    let mut card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(12.0))
        .child(header_row);

    if let Some(binding) = binding {
        let bar_pct = summary.budget_ratio_pct.unwrap_or(0) as f32;
        let bar_color = if bar_pct >= 95.0 {
            theme.danger
        } else if bar_pct >= 75.0 {
            theme.warning
        } else {
            theme.primary
        };

        let worker_value_color = if health.worker_at_capacity {
            theme.warning
        } else if health.active_worker_count > 0 {
            theme.info
        } else {
            theme.fg
        };
        let approval_value_color = if health.pending_approval_count > 0 {
            theme.warning
        } else {
            theme.fg
        };
        let runs_value = if health.today_tokens_used > 0 {
            format!(
                "{} · {}",
                summary.today_run_count,
                format_compact_tokens(health.today_tokens_used)
            )
        } else {
            summary.today_run_count.to_string()
        };

        let metrics_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(20.0))
            .child(metric_cell_colored(
                locale.tr("Active Workers", "并发工作进程", "併發工作進程"),
                health.worker_occupancy_label.clone(),
                worker_value_color,
                theme,
            ))
            .child(metric_cell_colored(
                locale.tr("Pending Approvals", "待审批", "待審批"),
                health.pending_approval_count.to_string(),
                approval_value_color,
                theme,
            ))
            .child(metric_cell_colored(
                locale.tr("Today's Runs", "今日运行", "今日執行"),
                runs_value,
                theme.fg,
                theme,
            ))
            .child(metric_cell_colored(
                locale.tr("Daily Spend", "今日消耗", "今日消耗"),
                summary.budget_label.clone(),
                if bar_pct >= 95.0 {
                    theme.danger
                } else {
                    theme.fg
                },
                theme,
            ))
            .child(metric_cell_colored(
                locale.tr("Poll", "轮询", "輪詢"),
                format!("{}s", binding.poll_interval_secs),
                theme.fg_secondary,
                theme,
            ));

        card = card.child(metrics_row);

        if summary.daily_budget_micro_usd.is_some() {
            card = card.child(
                view()
                    .w_full()
                    .h(px(5.0))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .overflow_hidden()
                    .child(
                        view()
                            .h_full()
                            .w(relative((bar_pct / 100.0).clamp(0.0, 1.0)))
                            .rounded_full()
                            .bg(bar_color),
                    ),
            );
        }

        if let Some(alert) = health.alert_message.as_deref() {
            let alert_color = forge_tone_color(health.effective_tone, theme);
            card = card.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(with_alpha(
                        alert_color,
                        if theme.dark { 0.14 } else { 0.09 },
                    ))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg(icons::shield_alert())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(alert_color),
                    )
                    .child(
                        text(alert.to_string())
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(theme.fg)
                            .flex_1(),
                    ),
            );
        }
    }

    card
}

fn metric_cell_colored(
    label: &'static str,
    value: String,
    value_color: Hsla,
    theme: ForgeTheme,
) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(2.0))
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
        .child(
            text(value)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(value_color),
        )
}

fn render_workflows_card(
    workflows: &[ForgeStewardWorkflow],
    health: &StewardHealthSummary,
    now_ms: i64,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let mut sorted: Vec<&ForgeStewardWorkflow> = workflows.iter().collect();
    sorted.sort_by(|a, b| {
        steward_workflow_sort_rank(a.stage)
            .cmp(&steward_workflow_sort_rank(b.stage))
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
    });

    let mut header_left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(locale.tr("Live Workflows", "实时托管工作流", "即時託管工作流"))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(muted_chip(
            format!("{}", health.active_workflow_count),
            theme,
        ));

    if health.escalated_workflow_count > 0 {
        header_left = header_left.child(status_pill(
            locale.tr_fmt(
                "{n} escalated",
                "{n} 需介入",
                "{n} 需介入",
                &[("n", health.escalated_workflow_count.to_string())],
            ),
            theme.danger,
            theme.dark,
        ));
    } else if health.ready_to_merge_count > 0 {
        header_left = header_left.child(status_pill(
            locale.tr_fmt(
                "{n} ready",
                "{n} 待合并",
                "{n} 待合併",
                &[("n", health.ready_to_merge_count.to_string())],
            ),
            theme.success,
            theme.dark,
        ));
    }

    let mut card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(header_left)
                .child(
                    text(locale.tr(
                        "Triage → Implement → PR/CI → Merge",
                        "分诊 → 实现 → PR/CI → 合并",
                        "分診 → 實作 → PR/CI → 合併",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
        );

    let mut list = view().w_full().flex_col();
    for (idx, wf) in sorted.into_iter().take(8).enumerate() {
        list = list.child(render_workflow_row(
            wf,
            idx > 0,
            now_ms,
            theme,
            locale,
            bridge.clone(),
        ));
    }

    card = card.child(list);
    card
}

fn render_workflow_row(
    wf: &ForgeStewardWorkflow,
    top_divider: bool,
    now_ms: i64,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let shared_locale = locale.shared();
    let stage_tone = steward_workflow_stage_tone(wf.stage);
    let stage_color = forge_tone_color(stage_tone, theme);
    let stage_label = steward_workflow_stage_label(wf.stage, shared_locale);
    let step = steward_workflow_stage_step(wf.stage);
    let rel_time = format_relative_time(wf.updated_at_ms, now_ms, locale);

    let mut row = view().w_full().py(px(10.0)).flex_col().gap(px(6.0));
    if top_divider {
        row = row.border_t(px(1.0)).border_color(theme.border_subtle);
    }

    // Top line: stage pill + Issue/PR links + branch + session jump button
    let mut left_meta = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .min_w(px(0.0))
        .flex_1()
        .child(status_pill(stage_label, stage_color, theme.dark));

    if let Some(issue_num) = wf.issue_number {
        let b_issue = bridge.clone();
        left_meta = left_meta.child(ghost_btn(
            format!("#{issue_num}"),
            Some(icons::circle_dot()),
            false,
            false,
            theme,
            move || b_issue.send(ForgeHubCommand::OpenLinkedIssue(issue_num)),
        ));
    }
    if let Some(pr_num) = wf.pr_number {
        let b_pr = bridge.clone();
        left_meta = left_meta.child(ghost_btn(
            format!("PR #{pr_num}"),
            Some(icons::git_pull_request()),
            false,
            false,
            theme,
            move || b_pr.send(ForgeHubCommand::OpenLinkedPr(pr_num)),
        ));
    }
    if let Some(branch) = wf.branch_name.as_deref().filter(|s| !s.trim().is_empty()) {
        left_meta = left_meta.child(
            text(branch.to_string())
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let mut right_actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    if wf.ci_retry_count > 0 {
        right_actions =
            right_actions.child(muted_chip(format!("CI ×{}", wf.ci_retry_count), theme));
    }
    if wf.review_retry_count > 0 {
        right_actions = right_actions.child(muted_chip(
            format!(
                "{} ×{}",
                locale.tr("Review", "评审", "評審"),
                wf.review_retry_count
            ),
            theme,
        ));
    }
    if wf.conflict_retry_count > 0 {
        right_actions = right_actions.child(muted_chip(
            format!(
                "{} ×{}",
                locale.tr("Conflict", "冲突", "衝突"),
                wf.conflict_retry_count
            ),
            theme,
        ));
    }
    if let Some(sid) = wf.worker_session_id.clone() {
        let b_sess = bridge;
        right_actions = right_actions.child(ghost_btn(
            locale.tr("Open Session", "打开会话", "開啟會話"),
            Some(icons::terminal()),
            false,
            false,
            theme,
            move || b_sess.send(ForgeHubCommand::OpenLinkedSession(sid.clone())),
        ));
    }
    if !rel_time.is_empty() {
        right_actions = right_actions.child(
            text(rel_time)
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );
    }

    row = row.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left_meta)
            .child(right_actions),
    );

    // Compact 6-segment progress strip
    let mut seg_bar = view().w_full().flex_row().items_center().gap(px(4.0));
    for idx in 1..=6u8 {
        let filled = idx <= step;
        let seg_color = if !filled {
            theme.surface_subtle
        } else if wf.stage == StewardWorkflowStage::Escalated && idx == step {
            theme.danger
        } else if matches!(
            stage_tone,
            ForgeStatusTone::Success | ForgeStatusTone::Merged
        ) {
            stage_color
        } else {
            theme.primary
        };
        seg_bar = seg_bar.child(view().flex_1().h(px(3.0)).rounded_full().bg(seg_color));
    }
    row = row.child(seg_bar);

    if let Some(summary) = wf.last_summary.as_deref().filter(|s| !s.trim().is_empty()) {
        row = row.child(
            text(summary.trim().to_string())
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(if wf.stage == StewardWorkflowStage::Escalated {
                    theme.danger
                } else {
                    theme.fg_secondary
                })
                .truncate(),
        );
    }

    row
}

#[allow(clippy::too_many_arguments)]
fn render_bot_selector_card(
    snap: &ForgeHubSnapshot,
    selected_bot_id: Option<&BotId>,
    also_grant_project: bool,
    policy: &RepoAutomationPolicy,
    poll_interval_secs: u32,
    daily_budget_micro_usd: Option<u64>,
    max_concurrent_workers: u32,
    saving: bool,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let b_create = bridge;
    let policy_for_create = policy.clone();

    let mut card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(locale.tr(
                                "Primary Steward Bot",
                                "主仓库管家 Bot",
                                "主倉庫管家 Bot",
                            ))
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Exactly one primary Bot monitors this repository and coordinates automated runs.",
                                "每个仓库仅由一个主管家 Bot 持续值守并调度自动化运行。",
                                "每個倉庫僅由一個主管家 Bot 持續值守並排程自動化執行。",
                            ))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(secondary_btn(
                    locale.tr("New Steward Bot", "新建管家 Bot", "新建管家 Bot"),
                    Some(icons::plus()),
                    saving,
                    theme,
                    move || {
                        b_create.send(ForgeHubCommand::CreateAndBindRepoSteward {
                            also_grant_project,
                            policy: policy_for_create.clone(),
                            poll_interval_secs,
                            daily_budget_micro_usd,
                            max_concurrent_workers,
                        });
                    },
                )),
        );

    if snap.steward_bots.is_empty() {
        card = card.child(
            view()
                .w_full()
                .p(px(12.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .child(
                    text(locale.tr(
                        "No active Bots found yet. Click \"New Steward Bot\" above to create and bind one automatically.",
                        "暂无可用 Bot。点击上方「新建管家 Bot」即可一键创建并绑定到当前仓库。",
                        "尚無可用 Bot。點擊上方「新建管家 Bot」即可一鍵建立並綁定至目前倉庫。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
                ),
        );
    } else {
        let mut bot_row = view().w_full().flex_row().flex_wrap().gap(px(8.0));
        for bot in &snap.steward_bots {
            let is_selected = selected_bot_id == Some(&bot.id);
            let bot_id = bot.id.clone();
            let hover = if is_selected {
                theme.surface_active
            } else {
                theme.surface_hover
            };
            let border = if is_selected {
                theme.primary
            } else {
                theme.border_subtle
            };

            let expr = if bot.paused {
                BotExpressionState::Paused
            } else {
                BotExpressionState::Idle
            };

            let mut chip = button()
                .on_press(move || {
                    draft.selected_bot_id.set(Some(bot_id.clone()));
                })
                .flex_row()
                .items_center()
                .gap(px(6.5))
                .h(px(34.0))
                .pl(px(9.0))
                .pr(px(11.0))
                .rounded(px(9.0))
                .bg(if is_selected {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                })
                .border(px(1.0))
                .border_color(border)
                .transition_all()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(hover))
                .child(bot_avatar_3d(&bot.avatar, expr, 22.0, theme.dark))
                .child(
                    text(bot.name.clone())
                        .text_size(px(12.5))
                        .font_weight(if is_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(theme.fg)
                        .truncate(),
                );

            if bot.is_repo_steward_template {
                chip = chip.child(muted_chip(
                    locale.tr("Steward", "管家模板", "管家範本"),
                    theme,
                ));
            }
            if bot.paused {
                chip = chip.child(muted_chip(locale.tr("Paused", "已暂停", "已暫停"), theme));
            }
            if is_selected {
                chip = chip.child(svg(icons::check()).size(px(13.0)).text_color(theme.primary));
            }
            bot_row = bot_row.child(chip);
        }
        card = card.child(bot_row);
    }

    // Local project write grant toggle
    card = card.child(
        view()
            .w_full()
            .pt(px(8.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        text(locale.tr(
                            "Grant local project coding access",
                            "同时授予本地项目读写权限",
                            "同時授予本機專案讀寫權限",
                        ))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                    )
                    .child(
                        text(if also_grant_project {
                            locale.tr(
                                "Steward can create worktrees, fix CI failures, resolve conflicts, and implement issues.",
                                "管家可创建独立 worktree、修复 CI、解决冲突并实现议题。",
                                "管家可建立獨立 worktree、修復 CI、解決衝突並實作議題。",
                            )
                        } else {
                            locale.tr(
                                "Remote-only mode: code-editing rules downgrade to Ask; triage, replies, and reviews still run.",
                                "仅远程模式：代码修改类规则自动降级为询问；议题分诊、回复与评审仍可自动运行。",
                                "僅遠端模式：程式碼修改類規則自動降級為詢問；議題分診、回覆與評審仍可自動執行。",
                            )
                        })
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(toggle_switch(also_grant_project, theme, move || {
                draft
                    .also_grant_project
                    .set(!draft.also_grant_project.get_untracked());
            })),
    );

    card
}

fn render_github_identity_card(
    snap: &ForgeHubSnapshot,
    binding: Option<&RepoStewardBinding>,
    human_login: Option<&str>,
    busy: bool,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let repo_host = snap
        .repo
        .as_ref()
        .map(|r| r.host.as_str())
        .unwrap_or("github.com");
    let active_identity = snap
        .pending_steward_auth_identity
        .as_ref()
        .or_else(|| binding.map(|b| &b.auth_identity));
    let active_profile_id = active_identity.and_then(StewardAuthIdentity::app_profile_id);
    let is_inherited = active_profile_id.is_none();

    let matching_profiles: Vec<_> = snap
        .github_app_profiles
        .iter()
        .filter(|p| p.host.eq_ignore_ascii_case(repo_host))
        .collect();

    let b_add = bridge.clone();
    let b_cli = bridge.clone();

    let mut card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(locale.tr(
                                "GitHub Execution Identity",
                                "GitHub 执行身份",
                                "GitHub 執行身份",
                            ))
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Automated Steward comments, PRs, and CI reruns run under this identity. Manual Repo Hub actions stay on your personal gh account.",
                                "仓库管家自动执行的评论、开 PR 与重跑 CI 将使用此身份；你在仓库中心手动操作仍保持个人 gh 账号。",
                                "倉庫管家自動執行的評論、開 PR 與重跑 CI 將使用此身份；你在倉庫中心手動操作仍保持個人 gh 帳號。",
                            ))
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(secondary_btn(
                    locale.tr("Add GitHub App", "添加 GitHub App", "新增 GitHub App"),
                    Some(icons::plus()),
                    busy,
                    theme,
                    move || b_add.send(ForgeHubCommand::OpenGitHubAppModal),
                )),
        );

    let cli_label = match human_login {
        Some(login) => format!(
            "{} (@{login})",
            locale.tr("Personal gh CLI", "个人 gh CLI", "個人 gh CLI")
        ),
        None => locale
            .tr("Personal gh CLI", "个人 gh CLI", "個人 gh CLI")
            .to_string(),
    };

    let cli_hover = if is_inherited {
        theme.surface_active
    } else {
        theme.surface_hover
    };
    let mut row = view().w_full().flex_row().flex_wrap().gap(px(8.0)).child(
        button()
            .disabled(busy)
            .on_press(move || b_cli.send(ForgeHubCommand::SelectStewardInheritedCli))
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .h(px(34.0))
            .px(px(11.0))
            .rounded(px(9.0))
            .bg(if is_inherited {
                theme.surface_active
            } else {
                theme.surface_subtle
            })
            .border(px(1.0))
            .border_color(if is_inherited {
                theme.primary
            } else {
                theme.border_subtle
            })
            .hover(move |s| s.bg(cli_hover))
            .child(
                svg(icons::terminal())
                    .size(px(13.5))
                    .text_color(if is_inherited {
                        theme.primary
                    } else {
                        theme.fg_muted
                    }),
            )
            .child(
                text(cli_label)
                    .text_size(px(12.5))
                    .font_weight(if is_inherited {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(theme.fg),
            )
            .child(if is_inherited {
                svg(icons::check())
                    .size(px(13.0))
                    .text_color(theme.primary)
                    .into_element()
            } else {
                view().into_element()
            }),
    );

    for profile in &matching_profiles {
        let is_selected = active_profile_id == Some(profile.id.as_str());
        let profile_id_select = profile.id.clone();
        let profile_id_delete = profile.id.clone();
        let b_select = bridge.clone();
        let b_delete = bridge.clone();
        let hover = if is_selected {
            theme.surface_active
        } else {
            theme.surface_hover
        };

        let chip = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .h(px(34.0))
            .pl(px(10.0))
            .pr(px(5.0))
            .rounded(px(9.0))
            .bg(if is_selected {
                theme.surface_active
            } else {
                theme.surface_subtle
            })
            .border(px(1.0))
            .border_color(if is_selected {
                theme.primary
            } else {
                theme.border_subtle
            })
            .child(
                button()
                    .disabled(busy)
                    .on_press(move || {
                        b_select.send(ForgeHubCommand::SelectStewardGitHubApp {
                            profile_id: profile_id_select.clone(),
                        });
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(6.5))
                    .h_full()
                    .pr(px(4.0))
                    .hover(move |s| s.bg(hover))
                    .child(svg(icons::bot()).size(px(13.5)).text_color(if is_selected {
                        theme.primary
                    } else {
                        theme.info
                    }))
                    .child(
                        text(profile.bot_login.clone())
                            .text_size(px(12.5))
                            .font_weight(if is_selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(theme.fg),
                    )
                    .child(muted_chip(format!("#{}", profile.app_id), theme))
                    .child(if is_selected {
                        svg(icons::check())
                            .size(px(13.0))
                            .text_color(theme.primary)
                            .into_element()
                    } else {
                        view().into_element()
                    }),
            )
            .child(icon_btn(
                icons::trash(),
                22.0,
                12.0,
                theme.fg_muted,
                None,
                busy,
                theme,
                move || {
                    b_delete.send(ForgeHubCommand::DeleteGitHubAppProfile {
                        profile_id: profile_id_delete.clone(),
                    });
                },
            ));

        row = row.child(chip);
    }

    card = card.child(row);

    if let Some(StewardAuthIdentity::GitHubApp {
        bot_login,
        installation_id,
        ..
    }) = active_identity
    {
        let is_pending_unbound = binding.is_none() && snap.pending_steward_auth_identity.is_some();
        let banner_tone = if is_pending_unbound {
            theme.warning
        } else {
            theme.info
        };
        let banner_icon = if is_pending_unbound {
            icons::clock()
        } else {
            icons::shield_check()
        };
        let owner_hint = human_login.unwrap_or("owner");
        let banner_text = if is_pending_unbound {
            locale.tr_fmt(
                "Pending: {bot} (installation #{inst}) is selected for this draft — click \"Assign Steward\" below to save.",
                "待保存：已暂选 {bot}（安装 #{inst}），请点击下方「指派仓库管家」以保存生效。",
                "待儲存：已暫選 {bot}（安裝 #{inst}），請點擊下方「指派倉庫管家」以儲存生效。",
                &[
                    ("bot", bot_login.clone()),
                    ("inst", installation_id.to_string()),
                ],
            )
        } else {
            locale.tr_fmt(
                "Bot API actions and delegated worker git commit/push run as {bot} (installation #{inst}); @{owner} retains Owner review authority.",
                "Bot 的 GitHub 操作及委派 Worker 的 git commit/push 均以 {bot} 身份执行（安装 #{inst}）；@{owner} 仍保留 Owner 评审权限。",
                "Bot 的 GitHub 操作及委派 Worker 的 git commit/push 均以 {bot} 身份執行（安裝 #{inst}）；@{owner} 仍保留 Owner 評審權限。",
                &[
                    ("bot", bot_login.clone()),
                    ("inst", installation_id.to_string()),
                    ("owner", owner_hint.to_string()),
                ],
            )
        };
        card = card.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(with_alpha(
                    banner_tone,
                    if theme.dark { 0.14 } else { 0.08 },
                ))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(banner_icon)
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(banner_tone),
                )
                .child(
                    text(banner_text)
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(theme.fg_secondary)
                        .flex_1(),
                ),
        );
    }

    card
}

#[allow(clippy::too_many_arguments)]
fn render_policy_card(
    policy: &RepoAutomationPolicy,
    active_preset: Option<StewardPolicyPreset>,
    remote_only: bool,
    resolved_login: Option<&str>,
    poll_interval_secs: u32,
    daily_budget_micro_usd: Option<u64>,
    max_concurrent_workers: u32,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let shared_locale = locale.shared();

    let scope_options = [
        StewardWatchScope::Repository,
        StewardWatchScope::AuthoredByMe,
    ];
    let mut scope_seg = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(theme.pill_track)
        .flex_shrink_0();
    for scope_opt in scope_options {
        let is_selected = policy.watch_scope == scope_opt;
        let mut item = button()
            .on_press(move || {
                let mut next = draft.policy.get_untracked();
                next.watch_scope = scope_opt;
                draft.policy.set(next);
            })
            .h(px(24.0))
            .px(px(10.0))
            .rounded(px(5.5))
            .items_center()
            .justify_center()
            .bg(if is_selected {
                theme.surface_card
            } else {
                rgba(0x00000000).into()
            })
            .transition_all()
            .duration(110.0)
            .ease_out()
            .child(
                text(steward_watch_scope_label(scope_opt, shared_locale))
                    .text_size(px(11.5))
                    .font_weight(if is_selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_selected {
                        theme.fg
                    } else {
                        theme.fg_muted
                    }),
            );
        if is_selected {
            item = item.shadow_xs();
        }
        scope_seg = scope_seg.child(item);
    }

    let scope_detail_text = match (policy.watch_scope, resolved_login) {
        (StewardWatchScope::AuthoredByMe, Some(login)) => locale.tr_fmt(
            "Scoped to @{login}'s Issues, PRs, and PR CI runs. Other contributors' items are ignored.",
            "仅监听 @{login} 创建的议题、PR 及对应 PR CI；他人的议题与 PR 将完全忽略。",
            "僅監聽 @{login} 建立的議題、PR 及對應 PR CI；他人的議題與 PR 將完全忽略。",
            &[("login", login.to_string())],
        ),
        (StewardWatchScope::AuthoredByMe, None) => locale
            .tr(
                "No Forge account login detected yet. Automation fails closed until CLI authentication resolves your username.",
                "尚未检测到已登录的账号名；在 CLI 解析到账号前自动化将安全静默。",
                "尚未偵測到已登入的帳號名；在 CLI 解析到帳號前自動化將安全靜默。",
            )
            .to_string(),
        (StewardWatchScope::Repository, _) => {
            steward_watch_scope_description(StewardWatchScope::Repository, shared_locale)
                .to_string()
        }
    };
    let scope_missing_login =
        policy.watch_scope == StewardWatchScope::AuthoredByMe && resolved_login.is_none();

    let scope_section = view()
        .w_full()
        .pt(px(10.0))
        .border_t(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    text(locale.tr("Watch Scope", "监听范围", "監聽範圍"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(scope_seg),
        )
        .child(
            text(scope_detail_text)
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(if scope_missing_login {
                    theme.warning
                } else {
                    theme.fg_muted
                }),
        );

    let mut preset_bar = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(9.0))
        .bg(theme.pill_track);

    for preset in StewardPolicyPreset::ALL {
        let is_active = active_preset == Some(preset);
        let bg = if is_active {
            theme.surface_card
        } else {
            rgba(0x00000000).into()
        };
        let fg = if is_active { theme.fg } else { theme.fg_muted };
        let hover = if is_active {
            theme.surface_card
        } else {
            theme.surface_hover
        };

        let mut btn = button()
            .on_press(move || {
                let mut next = draft.policy.get_untracked();
                preset.apply_to_policy(&mut next);
                draft.policy.set(next);
            })
            .flex_1()
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .items_center()
            .justify_center()
            .bg(bg)
            .transition_all()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(
                text(preset.label(shared_locale))
                    .text_size(px(12.0))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .truncate(),
            );
        if is_active {
            btn = btn.shadow_xs();
        }
        preset_bar = preset_bar.child(btn);
    }

    let preset_hint = active_preset
        .map(|p| p.description(shared_locale))
        .unwrap_or_else(|| {
            locale.tr(
                "Custom rule configuration tailored to this repository.",
                "已针对当前仓库自定义规则组合。",
                "已針對目前倉庫自訂規則組合。",
            )
        });

    let mut card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(14.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr(
                                "Automation Policy",
                                "自动化策略矩阵",
                                "自動化策略矩陣",
                            ))
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(if active_preset.is_none() {
                            muted_chip(locale.tr("Custom", "自定义", "自訂"), theme).into_element()
                        } else {
                            view().into_element()
                        }),
                )
                .child(preset_bar)
                .child(
                    text(preset_hint)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(scope_section);

    // Per-group rule rows
    for group in StewardRuleGroup::ALL {
        let mut group_col = view()
            .w_full()
            .pt(px(10.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_col()
            .gap(px(8.0))
            .child(
                text(group.label(shared_locale))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg_muted),
            );

        for rule in StewardPolicyRuleKey::ALL
            .into_iter()
            .filter(|r| r.group() == group)
        {
            let mode = rule.mode(policy);
            let show_local_badge = remote_only && rule.requires_local_project();
            group_col = group_col.child(render_rule_mode_row(
                rule.label(shared_locale),
                show_local_badge,
                mode,
                theme,
                locale,
                move |next_mode| {
                    let mut next = draft.policy.get_untracked();
                    rule.set_mode(&mut next, next_mode);
                    draft.policy.set(next);
                },
            ));
        }

        if group == StewardRuleGroup::PullRequests {
            let strictness = policy.pr_review_strictness;
            group_col = group_col.child(render_strictness_row(
                strictness,
                theme,
                locale,
                move |next_strictness| {
                    let mut next = draft.policy.get_untracked();
                    next.pr_review_strictness = next_strictness;
                    draft.policy.set(next);
                },
            ));
        }

        card = card.child(group_col);
    }

    // Runtime Guardrails & Safety
    let emoji_on = policy.emoji_progress_reactions;
    let fork_exec_on = policy.allow_fork_code_execution;
    let guardrails = view()
        .w_full()
        .pt(px(10.0))
        .border_t(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(10.0))
        .child(
            text(locale.tr("Guardrails & Cadence", "预算与安全护栏", "預算與安全護欄"))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        )
        .child(render_option_pills_row(
            locale.tr("Daily budget cap", "每日预算上限", "每日預算上限"),
            &[
                (Some(5_000_000), "$5"),
                (Some(10_000_000), "$10"),
                (Some(25_000_000), "$25"),
                (None, locale.tr("Unlimited", "无上限", "無上限")),
            ],
            daily_budget_micro_usd,
            theme,
            move |val| draft.daily_budget_micro_usd.set(val),
        ))
        .child(render_option_pills_row(
            locale.tr("Polling interval", "事件轮询周期", "事件輪詢週期"),
            &[(60, "60s"), (120, "120s"), (300, "300s")],
            poll_interval_secs,
            theme,
            move |val| draft.poll_interval_secs.set(val),
        ))
        .child(render_option_pills_row(
            locale.tr("Max concurrent workers", "最大并发任务数", "最大併發任務數"),
            &[(1, "1"), (2, "2"), (3, "3")],
            max_concurrent_workers,
            theme,
            move |val| draft.max_concurrent_workers.set(val),
        ))
        .child(render_boolean_row(
            locale.tr(
                "Emoji progress reactions",
                "Emoji 进度反馈反应",
                "Emoji 進度回饋反應",
            ),
            emoji_on,
            theme,
            move || {
                let mut next = draft.policy.get_untracked();
                next.emoji_progress_reactions = !next.emoji_progress_reactions;
                draft.policy.set(next);
            },
        ))
        .child(render_boolean_row(
            locale.tr(
                "Allow code execution on external fork PRs",
                "允许对外部 Fork PR 执行代码",
                "允許對外部 Fork PR 執行程式碼",
            ),
            fork_exec_on,
            theme,
            move || {
                let mut next = draft.policy.get_untracked();
                next.allow_fork_code_execution = !next.allow_fork_code_execution;
                draft.policy.set(next);
            },
        ));

    card.child(guardrails)
}

fn render_rule_mode_row(
    label: &'static str,
    show_local_badge: bool,
    current: AutomationRuleMode,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    on_select: impl Fn(AutomationRuleMode) + Clone + 'static,
) -> impl IntoElement {
    let shared_locale = locale.shared();
    let modes = [
        AutomationRuleMode::Off,
        AutomationRuleMode::DraftOrAsk,
        AutomationRuleMode::Auto,
    ];

    let mut seg = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(theme.pill_track)
        .flex_shrink_0();

    for mode in modes {
        let active = current == mode;
        let cb = on_select.clone();
        let bg = if active {
            theme.surface_card
        } else {
            rgba(0x00000000).into()
        };
        let fg = if active {
            match mode {
                AutomationRuleMode::Auto => theme.success,
                AutomationRuleMode::DraftOrAsk => theme.fg,
                AutomationRuleMode::Off => theme.fg_muted,
            }
        } else {
            theme.fg_muted
        };
        let mut item = button()
            .on_press(move || cb(mode))
            .h(px(23.0))
            .px(px(9.0))
            .rounded(px(5.5))
            .items_center()
            .justify_center()
            .bg(bg)
            .transition_all()
            .duration(110.0)
            .ease_out()
            .child(
                text(automation_rule_mode_label(mode, shared_locale))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg),
            );
        if active {
            item = item.shadow_xs();
        }
        seg = seg.child(item);
    }

    let mut left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_1()
        .min_w(px(0.0))
        .child(
            text(label)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .truncate(),
        );
    if show_local_badge {
        left = left.child(muted_chip(
            locale.tr("Requires local", "需本地项目", "需本機專案"),
            theme,
        ));
    }

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left)
        .child(seg)
}

fn render_strictness_row(
    current: ReviewStrictness,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    on_select: impl Fn(ReviewStrictness) + Clone + 'static,
) -> impl IntoElement {
    let shared_locale = locale.shared();
    let options = [
        ReviewStrictness::Standard,
        ReviewStrictness::DeepMultiExpert,
    ];
    let mut seg = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(theme.pill_track)
        .flex_shrink_0();

    for opt in options {
        let active = current == opt;
        let cb = on_select.clone();
        let mut item = button()
            .on_press(move || cb(opt))
            .h(px(23.0))
            .px(px(9.0))
            .rounded(px(5.5))
            .items_center()
            .justify_center()
            .bg(if active {
                theme.surface_card
            } else {
                rgba(0x00000000).into()
            })
            .child(
                text(review_strictness_label(opt, shared_locale))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active { theme.fg } else { theme.fg_muted }),
            );
        if active {
            item = item.shadow_xs();
        }
        seg = seg.child(item);
    }

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            text(locale.tr("AI review depth", "AI 评审深度", "AI 評審深度"))
                .text_size(px(12.5))
                .text_color(theme.fg),
        )
        .child(seg)
}

fn render_option_pills_row<T: Copy + PartialEq + 'static>(
    label: &'static str,
    options: &[(T, &'static str)],
    current: T,
    theme: ForgeTheme,
    on_select: impl Fn(T) + Clone + 'static,
) -> impl IntoElement {
    let mut seg = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(theme.pill_track)
        .flex_shrink_0();

    for (val, text_label) in options {
        let val = *val;
        let active = current == val;
        let cb = on_select.clone();
        let mut item = button()
            .on_press(move || cb(val))
            .h(px(23.0))
            .px(px(9.0))
            .rounded(px(5.5))
            .items_center()
            .justify_center()
            .bg(if active {
                theme.surface_card
            } else {
                rgba(0x00000000).into()
            })
            .child(
                text(*text_label)
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active { theme.fg } else { theme.fg_muted }),
            );
        if active {
            item = item.shadow_xs();
        }
        seg = seg.child(item);
    }

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            text(label)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .truncate(),
        )
        .child(seg)
}

fn render_boolean_row(
    label: &'static str,
    checked: bool,
    theme: ForgeTheme,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            text(label)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .truncate(),
        )
        .child(toggle_switch(checked, theme, on_toggle))
}

fn render_activity_column(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let shared_locale = locale.shared();
    let active_filter = draft.activity_filter.get();
    let b_refresh = bridge.clone();

    let mut column = view().size_full().flex_col();

    // 1. Pending Steward Approvals Queue (only shown when actionable approvals exist)
    if !snap.steward_pending_offers.is_empty() {
        column = column.child(render_pending_approvals_section(
            &snap.steward_pending_offers,
            snap.steward_saving,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // 2. Automation Activity Header + Filter Strip
    let filtered_runs: Vec<&ForgeAutomationRun> = snap
        .steward_runs
        .iter()
        .filter(|run| active_filter.matches(run))
        .collect();

    let mut filter_bar = view()
        .w_full()
        .px(px(14.0))
        .pb(px(10.0))
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .gap(px(4.0));

    for filter in StewardActivityFilter::ALL {
        let is_active = active_filter == filter;
        let count = snap
            .steward_runs
            .iter()
            .filter(|run| filter.matches(run))
            .count();
        let label = if filter == StewardActivityFilter::All || count == 0 {
            filter.label(shared_locale).to_string()
        } else {
            format!("{} {count}", filter.label(shared_locale))
        };
        let bg = if is_active {
            theme.surface_card
        } else {
            rgba(0x00000000).into()
        };
        let hover = if is_active {
            theme.surface_card
        } else {
            theme.surface_hover
        };
        let fg = if is_active { theme.fg } else { theme.fg_muted };
        let mut chip = button()
            .on_press(move || draft.activity_filter.set(filter))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .items_center()
            .justify_center()
            .bg(bg)
            .transition_all()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(
                text(label)
                    .text_size(px(11.0))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg),
            );
        if is_active {
            chip = chip
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .shadow_xs();
        }
        filter_bar = filter_bar.child(chip);
    }

    let header = view()
        .w_full()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    text(locale.tr("Automation Activity", "自动化运行日志", "自動化執行紀錄"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(muted_chip(filtered_runs.len().to_string(), theme)),
        )
        .child(spinning_icon_btn(
            icons::refresh(),
            26.0,
            13.0,
            theme.fg_secondary,
            snap.steward_loading,
            snap.steward_loading,
            theme,
            move || b_refresh.send(ForgeHubCommand::RefreshSteward),
        ));

    let body: AnyElement = if filtered_runs.is_empty() {
        let (title, desc) = if snap.steward_runs.is_empty() {
            (
                locale.tr(
                    "No Runs Recorded Yet",
                    "暂无自动化运行记录",
                    "尚無自動化執行紀錄",
                ),
                locale.tr(
                    "Observed issues, PR reviews, and CI remediation runs will appear here in real time.",
                    "仓库管家监听到的议题分诊、PR 评审与 CI 自动修复记录会实时展示在此处。",
                    "倉庫管家監聽到的議題分診、PR 評審與 CI 自動修復紀錄會即時顯示於此。",
                ),
            )
        } else {
            (
                locale.tr(
                    "No Matching Runs",
                    "没有符合筛选条件的记录",
                    "沒有符合篩選條件的紀錄",
                ),
                locale.tr(
                    "Switch the filter above to inspect all automation activity.",
                    "切换上方筛选条件以查看全部自动化记录。",
                    "切換上方篩選條件以檢視全部自動化紀錄。",
                ),
            )
        };
        empty_state(icons::clock(), title, desc, theme).into_element()
    } else {
        let mut list = view().w_full().p(px(10.0)).flex_col().gap(px(8.0));

        for run in filtered_runs {
            list = list.child(render_run_row(
                run,
                snap.now_ms,
                locale,
                theme,
                bridge.clone(),
            ));
        }

        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(list)
            .into_element()
    };

    column.child(header).child(filter_bar).child(body)
}

fn render_pending_approvals_section(
    offers: &[StewardPendingOffer],
    busy: bool,
    locale: crate::bridge::ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let shared_locale = locale.shared();

    let mut section = view()
        .w_full()
        .flex_shrink_0()
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            text(locale.tr("Pending Approvals", "待审批队列", "待審批佇列"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(status_pill(
                            offers.len().to_string(),
                            theme.warning,
                            theme.dark,
                        )),
                ),
        );

    let mut list = view()
        .w_full()
        .px(px(10.0))
        .pb(px(10.0))
        .flex_col()
        .gap(px(8.0));

    for offer in offers.iter().take(5) {
        let kind_label = steward_offer_kind_label(&offer.kind, shared_locale);
        let kind_tone = steward_offer_kind_tone(&offer.kind);
        let kind_color = forge_tone_color(kind_tone, theme);
        let raw_action = offer
            .action_label
            .trim()
            .trim_end_matches('…')
            .trim_end_matches("...")
            .trim();
        let action_label = if raw_action.is_empty() {
            locale.tr("Approve", "批准执行", "核准執行").to_string()
        } else {
            raw_action.to_string()
        };

        let mut top_tags = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_wrap()
            .child(status_pill(kind_label, kind_color, theme.dark));

        if let Some(sha) = offer.head_sha.as_deref() {
            let short_sha: String = sha.chars().take(7).collect();
            top_tags = top_tags.child(muted_chip(short_sha, theme));
        }

        let mut action_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .pt(px(2.0));

        let mut links = view().flex_row().items_center().gap(px(4.0));
        if let Some(pr) = offer.linked_pr {
            let b_pr = bridge.clone();
            links = links.child(ghost_btn(
                format!("PR #{pr}"),
                Some(icons::git_pull_request()),
                false,
                false,
                theme,
                move || b_pr.send(ForgeHubCommand::OpenLinkedPr(pr)),
            ));
        } else if let Some(issue) = offer.linked_issue {
            let b_issue = bridge.clone();
            links = links.child(ghost_btn(
                format!("#{issue}"),
                Some(icons::circle_dot()),
                false,
                false,
                theme,
                move || b_issue.send(ForgeHubCommand::OpenLinkedIssue(issue)),
            ));
        }

        let bot_id = offer.bot_id.clone();
        let offer_id = offer.offer_id.clone();
        let b_accept = bridge.clone();
        let approve_btn: AnyElement = if offer.kind == "forge_ai_review_staged"
            && let Some(pr) = offer.linked_pr
        {
            let b_open = bridge.clone();
            secondary_btn(
                locale.tr("Inspect Drafts", "查看草稿", "檢視草稿"),
                Some(icons::eye()),
                busy,
                theme,
                move || b_open.send(ForgeHubCommand::OpenLinkedPr(pr)),
            )
            .into_element()
        } else {
            primary_btn(action_label, Some(icons::check()), busy, theme, move || {
                b_accept.send(ForgeHubCommand::AcceptStewardOffer {
                    bot_id: bot_id.clone(),
                    offer_id: offer_id.clone(),
                });
            })
            .into_element()
        };

        action_row = action_row.child(links).child(approve_btn);

        let desc = offer.description.trim();
        let desc_preview = if desc.chars().count() > 140 {
            let mut s: String = desc.chars().take(139).collect();
            s.push('…');
            s
        } else {
            desc.to_string()
        };

        let mut card = view()
            .w_full()
            .p(px(11.0))
            .rounded(px(9.0))
            .bg(theme.surface_card)
            .border(px(1.0))
            .border_color(with_alpha(kind_color, if theme.dark { 0.35 } else { 0.28 }))
            .flex_col()
            .gap(px(5.0))
            .child(top_tags)
            .child(
                text(offer.title.clone())
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );

        if !desc_preview.is_empty() {
            card = card.child(
                text(desc_preview)
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(theme.fg_secondary),
            );
        }

        card = card.child(action_row);
        list = list.child(card);
    }

    section = section.child(list);
    section
}

fn render_run_row(
    run: &ForgeAutomationRun,
    now_ms: i64,
    locale: crate::bridge::ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let shared_locale = locale.shared();
    let status_tone = automation_run_status_tone(run.status);
    let status_color = forge_tone_color(status_tone, theme);
    let event_label = automation_event_kind_label(&run.event_kind, shared_locale);
    let decision_label = automation_policy_decision_label(run.policy_decision, shared_locale);
    let rel_time = format_relative_time(run.created_at_ms, now_ms, locale);
    let (linked_pr, linked_issue) =
        parse_automation_entity_target(&run.entity_kind, &run.entity_ref);
    let linked_session = run.linked_session_id.clone();

    let mut meta_parts = vec![decision_label.to_string()];
    if let Some(actor) = run.actor_login.as_deref().filter(|s| !s.is_empty()) {
        meta_parts.push(format!("@{actor}"));
    }
    if run.tokens_used > 0 {
        meta_parts.push(format!("{} tok", format_compact_tokens(run.tokens_used)));
    }
    if run.estimated_cost_micro_usd > 0 {
        meta_parts.push(format_micro_usd(run.estimated_cost_micro_usd));
    }
    if !rel_time.is_empty() {
        meta_parts.push(rel_time);
    }

    let status_bg = with_alpha(status_color, if theme.dark { 0.16 } else { 0.11 });

    let mut card = view()
        .w_full()
        .p(px(11.0))
        .rounded(px(9.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(5.0))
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
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            text(event_label)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(run.entity_ref.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .h(px(20.0))
                        .px(px(7.0))
                        .rounded_full()
                        .bg(status_bg)
                        .flex_row()
                        .items_center()
                        .gap(px(4.5))
                        .flex_shrink_0()
                        .child(view().size(px(5.5)).rounded_full().bg(status_color))
                        .child(
                            text(automation_run_status_label(run.status, shared_locale))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(status_color),
                        ),
                ),
        )
        .child(
            text(meta_parts.join(" · "))
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if let Some(summary) = run.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        let trimmed = summary.trim();
        let preview = if trimmed.chars().count() > 160 {
            let mut s: String = trimmed.chars().take(159).collect();
            s.push('…');
            s
        } else {
            trimmed.to_string()
        };
        card = card.child(
            text(preview)
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(theme.fg_secondary),
        );
    }

    if linked_pr.is_some() || linked_issue.is_some() || linked_session.is_some() {
        let mut links_row = view()
            .w_full()
            .pt(px(2.0))
            .flex_row()
            .items_center()
            .gap(px(4.0));

        if let Some(pr) = linked_pr {
            let b_pr = bridge.clone();
            links_row = links_row.child(ghost_btn(
                format!("PR #{pr}"),
                Some(icons::git_pull_request()),
                false,
                false,
                theme,
                move || b_pr.send(ForgeHubCommand::OpenLinkedPr(pr)),
            ));
        } else if let Some(issue) = linked_issue {
            let b_issue = bridge.clone();
            links_row = links_row.child(ghost_btn(
                format!("#{issue}"),
                Some(icons::circle_dot()),
                false,
                false,
                theme,
                move || b_issue.send(ForgeHubCommand::OpenLinkedIssue(issue)),
            ));
        }

        if let Some(sid) = linked_session {
            let b_sess = bridge;
            links_row = links_row.child(ghost_btn(
                locale.tr("Open Session", "打开会话", "開啟會話"),
                Some(icons::terminal()),
                false,
                false,
                theme,
                move || b_sess.send(ForgeHubCommand::OpenLinkedSession(sid.clone())),
            ));
        }

        card = card.child(links_row);
    }

    card
}
