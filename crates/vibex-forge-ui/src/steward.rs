//! Repo Steward binding, automation policy editor, health/budget bar, and live
//! audit run stream for the desktop NSH Repo Hub.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    AutomationRuleMode, BotId, ForgeAutomationRun, RepoAutomationPolicy, RepoStewardBinding,
    ReviewStrictness,
};
use vibex_ui::{
    StewardPolicyPreset, StewardPolicyRuleKey, StewardRuleGroup, automation_event_kind_label,
    automation_policy_decision_label, automation_rule_mode_label, automation_run_status_label,
    automation_run_status_tone, format_micro_usd, parse_automation_entity_target,
    project_steward_status, review_strictness_label,
};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot},
    controls::{
        danger_btn, empty_state, forge_tone_color, format_relative_time, ghost_btn, muted_chip,
        primary_btn, secondary_btn, spinning_icon_btn, status_pill, toggle_switch,
    },
    icons,
    theme::{ForgeTheme, with_alpha},
};

const DEFAULT_POLL_SECS: u32 = 120;
const DEFAULT_BUDGET_MICRO_USD: Option<u64> = Some(10_000_000);
const DEFAULT_MAX_WORKERS: u32 = 2;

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

/// Renders the full-width Repo Steward Automation Console (config + policy on
/// the left, live `forge_automation_runs` audit log on the right).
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
    let right_pane = render_activity_column(snap, theme, bridge);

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
                .child(left_pane),
        )
        .child(
            view()
                .w(px(372.0))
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
    let bound_bot_name = binding.and_then(|b| {
        snap.steward_bots
            .iter()
            .find(|opt| opt.id == b.bot_id)
            .map(|opt| opt.name.as_str())
    });
    let summary = project_steward_status(
        binding,
        bound_bot_name,
        &snap.steward_runs,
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
        .max_w(px(760.0))
        .px(px(24.0))
        .py(px(20.0))
        .flex_col()
        .gap(px(16.0));

    // 1. Health & Budget Overview Card
    content = content.child(render_health_card(
        &repo_name,
        &summary,
        binding,
        confirm_unbind,
        saving,
        theme,
        locale,
        bridge.clone(),
        draft,
    ));

    // 2. Primary Steward Bot Selection Card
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

    // 3. Policy Presets & Rule Matrix Card
    content = content.child(render_policy_card(
        &draft_policy,
        active_preset,
        !also_grant,
        poll_secs,
        daily_budget,
        max_workers,
        theme,
        locale,
        draft,
    ));

    // 4. Save / Reset Action Bar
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

    scroll().flex_1().size_full().child(content)
}

#[allow(clippy::too_many_arguments)]
fn render_health_card(
    repo_name: &str,
    summary: &vibex_ui::StewardStatusSummary,
    binding: Option<&RepoStewardBinding>,
    confirm_unbind: bool,
    saving: bool,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    bridge: Arc<ForgeHubBridge>,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let tone_color = forge_tone_color(summary.status_tone, theme);

    let mut header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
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
                            summary.status_label.clone(),
                            tone_color,
                            theme.dark,
                        ))
                        .child(if summary.remote_only {
                            muted_chip(locale.tr("Remote-only", "仅远程模式", "僅遠端模式"), theme)
                                .into_element()
                        } else {
                            view().into_element()
                        }),
                )
                .child(
                    text(repo_name.to_string())
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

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

        let metrics_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(18.0))
            .child(metric_cell(
                locale.tr("Today's Runs", "今日运行", "今日執行"),
                summary.today_run_count.to_string(),
                theme,
            ))
            .child(metric_cell(
                locale.tr("Daily Spend", "今日消耗", "今日消耗"),
                summary.budget_label.clone(),
                theme,
            ))
            .child(metric_cell(
                locale.tr("Poll Interval", "轮询周期", "輪詢週期"),
                format!("{}s", binding.poll_interval_secs),
                theme,
            ))
            .child(metric_cell(
                locale.tr("Workers", "并发数", "併發數"),
                binding.max_concurrent_workers.to_string(),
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
    }

    card
}

fn metric_cell(label: &'static str, value: String, theme: ForgeTheme) -> impl IntoElement {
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
                .text_color(theme.fg),
        )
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

            let mut chip = button()
                .on_press(move || {
                    draft.selected_bot_id.set(Some(bot_id.clone()));
                })
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .h(px(34.0))
                .px(px(11.0))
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
                .child(svg(icons::bot()).size(px(14.0)).text_color(if is_selected {
                    theme.primary
                } else {
                    theme.fg_muted
                }))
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

#[allow(clippy::too_many_arguments)]
fn render_policy_card(
    policy: &RepoAutomationPolicy,
    active_preset: Option<StewardPolicyPreset>,
    remote_only: bool,
    poll_interval_secs: u32,
    daily_budget_micro_usd: Option<u64>,
    max_concurrent_workers: u32,
    theme: ForgeTheme,
    locale: crate::bridge::ForgeHubLocale,
    draft: StewardDraftSignals,
) -> impl IntoElement {
    let shared_locale = locale.shared();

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
        );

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
) -> impl IntoElement {
    let locale = snap.locale;
    let b_refresh = bridge.clone();

    let header = view()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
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
                .child(muted_chip(snap.steward_runs.len().to_string(), theme)),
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

    let body: AnyElement = if snap.steward_runs.is_empty() {
        empty_state(
            icons::clock(),
            locale.tr("No Runs Recorded Yet", "暂无自动化运行记录", "尚無自動化執行紀錄"),
            locale.tr(
                "Observed issues, PR reviews, and CI remediation runs will appear here in real time.",
                "仓库管家监听到的议题分诊、PR 评审与 CI 自动修复记录会实时展示在此处。",
                "倉庫管家監聽到的議題分診、PR 評審與 CI 自動修復紀錄會即時顯示於此。",
            ),
            theme,
        )
        .into_element()
    } else {
        let mut list = view().w_full().p(px(10.0)).flex_col().gap(px(8.0));

        for run in &snap.steward_runs {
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

    view().size_full().flex_col().child(header).child(body)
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
    let clickable = linked_pr.is_some() || linked_issue.is_some();

    let mut meta_parts = vec![decision_label.to_string()];
    if let Some(actor) = run.actor_login.as_deref().filter(|s| !s.is_empty()) {
        meta_parts.push(format!("@{actor}"));
    }
    if run.estimated_cost_micro_usd > 0 {
        meta_parts.push(format_micro_usd(run.estimated_cost_micro_usd));
    }
    if !rel_time.is_empty() {
        meta_parts.push(rel_time);
    }

    let hover_bg = if clickable {
        theme.surface_hover
    } else {
        theme.surface_card
    };
    let status_bg = with_alpha(status_color, if theme.dark { 0.16 } else { 0.11 });

    let mut card = button()
        .disabled(!clickable)
        .on_press(move || {
            if let Some(pr) = linked_pr {
                bridge.send(ForgeHubCommand::OpenLinkedPr(pr));
            } else if let Some(issue) = linked_issue {
                bridge.send(ForgeHubCommand::OpenLinkedIssue(issue));
            }
        })
        .w_full()
        .p(px(11.0))
        .rounded(px(9.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(5.0))
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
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

    card
}
