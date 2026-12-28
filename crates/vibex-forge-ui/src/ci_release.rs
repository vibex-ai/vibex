//! Detail panes for CI Runs, Releases, and Projects V2 Kanban Boards.

use std::collections::HashSet;
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    CheckRollupState, CiFailureClassification, CiTriageOutcome, ForgeCiJob, ForgeEntityKind,
    ForgeReleaseDetail, ForgeRepoRef, ForgeWorkflowRun,
};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubLocale, ForgeHubSnapshot},
    controls::{
        check_state_color, check_state_icon, check_state_label, empty_state, format_byte_size,
        format_duration_ms, format_elapsed_ms, format_relative_time, ghost_btn, icon_btn,
        markdown_view, muted_chip, primary_btn, secondary_btn, status_pill, user_avatar,
    },
    icons,
    pr_detail::render_redacted_log_card,
    theme::{ForgeTheme, with_alpha},
};

/// Matches the M6 runtime stuck-CI patrol threshold (90 minutes).
pub(crate) const STUCK_CI_RUN_THRESHOLD_MS: i64 = 90 * 60 * 1000;

/// Returns elapsed minutes if a pending/in-progress CI run has exceeded the stuck threshold.
pub(crate) fn stuck_ci_elapsed_minutes(run: &ForgeWorkflowRun, now_ms: i64) -> Option<i64> {
    if run.status != CheckRollupState::Pending
        || run.created_at_ms <= 0
        || now_ms <= run.created_at_ms
    {
        return None;
    }
    let elapsed_ms = now_ms.saturating_sub(run.created_at_ms);
    (elapsed_ms >= STUCK_CI_RUN_THRESHOLD_MS).then_some(elapsed_ms / 60_000)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CiJobFilter {
    #[default]
    All,
    Failing,
    Passing,
    Running,
}

#[derive(Clone, Copy)]
pub struct CiDetailSignals {
    pub toggled_job_ids: Signal<HashSet<u64>>,
    pub job_filter: Signal<CiJobFilter>,
}

impl CiDetailSignals {
    pub fn new() -> Self {
        Self {
            toggled_job_ids: signal(HashSet::new()),
            job_filter: signal(CiJobFilter::All),
        }
    }

    pub fn reset_for_run(&self) {
        self.toggled_job_ids.set(HashSet::new());
        self.job_filter.set(CiJobFilter::All);
    }
}

impl Default for CiDetailSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
pub struct ReleaseDetailSignals {
    pub asset_filter: Signal<String>,
}

impl ReleaseDetailSignals {
    pub fn new() -> Self {
        Self {
            asset_filter: signal(String::new()),
        }
    }

    pub fn reset_for_release(&self) {
        self.asset_filter.set(String::new());
    }
}

impl Default for ReleaseDetailSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
pub struct ProjectsBoardSignals {
    pub search_filter: Signal<String>,
    pub adding_draft: Signal<bool>,
    pub draft_title: Signal<String>,
    pub draft_body: Signal<String>,
    pub draft_column_opt: Signal<Option<String>>,
    pub moving_item_id: Signal<Option<String>>,
}

impl ProjectsBoardSignals {
    pub fn new() -> Self {
        Self {
            search_filter: signal(String::new()),
            adding_draft: signal(false),
            draft_title: signal(String::new()),
            draft_body: signal(String::new()),
            draft_column_opt: signal(None),
            moving_item_id: signal(None),
        }
    }

    pub fn reset_for_board(&self) {
        self.search_filter.set(String::new());
        self.adding_draft.set(false);
        self.draft_title.set(String::new());
        self.draft_body.set(String::new());
        self.draft_column_opt.set(None);
        self.moving_item_id.set(None);
    }
}

impl Default for ProjectsBoardSignals {
    fn default() -> Self {
        Self::new()
    }
}

/// Detail stage for CI Runs — renders workflow metadata, interactive job/step
/// breakdown, quick job filtering, actions, and redacted failure logs.
pub fn render_ci_detail(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: CiDetailSignals,
) -> AnyElement {
    let locale = snap.locale;
    let selected_run = snap
        .selected_ci_run_id
        .and_then(|id| snap.ci_runs.iter().find(|r| r.run_id == id))
        .or_else(|| snap.ci_runs.first());

    let Some(run) = selected_run else {
        if let Some(tail) = snap.selected_log_tail.as_ref() {
            return scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(
                    view().w_full().flex_col().items_center().child(
                        view()
                            .w_full()
                            .max_w(px(1080.0))
                            .p(px(24.0))
                            .child(render_redacted_log_card(tail, locale, theme)),
                    ),
                )
                .into_element();
        }
        if snap.loading {
            return render_generic_detail_skeleton(
                locale.tr(
                    "Loading workflow runs",
                    "正在加载 CI 运行记录",
                    "正在載入 CI 執行紀錄",
                ),
                theme,
            );
        }
        let empty = empty_state(
            icons::play_circle(),
            locale.tr("No CI Run Selected", "尚未选择 CI 运行", "尚未選擇 CI 執行"),
            locale.tr(
                "Select a workflow run on the left to inspect jobs, rerun failed tasks, or view redacted logs.",
                "在左侧选择一条工作流运行记录，即可查看任务步骤、重跑失败任务或查阅脱敏日志。",
                "在左側選擇一條工作流執行紀錄，即可檢視任務步驟、重跑失敗任務或查閱脫敏日誌。",
            ),
            theme,
        );
        let can_dispatch_workflow =
            snap.capabilities.ci_runs && !snap.all_projects_scope && snap.repo.is_some();
        if !can_dispatch_workflow {
            return empty.into_element();
        }
        let b_dispatch = bridge.clone();
        return view()
            .flex_1()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(empty)
            .child(secondary_btn(
                locale.tr("Run Workflow", "手动触发", "手動觸發"),
                Some(icons::play_circle()),
                snap.busy_action,
                theme,
                move || b_dispatch.send(ForgeHubCommand::OpenDispatchWorkflowModal),
            ))
            .into_element();
    };

    let run_id = run.run_id;
    let failed = run.status == CheckRollupState::Failing;
    let pending = run.status == CheckRollupState::Pending;
    let stuck_mins = stuck_ci_elapsed_minutes(run, snap.now_ms);
    let can_dispatch_workflow =
        snap.capabilities.ci_runs && !snap.all_projects_scope && snap.repo.is_some();
    let short_sha: String = run.head_sha.chars().take(8).collect();
    let rel_time = format_relative_time(run.updated_at_ms, snap.now_ms, locale);
    let run_duration = if !pending {
        format_duration_ms(run.created_at_ms, run.updated_at_ms)
    } else {
        None
    };
    let title = if run.display_title.trim().is_empty() {
        run.workflow_name.clone()
    } else {
        run.display_title.clone()
    };

    let mut actions = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .flex_shrink_0();

    if pending {
        let repo_cancel = run.repo.clone();
        let b_cancel = bridge.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Cancel Run", "取消运行", "取消執行"),
            Some(icons::x_circle()),
            snap.busy_action,
            theme,
            move || {
                b_cancel.send(ForgeHubCommand::CancelCiRun {
                    run_id,
                    repo: Some(repo_cancel.clone()),
                });
            },
        ));
    }

    if failed {
        let repo_fix = run.repo.clone();
        let repo_triage = run.repo.clone();
        let repo_log = run.repo.clone();
        let repo_rerun = run.repo.clone();
        let b_fix = bridge.clone();
        let b_triage = bridge.clone();
        let b_log = bridge.clone();
        let b_rerun = bridge.clone();
        actions = actions
            .child(primary_btn(
                locale.tr("Fix with Agent", "让 Agent 修复", "讓 Agent 修復"),
                Some(icons::sparkles()),
                snap.busy_action,
                theme,
                move || {
                    b_fix.send(ForgeHubCommand::LoadFailedCiLog {
                        run_id,
                        repo: Some(repo_fix.clone()),
                        send_to_agent: true,
                    });
                },
            ))
            .child(secondary_btn(
                locale.tr("Triage Flake", "分诊 CI", "分診 CI"),
                Some(icons::shield_alert()),
                snap.busy_action || snap.ci_triage_running,
                theme,
                move || {
                    b_triage.send(ForgeHubCommand::TriageCiRun {
                        run_id,
                        repo: Some(repo_triage.clone()),
                    });
                },
            ))
            .child(secondary_btn(
                locale.tr("Inspect Log", "失败日志", "失敗日誌"),
                Some(icons::terminal()),
                snap.busy_action || snap.log_loading,
                theme,
                move || {
                    b_log.send(ForgeHubCommand::LoadFailedCiLog {
                        run_id,
                        repo: Some(repo_log.clone()),
                        send_to_agent: false,
                    });
                },
            ))
            .child(secondary_btn(
                locale.tr("Rerun Failed", "重跑失败", "重跑失敗"),
                Some(icons::refresh()),
                snap.busy_action,
                theme,
                move || {
                    b_rerun.send(ForgeHubCommand::RerunCiRun {
                        run_id,
                        repo: Some(repo_rerun.clone()),
                    });
                },
            ));
    }

    if can_dispatch_workflow {
        let b_dispatch = bridge.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Run Workflow", "手动触发", "手動觸發"),
            Some(icons::play_circle()),
            snap.busy_action,
            theme,
            move || b_dispatch.send(ForgeHubCommand::OpenDispatchWorkflowModal),
        ));
    }

    if !run.html_url.is_empty() {
        let url = run.html_url.clone();
        let b_open = bridge.clone();
        if failed {
            actions = actions.child(icon_btn(
                icons::external_link(),
                28.0,
                14.0,
                theme.fg_secondary,
                Some(theme.surface_subtle),
                false,
                theme,
                move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
            ));
        } else {
            actions = actions.child(secondary_btn(
                locale.tr("Browser", "浏览器打开", "瀏覽器開啟"),
                Some(icons::external_link()),
                false,
                theme,
                move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
            ));
        }
    }

    let mut meta_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(status_pill(
            check_state_label(run.status, locale),
            check_state_color(run.status, theme),
            theme.dark,
        ));

    if let Some(mins) = stuck_mins {
        meta_row = meta_row.child(status_pill(
            locale.tr_fmt(
                "Stuck · {mins}m",
                "疑似卡死 · {mins} 分钟",
                "疑似卡死 · {mins} 分鐘",
                &[("mins", mins.to_string())],
            ),
            theme.warning,
            theme.dark,
        ));
    }

    meta_row = meta_row
        .child(muted_chip(run.head_branch.clone(), theme))
        .child(muted_chip(short_sha, theme))
        .child(muted_chip(run.event.clone(), theme));

    if let Some(dur) = run_duration {
        meta_row = meta_row.child(muted_chip(dur, theme));
    }
    if !rel_time.is_empty() {
        meta_row = meta_row.child(
            text(rel_time)
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );
    }

    let header = view()
        .w_full()
        .flex_shrink_0()
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .items_center()
        .child(
            view()
                .w_full()
                .max_w(px(1080.0))
                .px(px(24.0))
                .py(px(18.0))
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(title)
                                        .text_size(px(18.0))
                                        .line_height(px(24.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                )
                                .child(
                                    text(locale.tr_fmt(
                                        "{workflow} · Run #{id}",
                                        "{workflow} · 运行 #{id}",
                                        "{workflow} · 執行 #{id}",
                                        &[
                                            ("workflow", run.workflow_name.clone()),
                                            ("id", run_id.to_string()),
                                        ],
                                    ))
                                    .text_size(px(12.5))
                                    .text_color(theme.fg_muted),
                                ),
                        )
                        .child(actions),
                )
                .child(meta_row),
        );

    let mut body = view()
        .w_full()
        .max_w(px(1080.0))
        .px(px(24.0))
        .py(px(20.0))
        .flex_col()
        .gap(px(16.0));

    if let Some(mins) = stuck_mins {
        let repo_cancel = run.repo.clone();
        let b_cancel = bridge.clone();
        body = body.child(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(13.0))
                .rounded(px(12.0))
                .bg(with_alpha(theme.warning, if theme.dark { 0.14 } else { 0.08 }))
                .border(px(1.0))
                .border_color(with_alpha(theme.warning, if theme.dark { 0.38 } else { 0.28 }))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .child(
                            svg(icons::alert_circle())
                                .mt(px(1.5))
                                .size(px(15.5))
                                .flex_shrink_0()
                                .text_color(theme.warning),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(locale.tr_fmt(
                                        "Workflow run appears stuck ({mins} min elapsed)",
                                        "工作流运行疑似卡死（已持续 {mins} 分钟）",
                                        "工作流執行疑似卡死（已持續 {mins} 分鐘）",
                                        &[("mins", mins.to_string())],
                                    ))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    text(locale.tr(
                                        "This run exceeded the 90-minute patrol threshold. Cancel it to free runner capacity or re-dispatch cleanly.",
                                        "该运行已超过 90 分钟巡检阈值，可一键取消以释放 Runner 或重新触发。",
                                        "該執行已超過 90 分鐘巡檢閾值，可一鍵取消以釋放 Runner 或重新觸發。",
                                    ))
                                    .text_size(px(12.0))
                                    .line_height(px(17.5))
                                    .text_color(theme.fg_secondary),
                                ),
                        ),
                )
                .child(secondary_btn(
                    locale.tr("Cancel Run", "取消运行", "取消執行"),
                    Some(icons::x_circle()),
                    snap.busy_action,
                    theme,
                    move || {
                        b_cancel.send(ForgeHubCommand::CancelCiRun {
                            run_id,
                            repo: Some(repo_cancel.clone()),
                        });
                    },
                )),
        );
    }

    // Inline CI Flake Triage Card
    if snap.ci_triage_running {
        body = body.child(
            view()
                .w_full()
                .px(px(18.0))
                .py(px(14.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(view().size(px(7.0)).rounded_full().bg(theme.info))
                .child(
                    text(locale.tr(
                        "Analyzing CI failure logs and check annotations",
                        "正在分析 CI 失败日志与 Check 注释",
                        "正在分析 CI 失敗日誌與 Check 註解",
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                ),
        );
    } else if let Some(triage) = snap
        .selected_ci_triage
        .as_ref()
        .filter(|t| t.run_id == run_id)
    {
        body = body.child(render_ci_triage_card(
            triage,
            &run.repo,
            snap,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // Jobs & Steps Breakdown section
    if snap.jobs_loading && snap.selected_ci_jobs.is_empty() {
        body = body.child(render_ci_jobs_skeleton(locale, theme));
    } else if !snap.selected_ci_jobs.is_empty() {
        body = body.child(render_ci_jobs_section(
            &snap.selected_ci_jobs,
            locale,
            theme,
            bridge.clone(),
            signals,
        ));
    }

    // Redacted failed log tail section
    if let Some(tail) = snap
        .selected_log_tail
        .as_ref()
        .filter(|t| t.run_id == run_id)
    {
        body = body.child(render_redacted_log_card(tail, locale, theme));
    } else if snap.log_loading {
        body = body.child(
            view()
                .w_full()
                .p(px(20.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().size(px(6.5)).rounded_full().bg(theme.info))
                        .child(
                            text(locale.tr(
                                "Loading redacted failure log",
                                "正在拉取脱敏失败日志",
                                "正在拉取脫敏失敗日誌",
                            ))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(10.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.55)),
                )
                .child(
                    view()
                        .w_full()
                        .max_w(px(460.0))
                        .h(px(10.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.45)),
                )
                .child(
                    view()
                        .w_full()
                        .max_w(px(340.0))
                        .h(px(10.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.40)),
                ),
        );
    } else if failed {
        body = body.child(
            view()
                .w_full()
                .px(px(18.0))
                .py(px(16.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(locale.tr(
                                "Redacted failure log available on demand",
                                "可按需拉取脱敏失败日志",
                                "可按需拉取脫敏失敗日誌",
                            ))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Click \"Inspect Log\" to view secret-scrubbed failure output, or send it directly to an Agent.",
                                "点击「失败日志」查看脱敏后的错误输出，或直接交给 Agent 自动定位修复。",
                                "點擊「失敗日誌」檢視脫敏後的錯誤輸出，或直接交給 Agent 自動定位修復。",
                            ))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                        ),
                ),
        );
    } else if snap.selected_ci_jobs.is_empty() && !snap.jobs_loading {
        body = body.child(
            view()
                .w_full()
                .p(px(20.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .child(
                    text(locale.tr(
                        "All jobs in this workflow run completed without failure logs.",
                        "本次工作流运行无失败日志记录。",
                        "本次工作流執行無失敗日誌紀錄。",
                    ))
                    .text_size(px(13.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(view().w_full().flex_col().items_center().child(body)),
        )
        .into_element()
}

fn render_ci_triage_card(
    triage: &CiTriageOutcome,
    repo: &ForgeRepoRef,
    snap: &ForgeHubSnapshot,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let (badge_label, accent) = match triage.classification {
        CiFailureClassification::TransientFlake => (
            locale.tr("Transient Flake", "瞬态抖动", "瞬態抖動"),
            theme.warning,
        ),
        CiFailureClassification::CodeRegression => (
            locale.tr("Code Regression", "代码回归", "程式碼回歸"),
            theme.danger,
        ),
        CiFailureClassification::PermissionOrConfig => (
            locale.tr("Permission / Config", "权限或配置错误", "權限或設定錯誤"),
            theme.danger,
        ),
        CiFailureClassification::Unknown => (
            locale.tr("Unclassified", "未分类失败", "未分類失敗"),
            theme.fg_muted,
        ),
    };

    let run_id = triage.run_id;
    let mut header_left = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(status_pill(badge_label, accent, theme.dark))
        .child(muted_chip(
            locale.tr_fmt(
                "Flake reruns: {count}/2",
                "抖动重跑：{count}/2",
                "抖動重跑：{count}/2",
                &[("count", triage.flake_rerun_count.to_string())],
            ),
            theme,
        ));

    if triage.is_default_branch {
        header_left = header_left.child(muted_chip(
            locale.tr("Default Branch", "默认分支", "預設分支"),
            theme,
        ));
    }

    let mut header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(header_left);

    match triage.classification {
        CiFailureClassification::TransientFlake => {
            let repo_rerun = repo.clone();
            let b_rerun = bridge.clone();
            header_row = header_row.child(secondary_btn(
                locale.tr("Rerun Failed", "重跑失败", "重跑失敗"),
                Some(icons::refresh()),
                snap.busy_action,
                theme,
                move || {
                    b_rerun.send(ForgeHubCommand::RerunCiRun {
                        run_id,
                        repo: Some(repo_rerun.clone()),
                    });
                },
            ));
        }
        CiFailureClassification::CodeRegression => {
            let repo_fix = repo.clone();
            let b_fix = bridge.clone();
            header_row = header_row.child(primary_btn(
                locale.tr("Fix with Agent", "让 Agent 修复", "讓 Agent 修復"),
                Some(icons::sparkles()),
                snap.busy_action,
                theme,
                move || {
                    b_fix.send(ForgeHubCommand::LoadFailedCiLog {
                        run_id,
                        repo: Some(repo_fix.clone()),
                        send_to_agent: true,
                    });
                },
            ));
        }
        CiFailureClassification::PermissionOrConfig | CiFailureClassification::Unknown => {}
    }

    let mut card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(with_alpha(accent, if theme.dark { 0.42 } else { 0.30 }))
        .flex_col()
        .gap(px(10.0))
        .child(header_row)
        .child(
            text(triage.summary.clone())
                .text_size(px(13.0))
                .line_height(px(19.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );

    if !triage.confidence_reason.trim().is_empty() {
        card = card.child(
            text(triage.confidence_reason.clone())
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(theme.fg_secondary),
        );
    }

    if !triage.failure_categories.is_empty() {
        let mut cat_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0));
        for cat in triage.failure_categories.iter().take(6) {
            if !cat.trim().is_empty() {
                cat_row = cat_row.child(muted_chip(cat.clone(), theme));
            }
        }
        card = card.child(cat_row);
    }

    if triage.classification == CiFailureClassification::TransientFlake
        && triage.flake_rerun_count >= 2
    {
        card = card.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(with_alpha(
                    theme.warning,
                    if theme.dark { 0.14 } else { 0.08 },
                ))
                .border(px(1.0))
                .border_color(with_alpha(
                    theme.warning,
                    if theme.dark { 0.34 } else { 0.24 },
                ))
                .child(
                    text(locale.tr(
                        "Automatic flake retry cap (2/2) reached. Inspect logs or hand off to an Agent; manual rerun remains available.",
                        "已达到自动抖动重跑上限（2/2），建议查阅日志或交由 Agent 排查；仍可手动触发重跑。",
                        "已達到自動抖動重跑上限（2/2），建議查閱日誌或交由 Agent 排查；仍可手動觸發重跑。",
                    ))
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(theme.fg_secondary),
                ),
        );
    } else if triage.classification == CiFailureClassification::PermissionOrConfig {
        card = card.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(with_alpha(
                    theme.danger,
                    if theme.dark { 0.14 } else { 0.08 },
                ))
                .border(px(1.0))
                .border_color(with_alpha(
                    theme.danger,
                    if theme.dark { 0.34 } else { 0.24 },
                ))
                .child(
                    text(locale.tr(
                        "Runner billing, quota, secret, or token permission issue detected — owner action is required before rerunning.",
                        "检测到 Runner 计费、配额、密钥或权限配置问题，请由仓库管理员处理后再重跑。",
                        "偵測到 Runner 計費、配額、金鑰或權限設定問題，請由倉庫管理員處理後再重跑。",
                    ))
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(theme.fg_secondary),
                ),
        );
    }

    if !triage.annotations.is_empty() {
        let code_px = snap.appearance.code_font_base_px().min(12.0);
        let code_family = snap
            .appearance
            .code_font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| SharedString::from(f.to_string()));

        let mut ann_list = view()
            .w_full()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.surface_subtle)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .flex_col()
            .gap(px(6.0));

        for ann in triage.annotations.iter().take(5) {
            let loc = if ann.start_line > 0 {
                format!("{}:{}", ann.path, ann.start_line)
            } else {
                ann.path.clone()
            };
            let line_text = if loc.trim().is_empty() {
                ann.message.clone()
            } else {
                format!("{loc} · {}", ann.message)
            };
            let mut row = text(line_text)
                .text_size(px(code_px))
                .line_height(px(code_px * 1.45))
                .text_color(theme.fg_secondary);
            if let Some(ref fam) = code_family {
                row = row.font_family(fam.clone());
            }
            ann_list = ann_list.child(row);
        }
        card = card.child(ann_list);
    }

    card
}

fn render_ci_jobs_skeleton(
    locale: crate::bridge::ForgeHubLocale,
    theme: ForgeTheme,
) -> impl IntoElement {
    let mut card = view()
        .w_full()
        .p(px(18.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().size(px(6.5)).rounded_full().bg(theme.info))
                .child(
                    text(locale.tr(
                        "Loading workflow jobs",
                        "正在加载任务与步骤状态",
                        "正在載入任務與步驟狀態",
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                ),
        );

    for width in [280.0_f32, 220.0, 250.0] {
        card = card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .size(px(14.0))
                                .rounded_full()
                                .bg(with_alpha(theme.border_strong, 0.45)),
                        )
                        .child(
                            view()
                                .w(px(width))
                                .h(px(11.0))
                                .rounded(px(4.0))
                                .bg(with_alpha(theme.border, 0.55)),
                        ),
                )
                .child(
                    view()
                        .w(px(46.0))
                        .h(px(10.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.40)),
                ),
        );
    }
    card
}

fn render_ci_jobs_section(
    jobs: &[ForgeCiJob],
    locale: crate::bridge::ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: CiDetailSignals,
) -> impl IntoElement {
    let passed = jobs
        .iter()
        .filter(|j| j.state == CheckRollupState::Passing)
        .count();
    let failed = jobs
        .iter()
        .filter(|j| j.state == CheckRollupState::Failing)
        .count();
    let running = jobs
        .iter()
        .filter(|j| j.state == CheckRollupState::Pending)
        .count();

    let active_filter = signals.job_filter.get();
    let toggled = signals.toggled_job_ids.get();

    let mut summary_pills = view().flex_row().items_center().flex_wrap().gap(px(4.0));

    let filter_defs = [
        (
            CiJobFilter::All,
            locale.tr_fmt(
                "All ({n})",
                "全部 ({n})",
                "全部 ({n})",
                &[("n", jobs.len().to_string())],
            ),
            theme.fg_secondary,
        ),
        (
            CiJobFilter::Failing,
            locale.tr_fmt(
                "Failed ({n})",
                "失败 ({n})",
                "失敗 ({n})",
                &[("n", failed.to_string())],
            ),
            theme.danger,
        ),
        (
            CiJobFilter::Passing,
            locale.tr_fmt(
                "Passed ({n})",
                "通过 ({n})",
                "通過 ({n})",
                &[("n", passed.to_string())],
            ),
            theme.success,
        ),
        (
            CiJobFilter::Running,
            locale.tr_fmt(
                "Running ({n})",
                "运行中 ({n})",
                "執行中 ({n})",
                &[("n", running.to_string())],
            ),
            theme.warning,
        ),
    ];

    // Show filter pills whenever there is more than 1 job and at least 2 states
    let non_zero_states =
        usize::from(failed > 0) + usize::from(passed > 0) + usize::from(running > 0);
    if jobs.len() > 1 && non_zero_states > 1 {
        for (flt, label, accent) in filter_defs {
            let count_zero = match flt {
                CiJobFilter::All => false,
                CiJobFilter::Failing => failed == 0,
                CiJobFilter::Passing => passed == 0,
                CiJobFilter::Running => running == 0,
            };
            if count_zero {
                continue;
            }
            let active = active_filter == flt;
            summary_pills = summary_pills.child(
                button()
                    .on_press(move || signals.job_filter.set(flt))
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .items_center()
                    .justify_center()
                    .bg(if active {
                        with_alpha(accent, if theme.dark { 0.20 } else { 0.13 })
                    } else {
                        rgba(0x00000000).into()
                    })
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(label)
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active { accent } else { theme.fg_muted }),
                    ),
            );
        }
    } else {
        let mut counts = Vec::new();
        if passed > 0 {
            counts.push(locale.tr_fmt(
                "{n} passed",
                "{n} 通过",
                "{n} 通過",
                &[("n", passed.to_string())],
            ));
        }
        if failed > 0 {
            counts.push(locale.tr_fmt(
                "{n} failed",
                "{n} 失败",
                "{n} 失敗",
                &[("n", failed.to_string())],
            ));
        }
        if running > 0 {
            counts.push(locale.tr_fmt(
                "{n} running",
                "{n} 运行中",
                "{n} 執行中",
                &[("n", running.to_string())],
            ));
        }
        if !counts.is_empty() {
            summary_pills = summary_pills.child(
                text(counts.join(" · "))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }
    }

    let mut list_card = view()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .overflow_hidden()
        .flex_col();

    let visible_jobs: Vec<&ForgeCiJob> = jobs
        .iter()
        .filter(|job| match active_filter {
            CiJobFilter::All => true,
            CiJobFilter::Failing => job.state == CheckRollupState::Failing,
            CiJobFilter::Passing => job.state == CheckRollupState::Passing,
            CiJobFilter::Running => job.state == CheckRollupState::Pending,
        })
        .collect();

    for (idx, job) in visible_jobs.iter().enumerate() {
        let jid = job.job_id;
        let has_steps = !job.steps.is_empty();
        // Failed jobs expand automatically by default so the exact failing step is visible right away.
        let default_open = job.state == CheckRollupState::Failing;
        let is_open = has_steps && (default_open ^ toggled.contains(&jid));
        let st_color = check_state_color(job.state, theme);
        let done_steps = job
            .steps
            .iter()
            .filter(|s| s.state != CheckRollupState::Pending)
            .count();

        let mut header_left = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(8.0));

        if has_steps {
            header_left = header_left.child(
                svg(if is_open {
                    icons::chevron_down()
                } else {
                    icons::chevron_right()
                })
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
            );
        } else {
            header_left = header_left.child(view().w(px(13.0)).flex_shrink_0());
        }

        header_left = header_left
            .child(
                svg(check_state_icon(job.state))
                    .size(px(14.5))
                    .flex_shrink_0()
                    .text_color(st_color),
            )
            .child(
                text(job.name.clone())
                    .flex_1()
                    .text_size(px(13.0))
                    .font_weight(if job.state == CheckRollupState::Failing {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if job.state == CheckRollupState::Failing {
                        theme.danger
                    } else {
                        theme.fg
                    })
                    .truncate(),
            );

        let mut header_right = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0();

        if has_steps {
            header_right = header_right.child(
                text(locale.tr_fmt(
                    "{d}/{t} steps",
                    "{d}/{t} 步骤",
                    "{d}/{t} 步驟",
                    &[
                        ("d", done_steps.to_string()),
                        ("t", job.steps.len().to_string()),
                    ],
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        }

        if let Some(dur) = job.duration_ms {
            header_right = header_right.child(
                text(format_elapsed_ms(dur))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }

        let mut row_header = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0));

        if idx > 0 {
            row_header = row_header
                .border_t(px(1.0))
                .border_color(theme.border_subtle);
        }

        let toggle_trigger = button()
            .on_press(move || {
                if has_steps {
                    let mut next = signals.toggled_job_ids.get_untracked();
                    if !next.remove(&jid) {
                        next.insert(jid);
                    }
                    signals.toggled_job_ids.set(next);
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(header_left)
            .child(header_right);

        row_header = row_header.child(toggle_trigger);

        if let Some(url) = job.html_url.clone().filter(|u| !u.is_empty()) {
            let b_open = bridge.clone();
            row_header = row_header.child(icon_btn(
                icons::external_link(),
                24.0,
                12.5,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
            ));
        }

        let mut job_block = view().w_full().flex_col().child(row_header);

        if is_open {
            let mut steps_col = view()
                .w_full()
                .pl(px(36.0))
                .pr(px(16.0))
                .pb(px(10.0))
                .flex_col()
                .gap(px(3.0));

            for step in &job.steps {
                let s_color = check_state_color(step.state, theme);
                let is_step_failed = step.state == CheckRollupState::Failing;
                let mut step_row = view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(if is_step_failed {
                        with_alpha(theme.danger, if theme.dark { 0.14 } else { 0.09 })
                    } else {
                        rgba(0x00000000).into()
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                text(format!("{}.", step.number))
                                    .w(px(20.0))
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                svg(check_state_icon(step.state))
                                    .size(px(12.5))
                                    .flex_shrink_0()
                                    .text_color(s_color),
                            )
                            .child(
                                text(step.name.clone())
                                    .flex_1()
                                    .text_size(px(12.0))
                                    .font_weight(if is_step_failed {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_step_failed {
                                        theme.danger
                                    } else {
                                        theme.fg_secondary
                                    })
                                    .truncate(),
                            ),
                    );

                if let Some(dur) = step.duration_ms {
                    step_row = step_row.child(
                        text(format_elapsed_ms(dur))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                    );
                }

                steps_col = steps_col.child(step_row);
            }

            job_block = job_block.child(steps_col);
        }

        list_card = list_card.child(job_block);
    }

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
                .gap(px(8.0))
                .child(
                    text(locale.tr_fmt(
                        "Jobs ({n})",
                        "任务列表 ({n})",
                        "任務列表 ({n})",
                        &[("n", jobs.len().to_string())],
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg_muted),
                )
                .child(summary_pills),
        )
        .child(list_card)
}

/// Detail stage for Releases — renders release metadata, Markdown release notes,
/// and a filterable downloadable assets table with SHA256 digest and source archives.
pub fn render_release_detail(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: ReleaseDetailSignals,
) -> AnyElement {
    let locale = snap.locale;
    let selected = snap
        .selected_release_tag
        .as_deref()
        .and_then(|tag| snap.releases.iter().find(|r| r.tag_name == tag))
        .or_else(|| snap.releases.first());

    let can_create_release_draft =
        snap.capabilities.releases && !snap.all_projects_scope && snap.repo.is_some();

    let Some(rel) = selected else {
        if snap.loading {
            return render_generic_detail_skeleton(
                locale.tr("Loading releases", "正在加载发布版本", "正在載入發佈版本"),
                theme,
            );
        }
        let empty = empty_state(
            icons::tag(),
            locale.tr("No Releases Yet", "暂无发布版本", "暫無發佈版本"),
            locale.tr(
                "Published repository tags and releases will appear here once created.",
                "仓库发布版本后将在此展示版本说明、下载资产与外链入口。",
                "倉庫發佈版本後將在此顯示版本說明、下載資產與外連入口。",
            ),
            theme,
        );
        if !can_create_release_draft {
            return empty.into_element();
        }
        let b_draft = bridge.clone();
        return view()
            .flex_1()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(empty)
            .child(primary_btn(
                locale.tr("New Release Draft", "新建发布草稿", "新建發佈草稿"),
                Some(icons::plus()),
                snap.busy_action,
                theme,
                move || b_draft.send(ForgeHubCommand::OpenCreateReleaseDraftModal),
            ))
            .into_element();
    };

    let matched_detail = snap
        .selected_release_detail
        .as_ref()
        .filter(|d| d.summary.tag_name == rel.tag_name);

    let rel_time = rel
        .published_at_ms
        .or_else(|| matched_detail.and_then(|d| d.created_at_ms))
        .map(|ts| format_relative_time(ts, snap.now_ms, locale))
        .unwrap_or_default();
    let url_open = matched_detail
        .map(|d| d.summary.html_url.clone())
        .unwrap_or_else(|| rel.html_url.clone());
    let url_copy = url_open.clone();
    let copied_toast = locale
        .tr("Release URL copied", "已复制版本链接", "已複製版本連結")
        .to_string();
    let b_open = bridge.clone();
    let b_copy = bridge.clone();

    let (status_label, status_color) = if rel.is_latest {
        (
            locale.tr("Latest Release", "最新版本", "最新版本"),
            theme.success,
        )
    } else if rel.is_prerelease {
        (locale.tr("Pre-release", "预发布", "預發佈"), theme.warning)
    } else if rel.is_draft {
        (locale.tr("Draft", "草稿", "草稿"), theme.fg_muted)
    } else {
        (locale.tr("Published", "已发布", "已發佈"), theme.info)
    };

    let display_name = if rel.name.trim().is_empty() {
        rel.tag_name.clone()
    } else {
        rel.name.clone()
    };

    let mut meta_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(status_pill(status_label, status_color, theme.dark))
        .child(muted_chip(rel.tag_name.clone(), theme));

    if let Some(target) = matched_detail.and_then(|d| d.target_commitish.as_deref()) {
        meta_row = meta_row.child(muted_chip(target.to_string(), theme));
    }
    if let Some(author) = matched_detail.and_then(|d| d.author_login.as_deref()) {
        meta_row = meta_row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(user_avatar(author, 16.0, theme))
                .child(
                    text(format!("@{author}"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );
    }
    if !rel_time.is_empty() {
        meta_row = meta_row.child(
            text(rel_time)
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );
    }

    let mut body = view()
        .w_full()
        .max_w(px(1080.0))
        .px(px(24.0))
        .py(px(20.0))
        .flex_col()
        .gap(px(18.0));

    if let Some(detail) = matched_detail {
        // 1. Release Notes Markdown Card
        body = body.child(
            view()
                .w_full()
                .p(px(18.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(10.0))
                .child(
                    text(locale.tr("Release Notes", "发布说明", "發佈說明"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                )
                .child(markdown_view(
                    detail.body.clone(),
                    locale.tr(
                        "No release notes were provided for this release.",
                        "此发布版本未填写发布说明。",
                        "此發佈版本未填寫發佈說明。",
                    ),
                    theme,
                    bridge.clone(),
                )),
        );

        // 2. Downloadable Assets & Source Archives Card
        body = body.child(render_release_assets_card(
            detail,
            snap,
            theme,
            bridge.clone(),
            signals,
        ));
    } else if snap.release_detail_loading {
        body = body.child(render_release_detail_skeleton(locale, theme));
    }

    // 3. Compact Metadata Card
    let mut meta_card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .flex_col()
        .gap(px(8.0))
        .child(kv_row(
            locale.tr("Tag", "标签", "標籤"),
            rel.tag_name.clone(),
            theme,
        ))
        .child(kv_row(
            locale.tr("Repository", "所属仓库", "所屬倉庫"),
            format!("{}/{}", rel.repo.owner, rel.repo.name),
            theme,
        ))
        .child(kv_row(
            locale.tr("Channel", "发布通道", "發佈通道"),
            status_label.to_string(),
            theme,
        ));
    if let Some(target) = matched_detail.and_then(|d| d.target_commitish.as_deref()) {
        meta_card = meta_card.child(kv_row(
            locale.tr("Target", "目标分支 / 提交", "目標分支 / 提交"),
            target.to_string(),
            theme,
        ));
    }
    body = body.child(meta_card);

    view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_col()
                .items_center()
                .child(
                    view()
                        .w_full()
                        .max_w(px(1080.0))
                        .px(px(24.0))
                        .py(px(18.0))
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_start()
                                .justify_between()
                                .gap(px(16.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            text(display_name)
                                                .text_size(px(19.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg),
                                        )
                                        .child(
                                            text(format!(
                                                "{}/{} · {}",
                                                rel.repo.owner, rel.repo.name, rel.tag_name
                                            ))
                                            .text_size(px(12.5))
                                            .text_color(theme.fg_muted),
                                        ),
                                )
                                .child({
                                    let mut rel_actions = view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_shrink_0();
                                    if can_create_release_draft {
                                        let b_draft = bridge.clone();
                                        rel_actions = rel_actions.child(secondary_btn(
                                            locale.tr("New Draft", "新建草稿", "新建草稿"),
                                            Some(icons::plus()),
                                            snap.busy_action,
                                            theme,
                                            move || {
                                                b_draft.send(
                                                    ForgeHubCommand::OpenCreateReleaseDraftModal,
                                                )
                                            },
                                        ));
                                    }
                                    rel_actions
                                        .child(secondary_btn(
                                            locale.tr("Copy URL", "复制链接", "複製連結"),
                                            Some(icons::copy()),
                                            false,
                                            theme,
                                            move || {
                                                b_copy.send(ForgeHubCommand::CopyText {
                                                    text: url_copy.clone(),
                                                    toast: copied_toast.clone(),
                                                });
                                            },
                                        ))
                                        .child(primary_btn(
                                            locale.tr(
                                                "Open Release",
                                                "查看完整发布页",
                                                "檢視完整發佈頁",
                                            ),
                                            Some(icons::external_link()),
                                            false,
                                            theme,
                                            move || {
                                                b_open.send(ForgeHubCommand::OpenExternalUrl(
                                                    url_open.clone(),
                                                ))
                                            },
                                        ))
                                }),
                        )
                        .child(meta_row),
                ),
        )
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(view().w_full().flex_col().items_center().child(body)),
        )
        .into_element()
}

fn render_release_detail_skeleton(
    locale: crate::bridge::ForgeHubLocale,
    theme: ForgeTheme,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(
            view()
                .w_full()
                .p(px(18.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().size(px(6.5)).rounded_full().bg(theme.info))
                        .child(
                            text(locale.tr(
                                "Loading release notes and assets",
                                "正在加载发布说明与下载资产",
                                "正在載入發佈說明與下載資產",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border_strong, 0.45)),
                )
                .child(
                    view()
                        .w_full()
                        .max_w(px(520.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.65)),
                )
                .child(
                    view()
                        .w_full()
                        .max_w(px(360.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.45)),
                ),
        )
        .child(
            view()
                .w_full()
                .p(px(16.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w(px(140.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border_strong, 0.40)),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(32.0))
                        .rounded(px(6.0))
                        .bg(with_alpha(theme.border, 0.40)),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(32.0))
                        .rounded(px(6.0))
                        .bg(with_alpha(theme.border, 0.30)),
                ),
        )
}

fn render_release_assets_card(
    detail: &ForgeReleaseDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: ReleaseDetailSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let query_raw = signals.asset_filter.get();
    let query = query_raw.trim().to_ascii_lowercase();

    let source_archives_count =
        usize::from(detail.tarball_url.is_some()) + usize::from(detail.zipball_url.is_some());
    let total_count = detail.assets.len() + source_archives_count;
    let total_downloads: u64 = detail.assets.iter().map(|a| a.download_count).sum();

    let mut header_left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icons::package())
                .size(px(14.0))
                .text_color(theme.fg_muted),
        )
        .child(
            text(locale.tr_fmt(
                "Assets ({n})",
                "下载资产 ({n})",
                "下載資產 ({n})",
                &[("n", total_count.to_string())],
            ))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg),
        );

    if total_downloads > 0 {
        header_left = header_left.child(muted_chip(
            locale.tr_fmt(
                "{n} downloads",
                "共 {n} 次下载",
                "共 {n} 次下載",
                &[("n", total_downloads.to_string())],
            ),
            theme,
        ));
    }

    let mut header_bar = view()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .bg(theme.surface_subtle)
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(header_left);

    if detail.assets.len() > 6 {
        let mut filter_box = view()
            .w(px(210.0))
            .h(px(26.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(theme.surface_card)
            .border(px(1.0))
            .border_color(theme.border)
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                svg(icons::search())
                    .size(px(11.5))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    input()
                        .w_full()
                        .value(query_raw.clone())
                        .placeholder(locale.tr("Filter assets", "筛选资产文件名", "篩選資產檔名"))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.fg)
                        .on_change(move |v: &str| signals.asset_filter.set(v.to_string()))
                        .text_size(px(11.5))
                        .text_color(theme.fg),
                ),
            );
        if !query_raw.is_empty() {
            filter_box = filter_box.child(icon_btn(
                icons::x_mark(),
                18.0,
                11.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || signals.asset_filter.set(String::new()),
            ));
        }
        header_bar = header_bar.child(filter_box);
    }

    let mut rows = view().w_full().flex_col();
    let mut rendered_count = 0usize;

    for asset in &detail.assets {
        if !query.is_empty() {
            let name_matches = asset.name.to_ascii_lowercase().contains(&query);
            let label_matches = asset
                .label
                .as_deref()
                .is_some_and(|l| l.to_ascii_lowercase().contains(&query));
            if !name_matches && !label_matches {
                continue;
            }
        }
        rendered_count += 1;

        let dl_url = asset.download_url.clone();
        let copy_url = asset.download_url.clone();
        let copy_url_toast = locale
            .tr(
                "Asset download URL copied",
                "已复制资产下载链接",
                "已複製資產下載連結",
            )
            .to_string();
        let b_dl = bridge.clone();
        let b_copy = bridge.clone();

        let mut left_meta = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                svg(icons::package())
                    .size(px(13.5))
                    .flex_shrink_0()
                    .text_color(theme.info),
            )
            .child(
                text(asset.name.clone())
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            );
        if let Some(label) = asset.label.as_deref() {
            left_meta = left_meta.child(muted_chip(label.to_string(), theme));
        }

        let mut right_controls = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0()
            .child(
                text(format_byte_size(asset.size_bytes))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );

        if asset.download_count > 0 {
            right_controls = right_controls.child(
                text(locale.tr_fmt(
                    "{n} dl",
                    "{n} 次",
                    "{n} 次",
                    &[("n", asset.download_count.to_string())],
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        }

        if let Some(digest) = asset.digest.clone() {
            let b_digest = bridge.clone();
            let digest_toast = locale
                .tr(
                    "SHA256 digest copied",
                    "已复制 SHA256 校验值",
                    "已複製 SHA256 校驗值",
                )
                .to_string();
            right_controls = right_controls.child(ghost_btn(
                "SHA256",
                Some(icons::copy()),
                false,
                false,
                theme,
                move || {
                    b_digest.send(ForgeHubCommand::CopyText {
                        text: digest.clone(),
                        toast: digest_toast.clone(),
                    });
                },
            ));
        }

        right_controls = right_controls
            .child(icon_btn(
                icons::copy(),
                26.0,
                12.5,
                theme.fg_muted,
                None,
                false,
                theme,
                move || {
                    b_copy.send(ForgeHubCommand::CopyText {
                        text: copy_url.clone(),
                        toast: copy_url_toast.clone(),
                    });
                },
            ))
            .child(secondary_btn(
                locale.tr("Download", "下载", "下載"),
                Some(icons::download()),
                false,
                theme,
                move || {
                    b_dl.send(ForgeHubCommand::OpenExternalUrl(dl_url.clone()));
                },
            ));

        rows = rows.child(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(9.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(left_meta)
                .child(right_controls),
        );
    }

    // Source archives (zip / tar.gz)
    let source_archives: [(&str, &str, Option<&String>); 2] = [
        (
            "Source code (zip)",
            locale.tr("Source code (zip)", "源代码 (zip)", "原始碼 (zip)"),
            detail.zipball_url.as_ref(),
        ),
        (
            "Source code (tar.gz)",
            locale.tr("Source code (tar.gz)", "源代码 (tar.gz)", "原始碼 (tar.gz)"),
            detail.tarball_url.as_ref(),
        ),
    ];
    for (en_label, label, url_opt) in source_archives {
        let Some(url) = url_opt else {
            continue;
        };
        if !query.is_empty()
            && !label.to_ascii_lowercase().contains(&query)
            && !en_label.to_ascii_lowercase().contains(&query)
        {
            continue;
        }
        rendered_count += 1;
        let dl_url = url.clone();
        let b_dl = bridge.clone();
        rows = rows.child(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(9.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::file_code())
                                .size(px(13.5))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(label)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(ghost_btn(
                    locale.tr("Download", "下载", "下載"),
                    Some(icons::download()),
                    false,
                    false,
                    theme,
                    move || {
                        b_dl.send(ForgeHubCommand::OpenExternalUrl(dl_url.clone()));
                    },
                )),
        );
    }

    if rendered_count == 0 {
        rows = rows.child(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(18.0))
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    text(if query.is_empty() {
                        locale.tr(
                            "No downloadable assets attached to this release.",
                            "此版本暂无可下载的附件资产。",
                            "此版本暫無可下載的附件資產。",
                        )
                    } else {
                        locale.tr(
                            "No assets match the current filter.",
                            "没有匹配当前筛选条件的资产。",
                            "沒有符合目前篩選條件的資產。",
                        )
                    })
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    view()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .flex_col()
        .child(header_bar)
        .child(rows)
}

fn kv_row(label: &'static str, value: String, theme: ForgeTheme) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(text(label).text_size(px(12.5)).text_color(theme.fg_muted))
        .child(
            text(value)
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        )
}

/// Detects GitHub CLI / GraphQL errors caused by a missing `read:project` or `project`
/// OAuth token scope when reading or mutating Projects V2 boards.
pub fn is_missing_project_scope_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("read:project")
        || lower.contains("not been granted the required scopes")
        || ((lower.contains("projectv2") || lower.contains("projectsv2"))
            && (lower.contains("scope") || lower.contains("project")))
}

fn render_projects_scope_setup_card(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let host = snap
        .repo
        .as_ref()
        .map(|r| r.host.as_str())
        .or_else(|| snap.readiness.as_ref().map(|r| r.host.as_str()))
        .filter(|h| !h.is_empty())
        .unwrap_or("github.com");
    let is_default_host = host.eq_ignore_ascii_case("github.com");
    let refresh_cmd = if is_default_host {
        "gh auth refresh -s project".to_string()
    } else {
        format!("gh auth refresh --hostname {host} -s project")
    };
    let tokens_url = format!("https://{host}/settings/tokens");

    let copied_toast = locale
        .tr(
            "Command copied to clipboard",
            "已复制命令到剪贴板",
            "已複製指令到剪貼簿",
        )
        .to_string();

    let b_refresh = bridge.clone();
    let b_copy_inline = bridge.clone();
    let b_copy_btn = bridge.clone();
    let b_tokens = bridge;
    let cmd_inline = refresh_cmd.clone();
    let cmd_btn = refresh_cmd.clone();
    let toast_inline = copied_toast.clone();

    view()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(28.0))
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .max_w(px(480.0))
                .p(px(28.0))
                .rounded(px(16.0))
                .bg(theme.surface_card)
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .shadow_sm()
                .flex_col()
                .gap(px(16.0))
                .child(
                    view()
                        .size(px(40.0))
                        .rounded(px(11.0))
                        .bg(with_alpha(theme.warning, if theme.dark { 0.16 } else { 0.12 }))
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::shield_alert())
                                .size(px(20.0))
                                .text_color(theme.warning),
                        ),
                )
                .child(
                    view()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr(
                                "Projects V2 Scope Required",
                                "需要 project 权限",
                                "需要 project 權限",
                            ))
                            .text_size(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Your GitHub CLI token does not include the project scope needed to view and update Projects V2 boards. Grant the scope once in your terminal and refresh.",
                                "当前 GitHub CLI 令牌未包含查看与操作 Projects V2 看板所需的 project 权限。请在终端执行下方命令补充授权后刷新。",
                                "目前 GitHub CLI 權杖未包含檢視與操作 Projects V2 看板所需的 project 權限。請在終端執行下方指令補充授權後重新整理。",
                            ))
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(theme.surface_subtle)
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(refresh_cmd)
                                .flex_1()
                                .text_size(px(12.5))
                                .font_family("monospace")
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(icon_btn(
                            icons::copy(),
                            26.0,
                            13.5,
                            theme.fg_muted,
                            None,
                            false,
                            theme,
                            move || {
                                b_copy_inline.send(ForgeHubCommand::CopyText {
                                    text: cmd_inline.clone(),
                                    toast: toast_inline.clone(),
                                });
                            },
                        )),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .pt(px(2.0))
                        .child(primary_btn(
                            locale.tr("Re-check", "重新检查", "重新檢查"),
                            Some(icons::refresh()),
                            snap.loading,
                            theme,
                            move || b_refresh.send(ForgeHubCommand::Refresh),
                        ))
                        .child(secondary_btn(
                            locale.tr("Copy Command", "复制命令", "複製指令"),
                            Some(icons::copy()),
                            false,
                            theme,
                            move || {
                                b_copy_btn.send(ForgeHubCommand::CopyText {
                                    text: cmd_btn.clone(),
                                    toast: copied_toast.clone(),
                                });
                            },
                        ))
                        .child(ghost_btn(
                            locale.tr("Token Settings", "令牌设置", "權杖設定"),
                            Some(icons::external_link()),
                            false,
                            false,
                            theme,
                            move || {
                                b_tokens.send(ForgeHubCommand::OpenExternalUrl(tokens_url.clone()));
                            },
                        )),
                ),
        )
        .into_element()
}

/// Calm Projects V2 Kanban board with borderless column wells, search filtering,
/// quick draft creation, status column quick-switching, and in-app PR/Issue jumps.
pub fn render_projects_detail(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: ProjectsBoardSignals,
) -> AnyElement {
    let locale = snap.locale;
    let board = snap
        .selected_board_id
        .as_deref()
        .and_then(|id| snap.project_boards.iter().find(|b| b.id == id))
        .or_else(|| snap.project_boards.first());

    let Some(board) = board else {
        if snap.loading {
            return render_generic_detail_skeleton(
                locale.tr(
                    "Loading project boards",
                    "正在加载项目看板",
                    "正在載入專案看板",
                ),
                theme,
            );
        }
        if snap
            .error_message
            .as_deref()
            .is_some_and(is_missing_project_scope_error)
        {
            return render_projects_scope_setup_card(snap, theme, bridge);
        }
        return empty_state(
            icons::kanban(),
            locale.tr("No Project Boards", "暂无项目看板", "暫無專案看板"),
            locale.tr(
                "No Projects V2 boards are linked to this repository yet.",
                "当前仓库尚未关联 Projects V2 项目看板。",
                "目前倉庫尚未關聯 Projects V2 專案看板。",
            ),
            theme,
        )
        .into_element();
    };

    let board_id = board.id.clone();
    let status_field_id = board.status_field_id.clone();
    let current_repo_full_name = snap
        .repo
        .as_ref()
        .map(|r| format!("{}/{}", r.owner, r.name));
    let filter_raw = signals.search_filter.get();
    let filter_query = filter_raw.trim().to_ascii_lowercase();
    let total_items: usize = board.columns.iter().map(|c| c.items.len()).sum();
    let subtitle = locale.tr_fmt(
        "{cols} columns · {items} items",
        "{cols} 列 · {items} 个事项",
        "{cols} 欄 · {items} 個事項",
        &[
            ("cols", board.columns.len().to_string()),
            ("items", total_items.to_string()),
        ],
    );

    let mut search_box = view()
        .w(px(196.0))
        .h(px(30.0))
        .px(px(9.0))
        .rounded(px(8.0))
        .bg(theme.input_bg)
        .border(px(1.0))
        .border_color(theme.border)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            svg(icons::search())
                .size(px(12.5))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            input()
                .flex_1()
                .min_w(px(0.0))
                .value(filter_raw.clone())
                .placeholder(locale.tr("Filter cards", "筛选卡片", "篩選卡片"))
                .placeholder_color(theme.fg_muted)
                .caret_color(theme.fg)
                .text_size(px(12.0))
                .text_color(theme.fg)
                .on_change(move |v: &str| signals.search_filter.set(v.to_string())),
        );
    if !filter_raw.is_empty() {
        search_box = search_box.child(icon_btn(
            icons::x_mark(),
            18.0,
            10.0,
            theme.fg_muted,
            None,
            false,
            theme,
            move || signals.search_filter.set(String::new()),
        ));
    }

    let adding_draft = signals.adding_draft.get();
    let default_col_opt = board.columns.iter().find_map(|c| c.option_id.clone());
    let mut header_actions = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0()
        .child(search_box)
        .child(secondary_btn(
            locale.tr("Add Draft", "添加草稿", "新增草稿"),
            Some(icons::plus()),
            snap.busy_action,
            theme,
            move || {
                let next = !signals.adding_draft.get_untracked();
                signals.adding_draft.set(next);
                if next && signals.draft_column_opt.get_untracked().is_none() {
                    signals.draft_column_opt.set(default_col_opt.clone());
                }
            },
        ));

    if !board.html_url.is_empty() {
        let url = board.html_url.clone();
        let b_open = bridge.clone();
        header_actions = header_actions.child(icon_btn(
            icons::external_link(),
            30.0,
            14.0,
            theme.fg_secondary,
            None,
            false,
            theme,
            move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
        ));
    }

    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .py(px(16.0))
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(
                    view()
                        .flex_row()
                        .items_baseline()
                        .gap(px(8.0))
                        .child(
                            text(format!("#{}", board.number))
                                .text_size(px(15.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(board.title.clone())
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(
                    text(subtitle)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(header_actions);

    let mut stage = view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(header);

    // Inline quick draft issue composer bar
    if adding_draft {
        let selected_opt = signals.draft_column_opt.get();
        let busy_action = snap.busy_action;
        let b_create = bridge.clone();
        let board_id_create = board_id.clone();
        let status_field_create = status_field_id.clone();
        let add_draft_btn_slot = dynamic(move || {
            let can_create_draft = !busy_action && !signals.draft_title.get().trim().is_empty();
            let b_create = b_create.clone();
            let board_id_create = board_id_create.clone();
            let status_field_create = status_field_create.clone();
            primary_btn(
                locale.tr("Add", "添加", "新增"),
                Some(icons::plus()),
                !can_create_draft,
                theme,
                move || {
                    let title = signals.draft_title.get_untracked().trim().to_string();
                    if !title.is_empty() {
                        let body = signals.draft_body.get_untracked();
                        let col_opt = signals.draft_column_opt.get_untracked();
                        signals.adding_draft.set(false);
                        signals.draft_title.set(String::new());
                        signals.draft_body.set(String::new());
                        b_create.send(ForgeHubCommand::CreateProjectDraftIssue {
                            board_id: board_id_create.clone(),
                            title,
                            body,
                            status_field_id: status_field_create.clone(),
                            status_option_id: col_opt,
                        });
                    }
                },
            )
            .into_element()
        });

        let mut col_pills = view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(5.0))
            .child(
                text(locale.tr("Column", "放入列", "放入欄"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            );
        for col in &board.columns {
            if let Some(opt_id) = col.option_id.clone() {
                let active = selected_opt.as_deref() == Some(opt_id.as_str());
                let opt_click = opt_id.clone();
                col_pills = col_pills.child(
                    button()
                        .on_press(move || signals.draft_column_opt.set(Some(opt_click.clone())))
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded_full()
                        .bg(if active {
                            theme.surface_active
                        } else {
                            theme.surface_card
                        })
                        .border(px(1.0))
                        .border_color(if active {
                            theme.border_strong
                        } else {
                            theme.border_subtle
                        })
                        .child(
                            text(col.name.clone())
                                .text_size(px(11.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active { theme.fg } else { theme.fg_secondary }),
                        ),
                );
            }
        }

        let mut composer_bar = view()
            .w_full()
            .flex_shrink_0()
            .px(px(24.0))
            .py(px(12.0))
            .bg(theme.surface_subtle)
            .border_b(px(1.0))
            .border_color(theme.border_subtle)
            .flex_col()
            .gap(px(8.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(theme.input_bg)
                            .border(px(1.0))
                            .border_color(theme.border)
                            .child(
                                input()
                                    .w_full()
                                    .value(move || signals.draft_title.get())
                                    .placeholder(locale.tr(
                                        "Draft issue title",
                                        "输入草稿事项标题",
                                        "輸入草稿事項標題",
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.fg)
                                    .text_size(px(12.5))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| {
                                        signals.draft_title.set(v.to_string());
                                    }),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(theme.input_bg)
                            .border(px(1.0))
                            .border_color(theme.border)
                            .child(
                                input()
                                    .w_full()
                                    .value(move || signals.draft_body.get())
                                    .placeholder(locale.tr(
                                        "Optional note",
                                        "可选备注说明",
                                        "可選備註說明",
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.fg)
                                    .text_size(px(12.5))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| {
                                        signals.draft_body.set(v.to_string());
                                    }),
                            ),
                    )
                    .child(ghost_btn(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        false,
                        snap.busy_action,
                        theme,
                        move || {
                            signals.adding_draft.set(false);
                            signals.draft_title.set(String::new());
                            signals.draft_body.set(String::new());
                        },
                    ))
                    .child(add_draft_btn_slot),
            );

        if status_field_id.is_some() && board.columns.iter().any(|c| c.option_id.is_some()) {
            composer_bar = composer_bar.child(col_pills);
        }

        stage = stage.child(composer_bar);
    }

    let mut cols_row = view().flex_row().items_start().gap(px(14.0)).p(px(24.0));
    let total_cols = board.columns.len();
    let can_move_columns = status_field_id.is_some() && total_cols > 1;
    let moving_item_active = signals.moving_item_id.get();

    for (col_idx, col) in board.columns.iter().enumerate() {
        let filtered_items: Vec<_> = col
            .items
            .iter()
            .filter(|item| {
                if filter_query.is_empty() {
                    return true;
                }
                item.title.to_ascii_lowercase().contains(&filter_query)
                    || item
                        .entity_number
                        .is_some_and(|n| format!("#{n}").contains(&filter_query))
                    || item
                        .assignees
                        .iter()
                        .any(|a| a.to_ascii_lowercase().contains(&filter_query))
            })
            .collect();

        let count_label = if filter_query.is_empty() {
            col.items.len().to_string()
        } else {
            format!("{}/{}", filtered_items.len(), col.items.len())
        };

        let mut column_well = view()
            .w(px(284.0))
            .flex_shrink_0()
            .p(px(10.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .flex_col()
            .gap(px(8.0))
            .child(
                view()
                    .w_full()
                    .px(px(4.0))
                    .pb(px(2.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(col.name.clone())
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(muted_chip(count_label, theme)),
            );

        if filtered_items.is_empty() {
            column_well = column_well.child(
                view()
                    .w_full()
                    .py(px(18.0))
                    .items_center()
                    .justify_center()
                    .child(
                        text(if filter_query.is_empty() {
                            locale.tr("No items", "暂无事项", "暫無事項")
                        } else {
                            locale.tr("No matches", "无匹配项", "無符合項目")
                        })
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    ),
            );
        }

        for item in filtered_items {
            let item_title = match item.entity_number {
                Some(n) => format!("#{n} {}", item.title),
                None => item.title.clone(),
            };
            let is_same_repo = match (
                item.repo_full_name.as_deref(),
                current_repo_full_name.as_deref(),
            ) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, _) => true,
                _ => false,
            };

            let (entity_icon, entity_color) = match item.entity_kind {
                Some(ForgeEntityKind::Pr) => (icons::git_pull_request(), theme.info),
                Some(ForgeEntityKind::Issue) => (icons::circle_dot(), theme.success),
                None => (icons::edit(), theme.fg_muted),
            };

            let title_row: AnyElement = if is_same_repo
                && let (Some(kind), Some(num)) = (item.entity_kind, item.entity_number)
            {
                let b_jump = bridge.clone();
                let hover = theme.surface_hover;
                button()
                    .on_press(move || match kind {
                        ForgeEntityKind::Pr => b_jump.send(ForgeHubCommand::OpenLinkedPr(num)),
                        ForgeEntityKind::Issue => {
                            b_jump.send(ForgeHubCommand::OpenLinkedIssue(num));
                        }
                    })
                    .w_full()
                    .p(px(2.0))
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(hover))
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        svg(entity_icon)
                            .size(px(13.0))
                            .mt(px(2.5))
                            .flex_shrink_0()
                            .text_color(entity_color),
                    )
                    .child(
                        text(item_title)
                            .flex_1()
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .into_element()
            } else {
                view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        svg(entity_icon)
                            .size(px(13.0))
                            .mt(px(2.5))
                            .flex_shrink_0()
                            .text_color(entity_color),
                    )
                    .child(
                        text(item_title)
                            .flex_1()
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .into_element()
            };

            let mut card = view()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(theme.surface_card)
                .shadow_xs()
                .flex_col()
                .gap(px(6.0))
                .child(title_row);

            if !item.assignees.is_empty() {
                let mut assignees_row = view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0));
                for login in item.assignees.iter().take(3) {
                    assignees_row = assignees_row.child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(user_avatar(login, 15.0, theme))
                            .child(
                                text(format!("@{login}"))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                }
                card = card.child(assignees_row);
            }

            // Card footer actions: left (Work / Bot / Open) + right (← / → / Move)
            let mut left_actions = view().flex_row().items_center().gap(px(4.0));
            if item.entity_kind == Some(ForgeEntityKind::Issue)
                && let Some(num) = item.entity_number
            {
                let title = item.title.clone();
                let b_work = bridge.clone();
                let b_bot = bridge.clone();
                left_actions = left_actions
                    .child(ghost_btn(
                        locale.tr("Work", "处理", "處理"),
                        Some(icons::sparkles()),
                        false,
                        snap.busy_action,
                        theme,
                        move || {
                            b_work.send(ForgeHubCommand::WorkOnBoardIssue {
                                issue_number: num,
                                title: title.clone(),
                            });
                        },
                    ))
                    .child(ghost_btn(
                        locale.tr("Bot", "交 Bot", "交 Bot"),
                        Some(icons::bot()),
                        false,
                        snap.busy_action,
                        theme,
                        move || {
                            b_bot.send(ForgeHubCommand::DispatchBoardIssueToBot {
                                issue_number: num,
                            });
                        },
                    ));
            }
            if let Some(url) = item.html_url.clone() {
                let b_open = bridge.clone();
                left_actions = left_actions.child(icon_btn(
                    icons::external_link(),
                    24.0,
                    12.0,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
                ));
            }

            let mut footer_row = view()
                .w_full()
                .pt(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(left_actions);

            if can_move_columns && let Some(field_id) = status_field_id.clone() {
                let mut move_controls = view().flex_row().items_center().gap(px(2.0));
                if col_idx > 0 {
                    let prev_col = &board.columns[col_idx - 1];
                    let b_left = bridge.clone();
                    let bid = board_id.clone();
                    let iid = item.id.clone();
                    let fid = field_id.clone();
                    let opt = prev_col.option_id.clone();
                    let cname = prev_col.name.clone();
                    move_controls = move_controls.child(icon_btn(
                        icons::arrow_left(),
                        22.0,
                        11.5,
                        theme.fg_muted,
                        None,
                        snap.busy_action,
                        theme,
                        move || {
                            signals.moving_item_id.set(None);
                            b_left.send(ForgeHubCommand::MoveProjectItemStatus {
                                board_id: bid.clone(),
                                item_id: iid.clone(),
                                field_id: fid.clone(),
                                option_id: opt.clone(),
                                target_column_name: cname.clone(),
                            });
                        },
                    ));
                }
                if col_idx + 1 < total_cols {
                    let next_col = &board.columns[col_idx + 1];
                    let b_right = bridge.clone();
                    let bid = board_id.clone();
                    let iid = item.id.clone();
                    let fid = field_id.clone();
                    let opt = next_col.option_id.clone();
                    let cname = next_col.name.clone();
                    move_controls = move_controls.child(icon_btn(
                        icons::arrow_right(),
                        22.0,
                        11.5,
                        theme.fg_muted,
                        None,
                        snap.busy_action,
                        theme,
                        move || {
                            signals.moving_item_id.set(None);
                            b_right.send(ForgeHubCommand::MoveProjectItemStatus {
                                board_id: bid.clone(),
                                item_id: iid.clone(),
                                field_id: fid.clone(),
                                option_id: opt.clone(),
                                target_column_name: cname.clone(),
                            });
                        },
                    ));
                }

                let is_move_open = moving_item_active.as_deref() == Some(item.id.as_str());
                let toggle_id = item.id.clone();
                move_controls = move_controls.child(ghost_btn(
                    locale.tr("Move", "移动", "移動"),
                    None,
                    is_move_open,
                    snap.busy_action,
                    theme,
                    move || {
                        let cur = signals.moving_item_id.get_untracked();
                        if cur.as_deref() == Some(toggle_id.as_str()) {
                            signals.moving_item_id.set(None);
                        } else {
                            signals.moving_item_id.set(Some(toggle_id.clone()));
                        }
                    },
                ));

                footer_row = footer_row.child(move_controls);
            }

            card = card.child(footer_row);

            // Expanded inline column switcher when `Move` is open for this card
            if can_move_columns
                && moving_item_active.as_deref() == Some(item.id.as_str())
                && let Some(field_id) = status_field_id.clone()
            {
                let mut picker = view()
                    .w_full()
                    .pt(px(6.0))
                    .border_t(px(1.0))
                    .border_color(theme.border_subtle)
                    .flex_row()
                    .flex_wrap()
                    .gap(px(4.0));
                for (target_idx, target_col) in board.columns.iter().enumerate() {
                    if target_idx == col_idx {
                        continue;
                    }
                    let b_move = bridge.clone();
                    let bid = board_id.clone();
                    let iid = item.id.clone();
                    let fid = field_id.clone();
                    let opt = target_col.option_id.clone();
                    let cname = target_col.name.clone();
                    let hover = theme.surface_hover;
                    picker = picker.child(
                        button()
                            .disabled(snap.busy_action)
                            .on_press(move || {
                                signals.moving_item_id.set(None);
                                b_move.send(ForgeHubCommand::MoveProjectItemStatus {
                                    board_id: bid.clone(),
                                    item_id: iid.clone(),
                                    field_id: fid.clone(),
                                    option_id: opt.clone(),
                                    target_column_name: cname.clone(),
                                });
                            })
                            .h(px(22.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(theme.surface_subtle)
                            .hover(move |s| s.bg(hover))
                            .child(
                                text(target_col.name.clone())
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary),
                            ),
                    );
                }
                card = card.child(picker);
            }

            column_well = column_well.child(card);
        }

        cols_row = cols_row.child(column_well);
    }

    stage
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(scroll().horizontal().w_full().child(cols_row)),
        )
        .into_element()
}

fn render_generic_detail_skeleton(status_label: &'static str, theme: ForgeTheme) -> AnyElement {
    let header = view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.canvas_bg)
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_col()
        .items_center()
        .child(
            view()
                .w_full()
                .max_w(px(1080.0))
                .px(px(24.0))
                .py(px(20.0))
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .max_w(px(280.0))
                        .h(px(20.0))
                        .rounded(px(6.0))
                        .bg(theme.surface_subtle),
                )
                .child(
                    view()
                        .w(px(190.0))
                        .h(px(13.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.surface_subtle, 0.72)),
                ),
        );

    let body = view().w_full().flex_col().items_center().child(
        view()
            .w_full()
            .max_w(px(1080.0))
            .px(px(24.0))
            .py(px(20.0))
            .flex_col()
            .gap(px(16.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().size(px(6.5)).rounded_full().bg(theme.info))
                    .child(
                        text(status_label)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .p(px(20.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        view()
                            .w_full()
                            .h(px(12.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border_strong, 0.45)),
                    )
                    .child(
                        view()
                            .w_full()
                            .max_w(px(520.0))
                            .h(px(12.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border, 0.60)),
                    )
                    .child(
                        view()
                            .w_full()
                            .max_w(px(360.0))
                            .h(px(12.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border, 0.45)),
                    ),
            ),
    );

    view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::{STUCK_CI_RUN_THRESHOLD_MS, stuck_ci_elapsed_minutes};
    use vibex_core::{CheckRollupState, ForgeKind, ForgeRepoRef, ForgeWorkflowRun};

    fn sample_run(status: CheckRollupState, created_at_ms: i64) -> ForgeWorkflowRun {
        ForgeWorkflowRun {
            repo: ForgeRepoRef {
                kind: ForgeKind::GitHub,
                host: "github.com".to_string(),
                owner: "acme".to_string(),
                name: "demo".to_string(),
                remote_name: "origin".to_string(),
            },
            run_id: 42,
            workflow_name: "CI".to_string(),
            display_title: "build".to_string(),
            head_branch: "main".to_string(),
            head_sha: "abcdef12".to_string(),
            status,
            event: "push".to_string(),
            html_url: String::new(),
            created_at_ms,
            updated_at_ms: created_at_ms,
        }
    }

    #[test]
    fn flags_pending_run_at_or_above_threshold() {
        let base = 1_700_000_000_000;
        let run = sample_run(CheckRollupState::Pending, base);
        assert_eq!(
            stuck_ci_elapsed_minutes(&run, base + STUCK_CI_RUN_THRESHOLD_MS - 1),
            None
        );
        assert_eq!(
            stuck_ci_elapsed_minutes(&run, base + STUCK_CI_RUN_THRESHOLD_MS),
            Some(90)
        );
        assert_eq!(
            stuck_ci_elapsed_minutes(&run, base + 125 * 60_000),
            Some(125)
        );
    }

    #[test]
    fn ignores_completed_or_invalid_timestamp_runs() {
        let base = 1_700_000_000_000;
        let failing = sample_run(CheckRollupState::Failing, base);
        assert_eq!(
            stuck_ci_elapsed_minutes(&failing, base + 180 * 60_000),
            None
        );
        let zero_ts = sample_run(CheckRollupState::Pending, 0);
        assert_eq!(
            stuck_ci_elapsed_minutes(&zero_ts, base + 180 * 60_000),
            None
        );
    }
}
