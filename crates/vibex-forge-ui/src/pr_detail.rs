//! Calm, high-craft Pull Request detail pane for the NSH Repo Hub.
//!
//! Enforces strict visual hierarchy:
//! - Sticky header with title + single status pill + structured branch/stats line
//! - Strictly 1 primary CTA + 1 secondary action + `···` overflow menu
//! - Flush underline sub-tab bar (`Overview` / `Checks` / `Files`)
//! - Borderless `surface_subtle` Markdown plates via `nsh_base::text_view`
//! - Clean unified diff viewer with line-anchored local review drafts

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    ChangeRequestDetail, ChangeRequestState, ChangeRequestSummary, CheckRollupState, ForgeComment,
    ForgeDiffFile, ForgeReview, ForgeReviewThread, ReviewEvent,
};
use vibex_ui::{
    PrStackInfo, build_quote_diff_snippet, build_quote_review_thread_snippet, compute_pr_stacks,
    format_usage_attribution,
};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot, PrSubTab},
    controls::{
        check_state_color, check_state_icon, check_state_label, collect_repo_label_suggestions,
        format_duration_ms, format_relative_time, ghost_btn, icon_btn,
        inline_entity_description_editor, inspector_assignees_editor, inspector_labels_editor,
        inspector_section_title, markdown_view, menu_row, muted_chip, pr_state_color,
        pr_state_label, primary_btn, review_decision_label, secondary_btn, status_pill,
        user_avatar,
    },
    diff_syntax::{highlight_line, token_color},
    icons,
    theme::{ForgeTheme, with_alpha},
};

#[derive(Clone, Copy)]
pub struct PrDetailSignals {
    pub overflow_open: Signal<bool>,
    pub review_comment: Signal<String>,
    pub draft_target_file: Signal<Option<String>>,
    pub draft_target_line: Signal<Option<u32>>,
    pub draft_target_side: Signal<Option<String>>,
    pub draft_body: Signal<String>,
    pub file_tree_filter: Signal<String>,
    pub focused_diff_file: Signal<Option<String>>,
    pub expanded_diff_files: Signal<HashSet<String>>,
    pub collapsed_dirs: Signal<HashSet<String>>,
    pub reply_thread_id: Signal<Option<String>>,
    pub reply_thread_body: Signal<String>,
    pub show_resolved_threads: Signal<bool>,
    pub expanded_resolved_threads: Signal<HashSet<String>>,
    pub editing_body: Signal<bool>,
    pub edit_title_draft: Signal<String>,
    pub edit_body_draft: Signal<String>,
    pub adding_label: Signal<bool>,
    pub label_input: Signal<String>,
    pub adding_assignee: Signal<bool>,
    pub assignee_input: Signal<String>,
}

impl PrDetailSignals {
    pub fn new() -> Self {
        Self {
            overflow_open: signal(false),
            review_comment: signal(String::new()),
            draft_target_file: signal(None),
            draft_target_line: signal(None),
            draft_target_side: signal(None),
            draft_body: signal(String::new()),
            file_tree_filter: signal(String::new()),
            focused_diff_file: signal(None),
            expanded_diff_files: signal(HashSet::new()),
            collapsed_dirs: signal(HashSet::new()),
            reply_thread_id: signal(None),
            reply_thread_body: signal(String::new()),
            show_resolved_threads: signal(false),
            expanded_resolved_threads: signal(HashSet::new()),
            editing_body: signal(false),
            edit_title_draft: signal(String::new()),
            edit_body_draft: signal(String::new()),
            adding_label: signal(false),
            label_input: signal(String::new()),
            adding_assignee: signal(false),
            assignee_input: signal(String::new()),
        }
    }

    pub fn reset_for_pr(&self) {
        self.overflow_open.set(false);
        self.draft_target_file.set(None);
        self.draft_target_line.set(None);
        self.draft_target_side.set(None);
        self.draft_body.set(String::new());
        self.file_tree_filter.set(String::new());
        self.focused_diff_file.set(None);
        self.expanded_diff_files.set(HashSet::new());
        self.collapsed_dirs.set(HashSet::new());
        self.reply_thread_id.set(None);
        self.reply_thread_body.set(String::new());
        self.show_resolved_threads.set(false);
        self.expanded_resolved_threads.set(HashSet::new());
        self.editing_body.set(false);
        self.edit_title_draft.set(String::new());
        self.edit_body_draft.set(String::new());
        self.adding_label.set(false);
        self.label_input.set(String::new());
        self.adding_assignee.set(false);
        self.assignee_input.set(String::new());
    }
}

impl Default for PrDetailSignals {
    fn default() -> Self {
        Self::new()
    }
}

pub fn render_pr_detail(
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
    show_inspector: bool,
) -> impl IntoElement {
    let locale = snap.locale;
    let pr = &detail.summary;
    let pr_num = pr.number;
    let pr_repo = pr.repo.clone();
    let is_open = matches!(
        pr.state,
        ChangeRequestState::Open | ChangeRequestState::Draft
    );
    let failing_run_id = detail
        .checks
        .iter()
        .find(|c| c.status == CheckRollupState::Failing)
        .and_then(|c| c.run_id);
    let ci_failing = pr.check_rollup == CheckRollupState::Failing && failing_run_id.is_some();
    let is_conflicting = pr
        .mergeable
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("CONFLICTING") || m.eq_ignore_ascii_case("DIRTY"));

    let preview_active_here = snap
        .active_preview
        .as_ref()
        .is_some_and(|p| p.pr_number == pr_num);

    // Strictly 1 Primary + 1 Secondary + Overflow menu
    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    if ci_failing {
        let rid = failing_run_id.unwrap();
        let repo_fix = pr_repo.clone();
        let b_fix = bridge.clone();
        actions = actions.child(primary_btn(
            locale.tr("Fix CI with Agent", "让 Agent 修复 CI", "讓 Agent 修復 CI"),
            Some(icons::sparkles()),
            snap.busy_action,
            theme,
            move || {
                b_fix.send(ForgeHubCommand::LoadFailedCiLog {
                    run_id: rid,
                    repo: Some(repo_fix.clone()),
                    send_to_agent: true,
                });
            },
        ));
    } else if is_open && is_conflicting {
        let b_conflict = bridge.clone();
        actions = actions.child(primary_btn(
            locale.tr("Resolve Conflicts", "解决冲突", "解決衝突"),
            Some(icons::git_branch()),
            snap.busy_action,
            theme,
            move || b_conflict.send(ForgeHubCommand::HandoffResolveConflicts),
        ));
    } else if is_open && pr.state != ChangeRequestState::Draft {
        let b_merge = bridge.clone();
        actions = actions.child(primary_btn(
            locale.tr("Merge", "合并 PR", "合併 PR"),
            Some(icons::git_merge()),
            snap.busy_action,
            theme,
            move || b_merge.send(ForgeHubCommand::OpenMergeModal),
        ));
    }

    if is_open {
        if preview_active_here {
            let b_tear = bridge.clone();
            actions = actions.child(secondary_btn(
                locale.tr("Stop Preview", "清理预览", "清理預覽"),
                Some(icons::trash()),
                snap.busy_action,
                theme,
                move || b_tear.send(ForgeHubCommand::TeardownPrPreview),
            ));
        } else {
            let b_prev = bridge.clone();
            actions = actions.child(secondary_btn(
                locale.tr("Preview", "预览 PR", "預覽 PR"),
                Some(icons::eye()),
                snap.busy_action,
                theme,
                move || {
                    b_prev.send(ForgeHubCommand::StartPrPreview {
                        confirmed_external_fork: false,
                    });
                },
            ));
        }
    } else {
        let url_open = pr.html_url.clone();
        let b_open = bridge.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Open in Browser", "在浏览器打开", "在瀏覽器開啟"),
            Some(icons::external_link()),
            false,
            theme,
            move || b_open.send(ForgeHubCommand::OpenExternalUrl(url_open.clone())),
        ));
    }

    actions = actions.child(icon_btn(
        icons::more_horizontal(),
        30.0,
        15.0,
        theme.fg_secondary,
        if signals.overflow_open.get() {
            Some(theme.surface_active)
        } else {
            None
        },
        false,
        theme,
        move || {
            signals
                .overflow_open
                .set(!signals.overflow_open.get_untracked());
        },
    ));

    // Structured metadata row (single calm status pill + branch flow + copy + stats)
    let stacks = compute_pr_stacks(&snap.prs);
    let stack_info = stacks
        .iter()
        .find(|s| s.pr_number == pr.number && s.stack_size > 1)
        .cloned();
    let rel_time = format_relative_time(pr.updated_at_ms, snap.now_ms, locale);
    let usage_badge = detail
        .usage_attribution
        .as_ref()
        .filter(|u| u.linked_session_count > 0)
        .map(format_usage_attribution);

    let head_ref_copy = pr.head_ref.clone();
    let branch_copied_toast = locale
        .tr("Branch name copied", "已复制分支名", "已複製分支名稱")
        .to_string();
    let b_copy_branch = bridge.clone();

    let mut branch_pill = view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .pl(px(8.0))
        .pr(px(4.0))
        .h(px(22.0))
        .rounded(px(6.0))
        .bg(theme.surface_subtle)
        .child(
            text(pr.head_ref.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .child(
            svg(icons::arrow_right())
                .size(px(11.0))
                .text_color(theme.fg_muted),
        )
        .child(
            text(pr.base_ref.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        );

    if !pr.head_ref.is_empty() {
        branch_pill = branch_pill.child(icon_btn(
            icons::copy(),
            18.0,
            10.5,
            theme.fg_muted,
            None,
            false,
            theme,
            move || {
                b_copy_branch.send(ForgeHubCommand::CopyText {
                    text: head_ref_copy.clone(),
                    toast: branch_copied_toast.clone(),
                });
            },
        ));
    }

    let mut meta_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(status_pill(
            pr_state_label(pr.state, locale),
            pr_state_color(pr.state, theme),
            theme.dark,
        ))
        .child(branch_pill)
        .child(
            text(if rel_time.is_empty() {
                format!("@{}", pr.author_login)
            } else {
                format!("@{} · {rel_time}", pr.author_login)
            })
            .text_size(px(12.0))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(format!("+{}", pr.additions))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                )
                .child(
                    text(format!("-{}", pr.deletions))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger),
                ),
        );

    if let Some(decision) = pr.review_decision.as_deref().filter(|d| !d.is_empty()) {
        meta_row = meta_row.child(muted_chip(review_decision_label(decision, locale), theme));
    }
    if !show_inspector {
        if let Some(st) = stack_info.as_ref() {
            meta_row = meta_row.child(muted_chip(
                locale.tr_fmt(
                    "Stack {d}/{s}",
                    "堆叠 {d}/{s}",
                    "堆疊 {d}/{s}",
                    &[
                        ("d", st.stack_position.to_string()),
                        ("s", st.stack_size.to_string()),
                    ],
                ),
                theme,
            ));
        }
        if let Some(usage) = usage_badge.as_ref() {
            meta_row = meta_row.child(muted_chip(usage.clone(), theme));
        }
    }

    // Flush underline sub-tab bar
    let overview_count =
        detail.reviews.len() + detail.timeline_comments.len() + detail.review_threads.len();
    let checks_count = detail.checks.len();
    let files_count = snap.selected_pr_diff.len().max(pr.changed_files as usize);

    let sub_tabs = [
        (
            PrSubTab::Overview,
            locale.tr("Overview", "概览", "概覽"),
            overview_count,
        ),
        (
            PrSubTab::Checks,
            locale.tr("Checks", "检查", "檢查"),
            checks_count,
        ),
        (
            PrSubTab::Files,
            locale.tr("Files", "变更文件", "變更檔案"),
            files_count,
        ),
    ];

    let mut sub_tab_bar = view()
        .w_full()
        .px(px(24.0))
        .flex_row()
        .items_center()
        .gap(px(18.0));

    for (tab_id, label, count) in sub_tabs {
        let active = snap.pr_sub_tab == tab_id;
        let b_sub = bridge.clone();
        let fg = if active { theme.fg } else { theme.fg_muted };
        let mut item = button()
            .on_press(move || b_sub.send(ForgeHubCommand::SelectPrSubTab(tab_id)))
            .relative()
            .pb(px(10.0))
            .pt(px(4.0))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                text(label)
                    .text_size(px(13.0))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg),
            );

        if count > 0 {
            item = item.child(
                view()
                    .px(px(6.0))
                    .h(px(17.0))
                    .rounded_full()
                    .bg(if active {
                        theme.surface_active
                    } else {
                        theme.surface_subtle
                    })
                    .items_center()
                    .justify_center()
                    .child(
                        text(count.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if active { theme.fg } else { theme.fg_muted }),
                    ),
            );
        }

        if active {
            item = item.child(
                view()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(theme.fg),
            );
        }

        sub_tab_bar = sub_tab_bar.child(item);
    }

    const PR_DETAIL_MAX_W: f32 = 1360.0;

    // Sticky PR header container (full-width hairline border, centered inner column)
    let header = view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .items_center()
        .bg(theme.canvas_bg)
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .child(
            view()
                .w_full()
                .max_w(px(PR_DETAIL_MAX_W))
                .flex_col()
                .child(
                    view()
                        .w_full()
                        .px(px(24.0))
                        .pt(px(20.0))
                        .pb(px(14.0))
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
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(8.0))
                                        .child(
                                            text(format!("#{pr_num}"))
                                                .text_size(px(16.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg_muted),
                                        )
                                        .child(
                                            text(pr.title.clone())
                                                .flex_1()
                                                .text_size(px(18.0))
                                                .line_height(px(24.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg),
                                        ),
                                )
                                .child(actions),
                        )
                        .child(meta_row),
                )
                .child(sub_tab_bar),
        );

    // Main content column
    let mut main_col = view().flex_1().min_w(px(0.0)).flex_col().gap(px(18.0));

    if let Some(preview) = snap
        .active_preview
        .as_ref()
        .filter(|p| p.pr_number == pr_num)
    {
        let b_tear = bridge.clone();
        main_col = main_col.child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .bg(with_alpha(theme.info, if theme.dark { 0.14 } else { 0.09 }))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(svg(icons::eye()).size(px(14.0)).text_color(theme.info))
                        .child(
                            text(locale.tr_fmt(
                                "Preview worktree active: {path}",
                                "PR 预览工作树已就绪：{path}",
                                "PR 預覽工作樹已就緒：{path}",
                                &[("path", preview.worktree_path.clone())],
                            ))
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .truncate(),
                        ),
                )
                .child(ghost_btn(
                    locale.tr("Remove", "清理预览", "清理預覽"),
                    None,
                    false,
                    snap.busy_action,
                    theme,
                    move || b_tear.send(ForgeHubCommand::TeardownPrPreview),
                )),
        );
    }

    let show_file_tree_split =
        snap.pr_sub_tab == PrSubTab::Files && show_inspector && !snap.selected_pr_diff.is_empty();

    let scroll_content = match snap.pr_sub_tab {
        PrSubTab::Overview => {
            main_col = render_pr_overview(main_col, detail, snap, theme, bridge.clone(), signals);
            let inner = if show_inspector {
                view()
                    .w_full()
                    .max_w(px(PR_DETAIL_MAX_W))
                    .px(px(24.0))
                    .py(px(20.0))
                    .flex_row()
                    .items_start()
                    .gap(px(24.0))
                    .child(main_col)
                    .child(render_pr_inspector(
                        detail,
                        snap,
                        stack_info.as_ref(),
                        usage_badge.as_deref(),
                        is_open,
                        theme,
                        bridge.clone(),
                        signals,
                    ))
            } else {
                view()
                    .w_full()
                    .max_w(px(960.0))
                    .px(px(24.0))
                    .py(px(20.0))
                    .flex_col()
                    .child(main_col)
            };
            view().w_full().flex_col().items_center().child(inner)
        }
        PrSubTab::Checks => {
            main_col = render_pr_checks(main_col, detail, snap, theme, bridge.clone());
            view().w_full().flex_col().items_center().child(
                view()
                    .w_full()
                    .max_w(px(PR_DETAIL_MAX_W))
                    .px(px(24.0))
                    .py(px(20.0))
                    .flex_col()
                    .child(main_col),
            )
        }
        PrSubTab::Files => {
            main_col = render_pr_files(
                main_col,
                detail,
                snap,
                theme,
                bridge.clone(),
                signals,
                show_inspector,
            );
            if show_file_tree_split {
                view()
                    .w_full()
                    .pl(px(16.0))
                    .pr(px(24.0))
                    .py(px(16.0))
                    .flex_col()
                    .child(main_col)
            } else {
                view().w_full().flex_col().items_center().child(
                    view()
                        .w_full()
                        .max_w(px(PR_DETAIL_MAX_W))
                        .px(px(24.0))
                        .py(px(16.0))
                        .flex_col()
                        .child(main_col),
                )
            }
        }
    };

    let body_stage: AnyElement = if show_file_tree_split {
        view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .bg(theme.canvas_bg)
            .flex_col()
            .items_center()
            .child(
                view()
                    .flex_1()
                    .w_full()
                    .max_w(px(PR_DETAIL_MAX_W))
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .flex_row()
                    .child(
                        view()
                            .h_full()
                            .flex_shrink_0()
                            .pl(px(24.0))
                            .py(px(16.0))
                            .child(render_pr_file_tree(detail, snap, theme, signals)),
                    )
                    .child(
                        scroll()
                            .flex_1()
                            .min_h(px(0.0))
                            .min_w(px(0.0))
                            .h_full()
                            .child(scroll_content),
                    ),
            )
            .into_element()
    } else {
        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(scroll_content)
            .into_element()
    };

    let show_sticky_review_bar =
        snap.pr_sub_tab == PrSubTab::Files && !snap.selected_pr_drafts.is_empty();

    let mut root = view()
        .relative()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(header)
        .child(body_stage);

    if show_sticky_review_bar {
        let draft_count = snap.selected_pr_drafts.len();
        let b_comment = bridge.clone();
        let b_changes = bridge.clone();
        let b_approve = bridge.clone();
        root = root.child(
            view()
                .w_full()
                .flex_shrink_0()
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .bg(theme.sidebar_bg)
                .flex_col()
                .items_center()
                .child(
                    view()
                        .w_full()
                        .max_w(px(PR_DETAIL_MAX_W))
                        .px(px(24.0))
                        .py(px(11.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            text(locale.tr_fmt(
                                "Submit Review · {n} queued draft notes",
                                "提交评审 · 已暂存 {n} 条本地批注",
                                "提交評審 · 已暫存 {n} 條本地批註",
                                &[("n", draft_count.to_string())],
                            ))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(secondary_btn(
                                    locale.tr("Comment", "仅评论", "僅評論"),
                                    None,
                                    snap.busy_action,
                                    theme,
                                    move || {
                                        let body = signals.review_comment.get_untracked();
                                        signals.review_comment.set(String::new());
                                        b_comment.send(ForgeHubCommand::SubmitPrReview {
                                            event: ReviewEvent::Comment,
                                            body,
                                        });
                                    },
                                ))
                                .child(secondary_btn(
                                    locale.tr("Request Changes", "请求修改", "請求修改"),
                                    None,
                                    snap.busy_action,
                                    theme,
                                    move || {
                                        let body = signals.review_comment.get_untracked();
                                        signals.review_comment.set(String::new());
                                        b_changes.send(ForgeHubCommand::SubmitPrReview {
                                            event: ReviewEvent::RequestChanges,
                                            body,
                                        });
                                    },
                                ))
                                .child(primary_btn(
                                    locale.tr("Approve", "批准", "核准"),
                                    Some(icons::check()),
                                    snap.busy_action,
                                    theme,
                                    move || {
                                        let body = signals.review_comment.get_untracked();
                                        signals.review_comment.set(String::new());
                                        b_approve.send(ForgeHubCommand::SubmitPrReview {
                                            event: ReviewEvent::Approve,
                                            body,
                                        });
                                    },
                                )),
                        ),
                ),
        );
    }

    // Overflow popover anchored beneath the header overflow button
    if signals.overflow_open.get() {
        let url_copy = pr.html_url.clone();
        let url_open = pr.html_url.clone();
        let copied_toast = locale
            .tr("PR URL copied", "已复制 PR 链接", "已複製 PR 連結")
            .to_string();
        let b_merge = bridge.clone();
        let b_deep_review = bridge.clone();
        let b_addr_review = bridge.clone();
        let b_resolve_conflicts = bridge.clone();
        let b_copy = bridge.clone();
        let b_open = bridge.clone();
        let b_close = bridge.clone();

        let unresolved_count = detail
            .review_threads
            .iter()
            .filter(|t| !t.is_resolved)
            .count()
            .max(pr.unresolved_thread_count as usize);

        let mut menu = view()
            .w(px(236.0))
            .p(px(6.0))
            .rounded(px(12.0))
            .bg(theme.surface_elevated)
            .border(px(1.0))
            .border_color(theme.border)
            .shadow_lg()
            .flex_col()
            .gap(px(2.0))
            .on_press(|_ev: &PressEvent| {});

        if is_open {
            let ai_review_label = if snap.ai_review_running {
                locale.tr("Running AI Review", "AI 深度评审中", "AI 深度評審中")
            } else {
                locale.tr("AI Deep Review", "AI 深度评审", "AI 深度評審")
            };
            let ai_review_running = snap.ai_review_running;
            menu = menu.child(menu_row(
                ai_review_label,
                icons::sparkles(),
                false,
                false,
                theme,
                move || {
                    signals.overflow_open.set(false);
                    if !ai_review_running {
                        b_deep_review.send(ForgeHubCommand::RunDeepAiPrReview {
                            deep_multi_expert: true,
                        });
                    }
                },
            ));

            let review_label = if unresolved_count > 0 {
                locale.tr_fmt(
                    "Address Review ({n})",
                    "处理评审意见 ({n})",
                    "處理評審意見 ({n})",
                    &[("n", unresolved_count.to_string())],
                )
            } else {
                locale
                    .tr("Address Review Comments", "处理评审意见", "處理評審意見")
                    .to_string()
            };
            menu = menu.child(menu_row(
                review_label,
                icons::message_square(),
                false,
                false,
                theme,
                move || {
                    signals.overflow_open.set(false);
                    b_addr_review.send(ForgeHubCommand::HandoffAddressReview);
                },
            ));

            if ci_failing || !is_conflicting {
                menu = menu.child(menu_row(
                    locale.tr("Resolve Conflicts", "解决合并冲突", "解決合併衝突"),
                    icons::git_branch(),
                    false,
                    false,
                    theme,
                    move || {
                        signals.overflow_open.set(false);
                        b_resolve_conflicts.send(ForgeHubCommand::HandoffResolveConflicts);
                    },
                ));
            }

            if (ci_failing || is_conflicting) && pr.state != ChangeRequestState::Draft {
                menu = menu.child(menu_row(
                    locale.tr("Merge PR", "合并 PR", "合併 PR"),
                    icons::git_merge(),
                    false,
                    false,
                    theme,
                    move || {
                        signals.overflow_open.set(false);
                        b_merge.send(ForgeHubCommand::OpenMergeModal);
                    },
                ));
            }

            menu = menu.child(
                view()
                    .my(px(4.0))
                    .h(px(1.0))
                    .w_full()
                    .bg(theme.border_subtle),
            );
        }

        menu = menu
            .child(menu_row(
                locale.tr("Copy URL", "复制链接", "複製連結"),
                icons::copy(),
                false,
                false,
                theme,
                move || {
                    signals.overflow_open.set(false);
                    b_copy.send(ForgeHubCommand::CopyText {
                        text: url_copy.clone(),
                        toast: copied_toast.clone(),
                    });
                },
            ))
            .child(menu_row(
                locale.tr("Open in Browser", "在浏览器打开", "在瀏覽器開啟"),
                icons::external_link(),
                false,
                false,
                theme,
                move || {
                    signals.overflow_open.set(false);
                    b_open.send(ForgeHubCommand::OpenExternalUrl(url_open.clone()));
                },
            ));

        if is_open {
            menu = menu
                .child(
                    view()
                        .my(px(4.0))
                        .h(px(1.0))
                        .w_full()
                        .bg(theme.border_subtle),
                )
                .child(menu_row(
                    locale.tr("Close PR", "关闭 PR", "關閉 PR"),
                    icons::x_circle(),
                    false,
                    true,
                    theme,
                    move || {
                        signals.overflow_open.set(false);
                        b_close.send(ForgeHubCommand::CloseSelectedPr);
                    },
                ));
        }

        root = root.child(
            view()
                .absolute()
                .inset(px(0.0))
                .z_index(25)
                .flex_col()
                .items_center()
                .justify_start()
                .on_press(move || signals.overflow_open.set(false))
                .child(
                    view()
                        .w_full()
                        .max_w(px(PR_DETAIL_MAX_W))
                        .pt(px(54.0))
                        .pr(px(24.0))
                        .flex_row()
                        .justify_end()
                        .child(menu),
                ),
        );
    }

    root
}

enum PrTimelineItem<'a> {
    Review(&'a ForgeReview),
    Comment(&'a ForgeComment),
}

impl PrTimelineItem<'_> {
    fn timestamp_ms(&self) -> i64 {
        match self {
            Self::Review(r) => r.submitted_at_ms,
            Self::Comment(c) => c.created_at_ms,
        }
    }
}

fn render_review_thread_card(
    thread: &ForgeReviewThread,
    pr_num: u64,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
    allow_jump_to_file: bool,
) -> View {
    let locale = snap.locale;
    let location = match thread.line {
        Some(ln) => format!("{}:{ln}", thread.path),
        None => thread.path.clone(),
    };
    let (status_label, status_color) = if thread.is_resolved {
        (locale.tr("Resolved", "已解决", "已解決"), theme.success)
    } else if thread.is_outdated {
        (locale.tr("Outdated", "已过时", "已過時"), theme.fg_muted)
    } else {
        (locale.tr("Unresolved", "待处理", "待處理"), theme.warning)
    };

    let thread_id = thread.id.clone();
    let thread_id_reply_toggle = thread.id.clone();
    let thread_id_resolve = thread.id.clone();
    let thread_id_submit = thread.id.clone();
    let thread_path = thread.path.clone();
    let thread_path_jump = thread.path.clone();
    let thread_line = thread.line;
    let is_resolved = thread.is_resolved;
    let is_replying = signals.reply_thread_id.get().as_deref() == Some(thread.id.as_str());

    let first_author = thread
        .comments
        .first()
        .map(|c| c.author_login.clone())
        .unwrap_or_else(|| "reviewer".to_string());
    let combined_body = thread
        .comments
        .iter()
        .map(|c| format!("@{}: {}", c.author_login, c.body))
        .collect::<Vec<_>>()
        .join("\n");

    let b_quote = bridge.clone();
    let b_resolve = bridge.clone();
    let b_jump = bridge.clone();

    let location_el: AnyElement = if allow_jump_to_file {
        button()
            .on_press(move || {
                signals
                    .focused_diff_file
                    .set(Some(thread_path_jump.clone()));
                b_jump.send(ForgeHubCommand::SelectPrSubTab(PrSubTab::Files));
            })
            .min_w(px(0.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .hover(move |s| s.bg(theme.surface_hover))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                svg(icons::file_code())
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            )
            .child(
                text(location)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .into_element()
    } else {
        let anchor_label = match (thread.line, thread.side.as_deref()) {
            (Some(ln), Some(side)) if side.eq_ignore_ascii_case("LEFT") => format!("L{ln} · LEFT"),
            (Some(ln), _) => format!("L{ln}"),
            (None, _) => locale.tr("File note", "文件批注", "檔案批註").to_string(),
        };
        muted_chip(anchor_label, theme).into_element()
    };

    let mut header_left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .flex_1()
        .child(location_el)
        .child(status_pill(status_label, status_color, theme.dark));

    if !allow_jump_to_file && thread.is_resolved {
        let collapse_id = thread.id.clone();
        header_left = header_left.child(ghost_btn(
            locale.tr("Collapse", "收起", "收合"),
            None,
            false,
            false,
            theme,
            move || {
                let mut next = signals.expanded_resolved_threads.get_untracked();
                next.remove(&collapse_id);
                signals.expanded_resolved_threads.set(next);
            },
        ));
    }

    let header_actions = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .child(ghost_btn(
            locale.tr("Reply", "回复", "回覆"),
            Some(icons::corner_down_right()),
            is_replying,
            false,
            theme,
            move || {
                if signals.reply_thread_id.get_untracked().as_deref()
                    == Some(thread_id_reply_toggle.as_str())
                {
                    signals.reply_thread_id.set(None);
                } else {
                    signals.reply_thread_body.set(String::new());
                    signals
                        .reply_thread_id
                        .set(Some(thread_id_reply_toggle.clone()));
                }
            },
        ))
        .child(
            view()
                .min_w(px(82.0))
                .flex_row()
                .justify_end()
                .child(ghost_btn(
                    if is_resolved {
                        locale.tr("Reopen", "重新打开", "重新開啟")
                    } else {
                        locale.tr("Resolve", "解决", "解決")
                    },
                    Some(if is_resolved {
                        icons::refresh()
                    } else {
                        icons::check()
                    }),
                    false,
                    snap.busy_action,
                    theme,
                    move || {
                        b_resolve.send(ForgeHubCommand::SetReviewThreadResolved {
                            pr_number: pr_num,
                            thread_id: thread_id_resolve.clone(),
                            resolved: !is_resolved,
                        });
                    },
                )),
        )
        .child(ghost_btn(
            locale.tr("Quote", "引用", "引用"),
            Some(icons::quote()),
            false,
            false,
            theme,
            move || {
                let snippet = build_quote_review_thread_snippet(
                    pr_num,
                    &thread_path,
                    thread_line,
                    &first_author,
                    &combined_body,
                    &thread_id,
                );
                b_quote.send(ForgeHubCommand::InsertComposerSnippet(snippet));
            },
        ));

    let mut card = view()
        .w_full()
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(if allow_jump_to_file {
            theme.surface_subtle
        } else {
            theme.surface_card
        })
        .border(px(1.0))
        .border_color(if thread.is_resolved {
            theme.border_subtle
        } else {
            with_alpha(theme.warning, if theme.dark { 0.30 } else { 0.25 })
        })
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
                .child(header_actions),
        );

    for comment in &thread.comments {
        let c_rel = format_relative_time(comment.created_at_ms, snap.now_ms, locale);
        card = card.child(
            view()
                .w_full()
                .pt(px(8.0))
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .flex_col()
                .gap(px(5.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .min_w(px(0.0))
                                .child(user_avatar(&comment.author_login, 18.0, theme))
                                .child(
                                    text(format!("@{}", comment.author_login))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg_secondary)
                                        .truncate(),
                                ),
                        )
                        .child(text(c_rel).text_size(px(11.0)).text_color(theme.fg_muted)),
                )
                .child(markdown_view(
                    comment.body.clone(),
                    "",
                    theme,
                    bridge.clone(),
                )),
        );
    }

    if is_replying {
        let busy_action = snap.busy_action;
        let b_send = bridge.clone();
        let reply_btn_slot = dynamic(move || {
            let can_send = !busy_action && !signals.reply_thread_body.get().trim().is_empty();
            let b_send = b_send.clone();
            let thread_id_submit = thread_id_submit.clone();
            primary_btn(
                locale.tr("Reply", "发送回复", "送出回覆"),
                Some(icons::corner_down_right()),
                !can_send,
                theme,
                move || {
                    let body = signals.reply_thread_body.get_untracked();
                    if !body.trim().is_empty() {
                        b_send.send(ForgeHubCommand::ReplyReviewThread {
                            pr_number: pr_num,
                            thread_id: thread_id_submit.clone(),
                            body,
                        });
                        signals.reply_thread_body.set(String::new());
                        signals.reply_thread_id.set(None);
                    }
                },
            )
            .into_element()
        });

        card = card.child(
            view()
                .w_full()
                .pt(px(10.0))
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .value(move || signals.reply_thread_body.get())
                                .placeholder(locale.tr(
                                    "Write a reply (Markdown supported)",
                                    "输入回复内容（支持 Markdown）",
                                    "輸入回覆內容（支援 Markdown）",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| {
                                    signals.reply_thread_body.set(v.to_string());
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(ghost_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            theme,
                            move || {
                                signals.reply_thread_id.set(None);
                                signals.reply_thread_body.set(String::new());
                            },
                        ))
                        .child(reply_btn_slot),
                ),
        );
    }

    card
}

fn render_collapsed_resolved_thread_row(
    thread: &ForgeReviewThread,
    pr_num: u64,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
) -> View {
    let locale = snap.locale;
    let first_author = thread
        .comments
        .first()
        .map(|c| c.author_login.as_str())
        .unwrap_or("reviewer");
    let count = thread.comments.len();
    let expand_id = thread.id.clone();
    let reopen_id = thread.id.clone();
    let b_reopen = bridge.clone();

    view()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(theme.surface_subtle)
        .border(px(1.0))
        .border_color(theme.border_subtle)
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
                .gap(px(8.0))
                .child(
                    svg(icons::check())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(theme.success),
                )
                .child(
                    text(locale.tr_fmt(
                        "Resolved conversation · @{author} · {n} comments",
                        "已解决的评审讨论 · @{author} · {n} 条评论",
                        "已解決的評審討論 · @{author} · {n} 則評論",
                        &[
                            ("author", first_author.to_string()),
                            ("n", count.to_string()),
                        ],
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(ghost_btn(
                    locale.tr("Show", "展开", "展開"),
                    None,
                    false,
                    false,
                    theme,
                    move || {
                        let mut next = signals.expanded_resolved_threads.get_untracked();
                        next.insert(expand_id.clone());
                        signals.expanded_resolved_threads.set(next);
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Reopen", "重新打开", "重新開啟"),
                    Some(icons::refresh()),
                    false,
                    snap.busy_action,
                    theme,
                    move || {
                        b_reopen.send(ForgeHubCommand::SetReviewThreadResolved {
                            pr_number: pr_num,
                            thread_id: reopen_id.clone(),
                            resolved: false,
                        });
                    },
                )),
        )
}

fn render_pr_overview(
    mut col: View,
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
) -> View {
    let locale = snap.locale;
    let pr = &detail.summary;
    let pr_num = pr.number;
    let pr_rel_time = format_relative_time(pr.updated_at_ms, snap.now_ms, locale);

    // Description plate with author header bar + inline Markdown edit mode
    let is_editing_body = signals.editing_body.get();
    let seed_title = pr.title.clone();
    let seed_body = detail.body.clone();
    let orig_title = pr.title.clone();
    let orig_body = detail.body.clone();
    let b_save_edit = bridge.clone();

    let mut desc_header_right = view().flex_row().items_center().gap(px(8.0)).child(
        text(pr_rel_time)
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
    );
    if !is_editing_body {
        desc_header_right = desc_header_right.child(ghost_btn(
            locale.tr("Edit", "编辑", "編輯"),
            Some(icons::edit()),
            false,
            snap.busy_action,
            theme,
            move || {
                signals.edit_title_draft.set(seed_title.clone());
                signals.edit_body_draft.set(seed_body.clone());
                signals.editing_body.set(true);
            },
        ));
    }

    let desc_body_el: AnyElement = if is_editing_body {
        inline_entity_description_editor(
            signals.edit_title_draft,
            signals.edit_body_draft,
            snap.busy_action,
            locale,
            theme,
            move || {
                signals.editing_body.set(false);
            },
            move |next_title, next_body| {
                let title_opt = (next_title != orig_title).then_some(next_title);
                let body_opt = (next_body != orig_body).then_some(next_body);
                signals.editing_body.set(false);
                if title_opt.is_some() || body_opt.is_some() {
                    b_save_edit.send(ForgeHubCommand::UpdatePrMetadata {
                        pr_number: pr_num,
                        title: title_opt,
                        body: body_opt,
                        add_labels: Vec::new(),
                        remove_labels: Vec::new(),
                        add_assignees: Vec::new(),
                        remove_assignees: Vec::new(),
                    });
                }
            },
        )
        .into_element()
    } else {
        view()
            .w_full()
            .p(px(18.0))
            .child(markdown_view(
                detail.body.clone(),
                locale.tr("No description provided", "暂无描述", "暫無描述"),
                theme,
                bridge.clone(),
            ))
            .into_element()
    };

    col = col.child(
        view()
            .w_full()
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .overflow_hidden()
            .flex_col()
            .child(
                view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(10.0))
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
                            .gap(px(8.0))
                            .min_w(px(0.0))
                            .child(user_avatar(&pr.author_login, 22.0, theme))
                            .child(
                                text(format!("@{}", pr.author_login))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(muted_chip(locale.tr("Author", "作者", "作者"), theme)),
                    )
                    .child(desc_header_right),
            )
            .child(desc_body_el),
    );

    // Review threads
    if !detail.review_threads.is_empty() {
        let unresolved_count = detail
            .review_threads
            .iter()
            .filter(|t| !t.is_resolved)
            .count();
        let resolved_count = detail.review_threads.len().saturating_sub(unresolved_count);
        let show_resolved = unresolved_count == 0 || signals.show_resolved_threads.get();

        let mut section_left = view().flex_row().items_center().gap(px(8.0)).child(
            text(locale.tr_fmt(
                "Review Threads ({n})",
                "评审讨论 ({n})",
                "評審討論 ({n})",
                &[("n", detail.review_threads.len().to_string())],
            ))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        );
        if unresolved_count > 0 {
            section_left = section_left.child(status_pill(
                locale.tr_fmt(
                    "{n} unresolved",
                    "{n} 待处理",
                    "{n} 待處理",
                    &[("n", unresolved_count.to_string())],
                ),
                theme.warning,
                theme.dark,
            ));
        }

        let mut section_header = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(section_left);

        if resolved_count > 0 && unresolved_count > 0 {
            let currently_shown = signals.show_resolved_threads.get();
            let toggle_label = if currently_shown {
                locale.tr_fmt(
                    "Hide resolved ({n})",
                    "隐藏已解决 ({n})",
                    "隱藏已解決 ({n})",
                    &[("n", resolved_count.to_string())],
                )
            } else {
                locale.tr_fmt(
                    "Show resolved ({n})",
                    "显示已解决 ({n})",
                    "顯示已解決 ({n})",
                    &[("n", resolved_count.to_string())],
                )
            };
            section_header = section_header.child(ghost_btn(
                toggle_label,
                None,
                currently_shown,
                false,
                theme,
                move || signals.show_resolved_threads.set(!currently_shown),
            ));
        }

        let mut threads_col = view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
            .child(section_header);

        for thread in &detail.review_threads {
            if thread.is_resolved && !show_resolved {
                continue;
            }
            threads_col = threads_col.child(render_review_thread_card(
                thread,
                pr_num,
                snap,
                theme,
                bridge.clone(),
                signals,
                true,
            ));
        }

        col = col.child(threads_col);
    }

    // Unified chronological reviews & timeline comments feed
    let mut timeline_items: Vec<PrTimelineItem<'_>> =
        Vec::with_capacity(detail.reviews.len() + detail.timeline_comments.len());
    for review in &detail.reviews {
        timeline_items.push(PrTimelineItem::Review(review));
    }
    for comment in &detail.timeline_comments {
        timeline_items.push(PrTimelineItem::Comment(comment));
    }
    timeline_items.sort_by_key(PrTimelineItem::timestamp_ms);

    if !timeline_items.is_empty() {
        let mut activity_col = view().w_full().flex_col().gap(px(10.0)).child(
            text(locale.tr_fmt(
                "Activity ({n})",
                "评审与讨论 ({n})",
                "評審與討論 ({n})",
                &[("n", timeline_items.len().to_string())],
            ))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        );

        for item in timeline_items {
            match item {
                PrTimelineItem::Review(review) => {
                    let upper = review.state.to_ascii_uppercase();
                    let (verdict_icon, verdict_color, verdict_text) = match upper.as_str() {
                        "APPROVED" => (
                            icons::check_circle(),
                            theme.success,
                            locale.tr("approved these changes", "批准了此变更", "核准了此變更"),
                        ),
                        "CHANGES_REQUESTED" => (
                            icons::alert_circle(),
                            theme.danger,
                            locale.tr("requested changes", "请求修改", "請求修改"),
                        ),
                        "DISMISSED" => (
                            icons::x_circle(),
                            theme.fg_muted,
                            locale.tr("review dismissed", "评审已忽略", "評審已忽略"),
                        ),
                        _ => (
                            icons::message_square(),
                            theme.info,
                            locale.tr("reviewed", "提交了评审意见", "提交了評審意見"),
                        ),
                    };
                    let r_rel = format_relative_time(review.submitted_at_ms, snap.now_ms, locale);
                    let has_body = !review.body.trim().is_empty();
                    let badge_bg = with_alpha(verdict_color, if theme.dark { 0.18 } else { 0.12 });

                    let mut card = view()
                        .w_full()
                        .rounded(px(12.0))
                        .bg(theme.surface_subtle)
                        .overflow_hidden()
                        .flex_col()
                        .child(
                            view()
                                .w_full()
                                .px(px(14.0))
                                .py(px(10.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .child(
                                            view()
                                                .size(px(22.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(badge_bg)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    svg(verdict_icon)
                                                        .size(px(13.0))
                                                        .text_color(verdict_color),
                                                ),
                                        )
                                        .child(user_avatar(&review.author_login, 20.0, theme))
                                        .child(
                                            text(format!("@{}", review.author_login))
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            text(verdict_text)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(verdict_color)
                                                .truncate(),
                                        ),
                                )
                                .child(text(r_rel).text_size(px(11.0)).text_color(theme.fg_muted)),
                        );

                    if has_body {
                        card = card.child(
                            view()
                                .w_full()
                                .px(px(14.0))
                                .py(px(12.0))
                                .border_t(px(1.0))
                                .border_color(theme.border_subtle)
                                .child(markdown_view(
                                    review.body.clone(),
                                    "",
                                    theme,
                                    bridge.clone(),
                                )),
                        );
                    }

                    activity_col = activity_col.child(card);
                }
                PrTimelineItem::Comment(comment) => {
                    let c_rel = format_relative_time(comment.created_at_ms, snap.now_ms, locale);
                    activity_col = activity_col.child(
                        view()
                            .w_full()
                            .p(px(14.0))
                            .rounded(px(12.0))
                            .bg(theme.surface_subtle)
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
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(7.0))
                                            .min_w(px(0.0))
                                            .child(user_avatar(&comment.author_login, 20.0, theme))
                                            .child(
                                                text(format!("@{}", comment.author_login))
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.fg_secondary)
                                                    .truncate(),
                                            ),
                                    )
                                    .child(
                                        text(c_rel).text_size(px(11.0)).text_color(theme.fg_muted),
                                    ),
                            )
                            .child(markdown_view(
                                comment.body.clone(),
                                "",
                                theme,
                                bridge.clone(),
                            )),
                    );
                }
            }
        }
        col = col.child(activity_col);
    }

    // Queued local review drafts
    if !snap.selected_pr_drafts.is_empty() {
        let mut drafts_box = view()
            .w_full()
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(with_alpha(theme.info, if theme.dark { 0.12 } else { 0.07 }))
            .flex_col()
            .gap(px(8.0))
            .child(
                text(locale.tr_fmt(
                    "Queued Local Review Notes ({n})",
                    "待提交本地评审批注 ({n})",
                    "待提交本地評審批註 ({n})",
                    &[("n", snap.selected_pr_drafts.len().to_string())],
                ))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.info),
            );

        for d in &snap.selected_pr_drafts {
            let draft_id = d.id.clone();
            let b_del = bridge.clone();
            let loc = match d.line_number {
                Some(ln) => format!("{}:{ln}", d.file_path),
                None => d.file_path.clone(),
            };
            drafts_box = drafts_box.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(format!("{loc} — {}", d.body))
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(icon_btn(
                        icons::trash(),
                        24.0,
                        12.5,
                        theme.fg_muted,
                        None,
                        false,
                        theme,
                        move || b_del.send(ForgeHubCommand::DeleteReviewDraft(draft_id.clone())),
                    )),
            );
        }
        col = col.child(drafts_box);
    }

    // Clean review composer
    let has_drafts = !snap.selected_pr_drafts.is_empty();
    let busy_action = snap.busy_action;
    let b_comment = bridge.clone();
    let b_changes = bridge.clone();
    let b_approve = bridge.clone();
    let review_actions_slot = dynamic(move || {
        let can_submit_comment = !signals.review_comment.get().trim().is_empty() || has_drafts;
        let b_comment = b_comment.clone();
        let b_changes = b_changes.clone();
        let b_approve = b_approve.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Comment", "评论", "評論"),
                None,
                busy_action || !can_submit_comment,
                theme,
                move || {
                    let body = signals.review_comment.get_untracked();
                    if !body.trim().is_empty() || has_drafts {
                        signals.review_comment.set(String::new());
                        b_comment.send(ForgeHubCommand::SubmitPrReview {
                            event: ReviewEvent::Comment,
                            body,
                        });
                    }
                },
            ))
            .child(secondary_btn(
                locale.tr("Request Changes", "请求修改", "請求修改"),
                None,
                busy_action || !can_submit_comment,
                theme,
                move || {
                    let body = signals.review_comment.get_untracked();
                    if !body.trim().is_empty() || has_drafts {
                        signals.review_comment.set(String::new());
                        b_changes.send(ForgeHubCommand::SubmitPrReview {
                            event: ReviewEvent::RequestChanges,
                            body,
                        });
                    }
                },
            ))
            .child(primary_btn(
                locale.tr("Approve", "批准", "核准"),
                Some(icons::check()),
                busy_action,
                theme,
                move || {
                    let body = signals.review_comment.get_untracked();
                    signals.review_comment.set(String::new());
                    b_approve.send(ForgeHubCommand::SubmitPrReview {
                        event: ReviewEvent::Approve,
                        body,
                    });
                },
            ))
            .into_element()
    });

    col.child(
        view()
            .w_full()
            .rounded(px(12.0))
            .bg(theme.input_bg)
            .border(px(1.0))
            .border_color(theme.border)
            .flex_col()
            .overflow_hidden()
            .child(
                view().w_full().px(px(14.0)).py(px(11.0)).child(
                    input()
                        .w_full()
                        .multiline(true)
                        .min_h(px(74.0))
                        .value(move || signals.review_comment.get())
                        .placeholder(locale.tr(
                            "Write a review summary or comment (Markdown supported)",
                            "输入评审总结或评论（支持 Markdown）",
                            "輸入評審總結或評論（支援 Markdown）",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.fg)
                        .text_size(px(13.0))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| signals.review_comment.set(v.to_string())),
                ),
            )
            .child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(9.0))
                    .border_t(px(1.0))
                    .border_color(theme.border_subtle)
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(review_actions_slot),
            ),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_pr_inspector(
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    stack_info: Option<&PrStackInfo>,
    usage_badge: Option<&str>,
    is_open: bool,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let pr = &detail.summary;

    let mut rail = view().w(px(272.0)).flex_shrink_0().flex_col().gap(px(14.0));

    // 1. Merge Readiness summary card (for open / draft PRs)
    if is_open {
        let (merge_icon, merge_color, merge_label) = match pr
            .mergeable
            .as_deref()
            .map(str::to_ascii_uppercase)
            .as_deref()
        {
            Some("MERGEABLE") => (
                icons::check_circle(),
                theme.success,
                locale.tr("No merge conflicts", "无合并冲突", "無合併衝突"),
            ),
            Some("CONFLICTING") => (
                icons::alert_circle(),
                theme.danger,
                locale.tr("Has merge conflicts", "存在合并冲突", "存在合併衝突"),
            ),
            _ => (
                icons::clock(),
                theme.fg_muted,
                locale.tr(
                    "Checking merge status",
                    "正在检测合并状态",
                    "正在偵測合併狀態",
                ),
            ),
        };

        let checks_total = if !detail.checks.is_empty() {
            detail.checks.len() as u32
        } else {
            pr.checks_total
        };
        let checks_passed = if !detail.checks.is_empty() {
            detail
                .checks
                .iter()
                .filter(|c| c.status == CheckRollupState::Passing)
                .count() as u32
        } else {
            pr.checks_passed
        };
        let checks_summary = if checks_total > 0 {
            locale.tr_fmt(
                "{p}/{t} checks passed",
                "检查 {p}/{t} 项通过",
                "檢查 {p}/{t} 項通過",
                &[
                    ("p", checks_passed.to_string()),
                    ("t", checks_total.to_string()),
                ],
            )
        } else {
            check_state_label(pr.check_rollup, locale).to_string()
        };

        let mut readiness = view()
            .w_full()
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .flex_col()
            .gap(px(10.0))
            .child(inspector_section_title(
                locale.tr("Merge Readiness", "合并就绪状态", "合併就緒狀態"),
                theme,
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(svg(merge_icon).size(px(14.0)).text_color(merge_color))
                    .child(
                        text(merge_label)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg(check_state_icon(pr.check_rollup))
                            .size(px(14.0))
                            .text_color(check_state_color(pr.check_rollup, theme)),
                    )
                    .child(
                        text(checks_summary)
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                    ),
            );

        if let Some(decision) = pr.review_decision.as_deref().filter(|d| !d.is_empty()) {
            let (rev_icon, rev_color) = match decision.to_ascii_uppercase().as_str() {
                "APPROVED" => (icons::check_circle(), theme.success),
                "CHANGES_REQUESTED" => (icons::alert_circle(), theme.danger),
                _ => (icons::clock(), theme.fg_muted),
            };
            readiness = readiness.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(svg(rev_icon).size(px(14.0)).text_color(rev_color))
                    .child(
                        text(review_decision_label(decision, locale))
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                    ),
            );
        }

        if pr.unresolved_thread_count > 0 {
            readiness = readiness.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg(icons::message_square())
                            .size(px(13.5))
                            .text_color(theme.warning),
                    )
                    .child(
                        text(locale.tr_fmt(
                            "{n} unresolved threads",
                            "{n} 条待处理评审讨论",
                            "{n} 條待處理評審討論",
                            &[("n", pr.unresolved_thread_count.to_string())],
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary),
                    ),
            );
        }

        if pr.state != ChangeRequestState::Draft {
            let b_merge = bridge.clone();
            readiness = readiness.child(view().w_full().pt(px(4.0)).child(secondary_btn(
                locale.tr("Merge Pull Request", "合并拉取请求", "合併拉取請求"),
                Some(icons::git_merge()),
                snap.busy_action,
                theme,
                move || b_merge.send(ForgeHubCommand::OpenMergeModal),
            )));
        }

        rail = rail.child(readiness);
    }

    // 2. Reviewers (submitted latest verdict + requested reviewers)
    let mut reviewer_states: BTreeMap<String, String> = BTreeMap::new();
    for rev in &detail.reviews {
        if !rev.author_login.is_empty() {
            reviewer_states.insert(rev.author_login.clone(), rev.state.to_ascii_uppercase());
        }
    }
    for req in &detail.requested_reviewers {
        if !req.is_empty() {
            reviewer_states
                .entry(req.clone())
                .or_insert_with(|| "PENDING".to_string());
        }
    }

    let mut reviewers_sec = view()
        .w_full()
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .flex_col()
        .gap(px(12.0));

    // Reviewers block
    let mut rev_block = view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .child(inspector_section_title(
            locale.tr("Reviewers", "评审人", "評審人"),
            theme,
        ));
    if reviewer_states.is_empty() {
        rev_block = rev_block.child(
            text(locale.tr("No reviewers", "暂无评审人", "暫無評審人"))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        );
    } else {
        for (login, state) in &reviewer_states {
            let (st_icon, st_color) = match state.as_str() {
                "APPROVED" => (icons::check_circle(), theme.success),
                "CHANGES_REQUESTED" => (icons::alert_circle(), theme.danger),
                "COMMENTED" => (icons::message_square(), theme.info),
                "DISMISSED" => (icons::x_circle(), theme.fg_muted),
                _ => (icons::clock(), theme.fg_muted),
            };
            rev_block = rev_block.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .child(user_avatar(login, 20.0, theme))
                            .child(
                                text(format!("@{login}"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            ),
                    )
                    .child(svg(st_icon).size(px(13.5)).text_color(st_color)),
            );
        }
    }
    reviewers_sec = reviewers_sec.child(rev_block);

    // Collect participant logins for quick-pick assignee suggestions
    let mut suggested_logins: Vec<String> = Vec::new();
    let mut push_login = |login: &str| {
        let trimmed = login.trim();
        if !trimmed.is_empty()
            && !suggested_logins
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            suggested_logins.push(trimmed.to_string());
        }
    };
    if let Some(me) = snap
        .readiness
        .as_ref()
        .and_then(|r| r.active_login.as_deref())
    {
        push_login(me);
    }
    push_login(&pr.author_login);
    for login in reviewer_states.keys() {
        push_login(login);
    }
    for c in &detail.timeline_comments {
        push_login(&c.author_login);
    }
    for t in &detail.review_threads {
        for c in &t.comments {
            push_login(&c.author_login);
        }
    }

    let pr_num = pr.number;
    let active_login = snap
        .readiness
        .as_ref()
        .and_then(|r| r.active_login.as_deref());
    let b_add_assignee = bridge.clone();
    let b_rm_assignee = bridge.clone();
    let assign_block = inspector_assignees_editor(
        &detail.assignees,
        active_login,
        &suggested_logins,
        signals.adding_assignee,
        signals.assignee_input,
        snap.busy_action,
        locale,
        theme,
        true,
        move |add_assignees| {
            b_add_assignee.send(ForgeHubCommand::UpdatePrMetadata {
                pr_number: pr_num,
                title: None,
                body: None,
                add_labels: Vec::new(),
                remove_labels: Vec::new(),
                add_assignees,
                remove_assignees: Vec::new(),
            });
        },
        move |login| {
            b_rm_assignee.send(ForgeHubCommand::UpdatePrMetadata {
                pr_number: pr_num,
                title: None,
                body: None,
                add_labels: Vec::new(),
                remove_labels: Vec::new(),
                add_assignees: Vec::new(),
                remove_assignees: vec![login],
            });
        },
    );
    reviewers_sec = reviewers_sec.child(assign_block);

    let suggested_labels = collect_repo_label_suggestions(snap, &detail.labels);
    let b_add_label = bridge.clone();
    let b_rm_label = bridge.clone();
    let labels_block = inspector_labels_editor(
        &detail.labels,
        &suggested_labels,
        signals.adding_label,
        signals.label_input,
        snap.busy_action,
        locale,
        theme,
        move |add_labels| {
            b_add_label.send(ForgeHubCommand::UpdatePrMetadata {
                pr_number: pr_num,
                title: None,
                body: None,
                add_labels,
                remove_labels: Vec::new(),
                add_assignees: Vec::new(),
                remove_assignees: Vec::new(),
            });
        },
        move |lbl| {
            b_rm_label.send(ForgeHubCommand::UpdatePrMetadata {
                pr_number: pr_num,
                title: None,
                body: None,
                add_labels: Vec::new(),
                remove_labels: vec![lbl],
                add_assignees: Vec::new(),
                remove_assignees: Vec::new(),
            });
        },
    );
    reviewers_sec = reviewers_sec.child(labels_block);

    rail = rail.child(reviewers_sec);

    // 3. Branch, Commit & Diff Statistics
    let short_sha: String = pr.head_sha.chars().take(7).collect();
    let full_sha = pr.head_sha.clone();
    let sha_toast = locale
        .tr("Commit SHA copied", "已复制提交 SHA", "已複製提交 SHA")
        .to_string();
    let b_copy_sha = bridge.clone();

    let mut stats_card = view()
        .w_full()
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .flex_col()
        .gap(px(8.0))
        .child(inspector_section_title(
            locale.tr("Details", "变更概览", "變更概覽"),
            theme,
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Commits", "提交数", "提交數"))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(detail.commits_count.to_string())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Changed files", "变更文件", "變更檔案"))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            text(pr.changed_files.to_string())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(format!("+{}", pr.additions))
                                .text_size(px(11.5))
                                .text_color(theme.success),
                        )
                        .child(
                            text(format!("-{}", pr.deletions))
                                .text_size(px(11.5))
                                .text_color(theme.danger),
                        ),
                ),
        );

    if !short_sha.is_empty() {
        stats_card = stats_card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Head commit", "最新提交", "最新提交"))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            svg(icons::git_commit())
                                .size(px(12.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(short_sha)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(icon_btn(
                            icons::copy(),
                            20.0,
                            11.0,
                            theme.fg_muted,
                            None,
                            false,
                            theme,
                            move || {
                                b_copy_sha.send(ForgeHubCommand::CopyText {
                                    text: full_sha.clone(),
                                    toast: sha_toast.clone(),
                                });
                            },
                        )),
                ),
        );
    }

    if let Some(st) = stack_info {
        stats_card = stats_card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("PR Stack", "堆叠顺序", "堆疊順序"))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(muted_chip(
                    format!("{}/{}", st.stack_position, st.stack_size),
                    theme,
                )),
        );
    }

    rail = rail.child(stats_card);

    // 4. Linked Issues & Vibex Attribution
    let has_linked = !pr.linked_issue_numbers.is_empty() || usage_badge.is_some();
    if has_linked {
        let mut ctx_card = view()
            .w_full()
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .flex_col()
            .gap(px(10.0));

        if !pr.linked_issue_numbers.is_empty() {
            let mut issue_chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
            for &num in &pr.linked_issue_numbers {
                let b_link = bridge.clone();
                let hover = theme.surface_hover;
                issue_chips = issue_chips.child(
                    button()
                        .on_press(move || b_link.send(ForgeHubCommand::OpenLinkedIssue(num)))
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.surface_card)
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .hover(move |s| s.bg(hover))
                        .child(
                            svg(icons::circle_dot())
                                .size(px(11.5))
                                .text_color(theme.success),
                        )
                        .child(
                            text(format!("#{num}"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        ),
                );
            }
            ctx_card = ctx_card
                .child(inspector_section_title(
                    locale.tr("Linked Issues", "关联议题", "關聯議題"),
                    theme,
                ))
                .child(issue_chips);
        }

        if let Some(usage) = usage_badge {
            let mut u_block = view().w_full().flex_col().gap(px(6.0));
            if !pr.linked_issue_numbers.is_empty() {
                u_block = u_block
                    .pt(px(10.0))
                    .border_t(px(1.0))
                    .border_color(theme.border_subtle);
            }
            u_block = u_block
                .child(inspector_section_title(
                    locale.tr("Vibex Context", "Vibex 关联会话", "Vibex 關聯會話"),
                    theme,
                ))
                .child(
                    text(usage.to_string())
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary),
                );
            ctx_card = ctx_card.child(u_block);
        }

        rail = rail.child(ctx_card);
    }

    rail
}

fn render_pr_checks(
    mut col: View,
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> View {
    let locale = snap.locale;
    if detail.checks.is_empty() {
        return col.child(
            view().w_full().py(px(32.0)).items_center().child(
                text(locale.tr(
                    "No checks reported for this pull request",
                    "此 Pull Request 暂无检查项",
                    "此 Pull Request 暫無檢查項",
                ))
                .text_size(px(13.0))
                .text_color(theme.fg_muted),
            ),
        );
    }

    let passing = detail
        .checks
        .iter()
        .filter(|c| c.status == CheckRollupState::Passing)
        .count();
    let failing = detail
        .checks
        .iter()
        .filter(|c| {
            matches!(
                c.status,
                CheckRollupState::Failing | CheckRollupState::Cancelled
            )
        })
        .count();
    let pending = detail
        .checks
        .iter()
        .filter(|c| c.status == CheckRollupState::Pending)
        .count();

    col = col.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(status_pill(
                check_state_label(detail.summary.check_rollup, locale),
                check_state_color(detail.summary.check_rollup, theme),
                theme.dark,
            ))
            .child(
                text(locale.tr_fmt(
                    "{p} passed · {f} failed · {w} pending",
                    "{p} 项通过 · {f} 项失败 · {w} 项运行中",
                    "{p} 項通過 · {f} 項失敗 · {w} 項執行中",
                    &[
                        ("p", passing.to_string()),
                        ("f", failing.to_string()),
                        ("w", pending.to_string()),
                    ],
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            ),
    );

    let mut list_plate = view()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .flex_col()
        .overflow_hidden();

    for (idx, chk) in detail.checks.iter().enumerate() {
        let is_fail = chk.status == CheckRollupState::Failing;
        let color = check_state_color(chk.status, theme);
        let icon = check_state_icon(chk.status);
        let duration_label = match (chk.started_at_ms, chk.completed_at_ms) {
            (Some(start), Some(end)) => format_duration_ms(start, end),
            _ => None,
        };
        let sub_meta = match (chk.workflow_name.as_deref(), duration_label.as_deref()) {
            (Some(wf), Some(dur)) => Some(format!("{wf} · {dur}")),
            (Some(wf), None) => Some(wf.to_string()),
            (None, Some(dur)) => Some(dur.to_string()),
            (None, None) => None,
        };

        let mut row = view()
            .w_full()
            .px(px(14.0))
            .py(px(11.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0));

        if idx > 0 {
            row = row.border_t(px(1.0)).border_color(theme.border_subtle);
        }

        let mut left = view()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .min_w(px(0.0))
            .flex_1()
            .child(svg(icon).size(px(15.0)).text_color(color));

        let mut title_col = view()
            .flex_col()
            .gap(px(2.0))
            .min_w(px(0.0))
            .flex_1()
            .child(
                text(chk.name.clone())
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            );
        if let Some(meta) = sub_meta {
            title_col = title_col.child(
                text(meta)
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }
        left = left.child(title_col);
        row = row.child(left);

        let mut right_actions = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0();
        let mut has_right_actions = false;

        if is_fail && let Some(rid) = chk.run_id {
            let repo_log = detail.summary.repo.clone();
            let repo_rerun = detail.summary.repo.clone();
            let repo_fix = detail.summary.repo.clone();
            let b_log = bridge.clone();
            let b_rerun = bridge.clone();
            let b_fix = bridge.clone();

            right_actions = right_actions
                .child(ghost_btn(
                    locale.tr("Inspect Log", "查看日志", "檢視日誌"),
                    None,
                    false,
                    snap.busy_action,
                    theme,
                    move || {
                        b_log.send(ForgeHubCommand::LoadFailedCiLog {
                            run_id: rid,
                            repo: Some(repo_log.clone()),
                            send_to_agent: false,
                        });
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Rerun", "重跑", "重跑"),
                    None,
                    false,
                    snap.busy_action,
                    theme,
                    move || {
                        b_rerun.send(ForgeHubCommand::RerunCiRun {
                            run_id: rid,
                            repo: Some(repo_rerun.clone()),
                        });
                    },
                ))
                .child(secondary_btn(
                    locale.tr("Fix with Agent", "Agent 修复", "Agent 修復"),
                    Some(icons::sparkles()),
                    snap.busy_action,
                    theme,
                    move || {
                        b_fix.send(ForgeHubCommand::LoadFailedCiLog {
                            run_id: rid,
                            repo: Some(repo_fix.clone()),
                            send_to_agent: true,
                        });
                    },
                ));
            has_right_actions = true;
        }

        if let Some(details_url) = chk.details_url.as_ref().filter(|u| !u.is_empty()) {
            let url = details_url.clone();
            let b_ext = bridge.clone();
            right_actions = right_actions.child(icon_btn(
                icons::external_link(),
                26.0,
                13.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_ext.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
            ));
            has_right_actions = true;
        }

        if has_right_actions {
            row = row.child(right_actions);
        }

        list_plate = list_plate.child(row);
    }

    col = col.child(list_plate);

    if let Some(tail) = snap.selected_log_tail.as_ref() {
        col = col.child(render_redacted_log_card(tail, locale, theme));
    }

    col
}

fn diff_status_badge_meta(status: &str, theme: ForgeTheme) -> (&'static str, Hsla) {
    match status.to_ascii_lowercase().as_str() {
        "added" | "a" => ("A", theme.success),
        "removed" | "deleted" | "d" => ("D", theme.danger),
        "renamed" | "copied" | "r" => ("R", theme.merged),
        _ => ("M", theme.info),
    }
}

fn split_dir_and_name(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", path),
    }
}

fn render_pr_file_tree(
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    signals: PrDetailSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let filter_val = signals.file_tree_filter.get();
    let filter_lower = filter_val.trim().to_ascii_lowercase();
    let focused = signals.focused_diff_file.get();
    let collapsed_dirs = signals.collapsed_dirs.get();

    let total_files = snap.selected_pr_diff.len();
    let viewed_count = snap.selected_pr_diff.iter().filter(|f| f.viewed).count();
    let total_add: u32 = snap.selected_pr_diff.iter().map(|f| f.additions).sum();
    let total_del: u32 = snap.selected_pr_diff.iter().map(|f| f.deletions).sum();

    let mut unresolved_by_file: HashMap<&str, usize> = HashMap::new();
    for thread in &detail.review_threads {
        if !thread.is_resolved {
            *unresolved_by_file.entry(thread.path.as_str()).or_insert(0) += 1;
        }
    }

    let filtered_files: Vec<&ForgeDiffFile> = snap
        .selected_pr_diff
        .iter()
        .filter(|f| filter_lower.is_empty() || f.path.to_ascii_lowercase().contains(&filter_lower))
        .collect();

    // Group files by parent directory while preserving clean alphabetical ordering.
    let mut dirs: BTreeMap<String, Vec<&ForgeDiffFile>> = BTreeMap::new();
    for file in &filtered_files {
        let (dir, _) = split_dir_and_name(&file.path);
        dirs.entry(dir.to_string()).or_default().push(*file);
    }

    let search_bar = view()
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(7.5))
        .bg(theme.input_bg)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            svg(icons::search())
                .size(px(12.5))
                .text_color(theme.fg_muted),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                input()
                    .w_full()
                    .value(filter_val.clone())
                    .placeholder(locale.tr("Filter files", "筛选文件", "篩選檔案"))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.fg)
                    .text_size(px(12.0))
                    .text_color(theme.fg)
                    .on_change(move |v: &str| {
                        signals.file_tree_filter.set(v.to_string());
                    }),
            ),
        )
        .child(if !filter_val.trim().is_empty() {
            icon_btn(
                icons::x_mark(),
                18.0,
                11.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || signals.file_tree_filter.set(String::new()),
            )
            .into_element()
        } else {
            view().into_element()
        });

    let all_selected = focused.is_none();
    let mut tree_col = view().w_full().flex_col().p(px(8.0)).gap(px(2.0)).child(
        button()
            .on_press(move || signals.focused_diff_file.set(None))
            .w_full()
            .px(px(8.0))
            .py(px(6.5))
            .rounded(px(7.0))
            .bg(if all_selected {
                theme.surface_active
            } else {
                rgba(0x00000000).into()
            })
            .hover(move |s| {
                s.bg(if all_selected {
                    theme.surface_active
                } else {
                    theme.surface_hover
                })
            })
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
                    .child(
                        svg(icons::layers())
                            .size(px(12.5))
                            .flex_shrink_0()
                            .text_color(if all_selected {
                                theme.fg
                            } else {
                                theme.fg_muted
                            }),
                    )
                    .child(
                        text(locale.tr_fmt(
                            "All files ({n})",
                            "全部文件 ({n})",
                            "全部檔案 ({n})",
                            &[("n", total_files.to_string())],
                        ))
                        .text_size(px(12.0))
                        .font_weight(if all_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if all_selected {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        })
                        .truncate(),
                    ),
            )
            .child(
                text(format!("{viewed_count}/{total_files}"))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted),
            ),
    );

    if filtered_files.is_empty() {
        tree_col = tree_col.child(
            view().w_full().py(px(18.0)).items_center().child(
                text(locale.tr("No matching files", "无匹配文件", "無符合檔案"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            ),
        );
    }

    for (dir_path, dir_files) in dirs {
        let is_root = dir_path.is_empty();
        let is_collapsed = !is_root && collapsed_dirs.contains(&dir_path);

        if !is_root {
            let dir_key = dir_path.clone();
            tree_col = tree_col.child(
                button()
                    .on_press(move || {
                        let mut next = signals.collapsed_dirs.get_untracked();
                        if !next.remove(&dir_key) {
                            next.insert(dir_key.clone());
                        }
                        signals.collapsed_dirs.set(next);
                    })
                    .w_full()
                    .mt(px(4.0))
                    .px(px(6.0))
                    .py(px(4.5))
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        svg(if is_collapsed {
                            icons::chevron_right()
                        } else {
                            icons::chevron_down()
                        })
                        .size(px(11.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                    )
                    .child(
                        svg(icons::folder())
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(dir_path.clone())
                            .flex_1()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }

        if !is_collapsed {
            for file in dir_files {
                let path = file.path.clone();
                let (_, file_name) = split_dir_and_name(&path);
                let is_selected = focused.as_deref() == Some(path.as_str());
                let (badge_letter, badge_color) = diff_status_badge_meta(&file.status, theme);
                let click_path = path.clone();

                let mut file_row = button()
                    .on_press(move || {
                        if signals.focused_diff_file.get_untracked().as_deref()
                            == Some(click_path.as_str())
                        {
                            signals.focused_diff_file.set(None);
                        } else {
                            signals.focused_diff_file.set(Some(click_path.clone()));
                        }
                    })
                    .w_full()
                    .pl(px(if is_root { 8.0 } else { 20.0 }))
                    .pr(px(7.0))
                    .py(px(5.5))
                    .rounded(px(6.5))
                    .bg(if is_selected {
                        theme.surface_active
                    } else {
                        rgba(0x00000000).into()
                    })
                    .hover(move |s| {
                        s.bg(if is_selected {
                            theme.surface_active
                        } else {
                            theme.surface_hover
                        })
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .size(px(16.0))
                                    .flex_shrink_0()
                                    .rounded(px(4.0))
                                    .bg(with_alpha(
                                        badge_color,
                                        if theme.dark { 0.18 } else { 0.13 },
                                    ))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(badge_letter)
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(badge_color),
                                    ),
                            )
                            .child(
                                text(file_name.to_string())
                                    .flex_1()
                                    .text_size(px(12.0))
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if file.viewed && !is_selected {
                                        theme.fg_muted
                                    } else {
                                        theme.fg
                                    })
                                    .truncate(),
                            ),
                    );

                let mut right_meta = view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0();

                if let Some(&unresolved_n) = unresolved_by_file.get(path.as_str()) {
                    right_meta = right_meta.child(
                        view()
                            .px(px(5.0))
                            .py(px(1.5))
                            .rounded(px(999.0))
                            .bg(with_alpha(
                                theme.warning,
                                if theme.dark { 0.20 } else { 0.14 },
                            ))
                            .flex_row()
                            .items_center()
                            .gap(px(2.5))
                            .child(
                                svg(icons::message_square())
                                    .size(px(9.5))
                                    .text_color(theme.warning),
                            )
                            .child(
                                text(unresolved_n.to_string())
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.warning),
                            ),
                    );
                }

                if file.viewed {
                    right_meta = right_meta
                        .child(svg(icons::check()).size(px(11.0)).text_color(theme.success));
                }
                if file.additions > 0 {
                    right_meta = right_meta.child(
                        text(format!("+{}", file.additions))
                            .text_size(px(10.5))
                            .text_color(theme.success),
                    );
                }
                if file.deletions > 0 {
                    right_meta = right_meta.child(
                        text(format!("-{}", file.deletions))
                            .text_size(px(10.5))
                            .text_color(theme.danger),
                    );
                }

                file_row = file_row.child(right_meta);
                tree_col = tree_col.child(file_row);
            }
        }
    }

    view()
        .w(px(256.0))
        .h_full()
        .flex_shrink_0()
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .flex_col()
        .child(
            view()
                .w_full()
                .p(px(10.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .child(search_bar),
        )
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(tree_col))
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(8.0))
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr_fmt(
                        "{v}/{t} viewed",
                        "已阅 {v}/{t}",
                        "已閱 {v}/{t}",
                        &[
                            ("v", viewed_count.to_string()),
                            ("t", total_files.to_string()),
                        ],
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            text(format!("+{total_add}"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.success),
                        )
                        .child(
                            text(format!("-{total_del}"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.danger),
                        ),
                ),
        )
}

fn render_pr_files(
    mut col: View,
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
    show_tree_sidebar: bool,
) -> View {
    let locale = snap.locale;
    let pr_num = detail.summary.number;

    if snap.selected_pr_diff.is_empty() {
        if snap.diff_loading {
            col = col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().size(px(6.5)).rounded_full().bg(theme.info))
                    .child(
                        text(locale.tr(
                            "Loading changed files",
                            "正在加载变更文件",
                            "正在載入變更檔案",
                        ))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                    ),
            );
            for _ in 0..3 {
                col = col.child(
                    view()
                        .w_full()
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .p(px(14.0))
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            view()
                                .w_full()
                                .max_w(px(260.0))
                                .h(px(13.0))
                                .rounded(px(4.0))
                                .bg(with_alpha(theme.border_strong, 0.45)),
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
                                .max_w(px(420.0))
                                .h(px(10.0))
                                .rounded(px(4.0))
                                .bg(with_alpha(theme.border, 0.45)),
                        )
                        .child(
                            view()
                                .w_full()
                                .max_w(px(320.0))
                                .h(px(10.0))
                                .rounded(px(4.0))
                                .bg(with_alpha(theme.border, 0.40)),
                        ),
                );
            }
            return col;
        }
        return col.child(
            view().w_full().py(px(32.0)).items_center().child(
                text(locale.tr(
                    "No changed files loaded for this pull request",
                    "暂无已加载的变更文件",
                    "暫無已載入的變更檔案",
                ))
                .text_size(px(13.0))
                .text_color(theme.fg_muted),
            ),
        );
    }

    let viewed_count = snap.selected_pr_diff.iter().filter(|f| f.viewed).count();
    let total_files = snap.selected_pr_diff.len();
    let focused_file = signals.focused_diff_file.get();
    let filter_val = signals.file_tree_filter.get();
    let filter_lower = filter_val.trim().to_ascii_lowercase();
    let expanded_files = signals.expanded_diff_files.get();

    // Compact inline file selector when viewport is too narrow for the left tree sidebar.
    if !show_tree_sidebar {
        let mut narrow_bar = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0))
            .child(
                view()
                    .w(px(190.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.input_bg)
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        svg(icons::search())
                            .size(px(12.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            input()
                                .w_full()
                                .value(filter_val.clone())
                                .placeholder(locale.tr("Filter files", "筛选文件", "篩選檔案"))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| {
                                    signals.file_tree_filter.set(v.to_string());
                                }),
                        ),
                    ),
            );
        if focused_file.is_some() {
            narrow_bar = narrow_bar.child(ghost_btn(
                locale.tr("All files", "全部文件", "全部檔案"),
                None,
                false,
                false,
                theme,
                move || signals.focused_diff_file.set(None),
            ));
        }
        col = col.child(narrow_bar);
    }

    // Top summary bar / focused file navigation bar
    if let Some(ref focused_path) = focused_file {
        let idx_opt = snap
            .selected_pr_diff
            .iter()
            .position(|f| f.path == *focused_path);
        let prev_path = idx_opt
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| snap.selected_pr_diff.get(i))
            .map(|f| f.path.clone());
        let next_path = idx_opt
            .and_then(|i| snap.selected_pr_diff.get(i + 1))
            .map(|f| f.path.clone());
        let pos_label = idx_opt
            .map(|i| format!("{} / {}", i + 1, total_files))
            .unwrap_or_default();

        let mut nav_actions = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0();

        if let Some(prev) = prev_path {
            nav_actions = nav_actions.child(ghost_btn(
                locale.tr("Prev", "上一个", "上一個"),
                None,
                false,
                false,
                theme,
                move || signals.focused_diff_file.set(Some(prev.clone())),
            ));
        }
        if let Some(next) = next_path {
            nav_actions = nav_actions.child(ghost_btn(
                locale.tr("Next", "下一个", "下一個"),
                None,
                false,
                false,
                theme,
                move || signals.focused_diff_file.set(Some(next.clone())),
            ));
        }
        nav_actions = nav_actions.child(ghost_btn(
            locale.tr("Show all", "显示全部", "顯示全部"),
            None,
            false,
            false,
            theme,
            move || signals.focused_diff_file.set(None),
        ));

        col = col.child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .bg(with_alpha(theme.info, if theme.dark { 0.12 } else { 0.08 }))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(muted_chip(pos_label, theme))
                        .child(
                            text(focused_path.clone())
                                .flex_1()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(nav_actions),
        );
    } else {
        col = col.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr_fmt(
                        "{v} of {t} files viewed · click any diff line to add a note",
                        "已审阅 {v} / {t} 个文件 · 点击任意代码行可添加批注",
                        "已審閱 {v} / {t} 個檔案 · 點擊任意程式碼行可新增批註",
                        &[
                            ("v", viewed_count.to_string()),
                            ("t", total_files.to_string()),
                        ],
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    let code_font: SharedString = snap
        .appearance
        .code_font_family
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(|f| SharedString::from(f.to_string()))
        .unwrap_or_else(|| SharedString::from("monospace"));
    let code_px = (snap.appearance.code_font_base_px() - 0.5).clamp(10.5, 16.0);
    let line_h = (code_px * 1.52).round();

    let active_draft_file = signals.draft_target_file.get();
    let visible_files: Vec<&ForgeDiffFile> = snap
        .selected_pr_diff
        .iter()
        .filter(|file| {
            if let Some(ref target) = focused_file {
                file.path == *target
            } else {
                filter_lower.is_empty() || file.path.to_ascii_lowercase().contains(&filter_lower)
            }
        })
        .collect();

    if visible_files.is_empty() {
        return col.child(
            view().w_full().py(px(28.0)).items_center().child(
                text(locale.tr(
                    "No files match the current filter",
                    "当前筛选条件下无匹配文件",
                    "目前篩選條件下無符合檔案",
                ))
                .text_size(px(12.5))
                .text_color(theme.fg_muted),
            ),
        );
    }

    let mut threads_by_file: HashMap<&str, Vec<&ForgeReviewThread>> = HashMap::new();
    for thread in &detail.review_threads {
        threads_by_file
            .entry(thread.path.as_str())
            .or_default()
            .push(thread);
    }
    let expanded_resolved = signals.expanded_resolved_threads.get();

    for file in visible_files {
        let path = file.path.clone();
        let viewed = file.viewed;
        let is_drafting = active_draft_file.as_deref() == Some(path.as_str());
        let is_focused = focused_file.as_deref() == Some(path.as_str());
        let is_expanded_full = is_focused || expanded_files.contains(&path);
        let file_threads = threads_by_file
            .get(path.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let unresolved_in_file = file_threads.iter().filter(|t| !t.is_resolved).count();
        let (badge_letter, badge_color) = diff_status_badge_meta(&file.status, theme);
        let display_path = match file.previous_path.as_deref() {
            Some(prev) if !prev.is_empty() && prev != path => format!("{prev} -> {path}"),
            _ => path.clone(),
        };
        let patch_preview: String = file
            .patch
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(1200)
            .collect();

        let p_viewed = path.clone();
        let p_quote = path.clone();
        let p_note = path.clone();
        let b_viewed = bridge.clone();
        let b_quote = bridge.clone();

        let mut header_left = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w(px(0.0))
            .flex_1()
            .child(
                view()
                    .size(px(18.0))
                    .flex_shrink_0()
                    .rounded(px(4.5))
                    .bg(with_alpha(
                        badge_color,
                        if theme.dark { 0.18 } else { 0.13 },
                    ))
                    .items_center()
                    .justify_center()
                    .child(
                        text(badge_letter)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(badge_color),
                    ),
            )
            .child(
                text(display_path)
                    .flex_1()
                    .font_family(code_font.clone())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if viewed { theme.fg_muted } else { theme.fg })
                    .truncate(),
            );

        if unresolved_in_file > 0 {
            header_left = header_left.child(status_pill(
                locale.tr_fmt(
                    "{n} unresolved",
                    "{n} 待处理",
                    "{n} 待處理",
                    &[("n", unresolved_in_file.to_string())],
                ),
                theme.warning,
                theme.dark,
            ));
        }

        header_left = header_left.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(
                    text(format!("+{}", file.additions))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                )
                .child(
                    text(format!("-{}", file.deletions))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger),
                ),
        );

        let mut file_card = view()
            .w_full()
            .rounded(px(12.0))
            .bg(theme.surface_card)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .overflow_hidden()
            .flex_col()
            // File header bar
            .child(
                view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(9.0))
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(header_left)
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(ghost_btn(
                                locale.tr("Viewed", "已审阅", "已審閱"),
                                Some(icons::check()),
                                viewed,
                                false,
                                theme,
                                move || {
                                    b_viewed.send(ForgeHubCommand::ToggleFileViewed {
                                        file_path: p_viewed.clone(),
                                        currently_viewed: viewed,
                                    });
                                },
                            ))
                            .child(ghost_btn(
                                locale.tr("Quote", "引用", "引用"),
                                Some(icons::quote()),
                                false,
                                false,
                                theme,
                                move || {
                                    let snippet = build_quote_diff_snippet(
                                        pr_num,
                                        &p_quote,
                                        None,
                                        &patch_preview,
                                    );
                                    b_quote.send(ForgeHubCommand::InsertComposerSnippet(snippet));
                                },
                            ))
                            .child(ghost_btn(
                                locale.tr("Add Note", "批注", "批註"),
                                Some(icons::message_square()),
                                is_drafting,
                                false,
                                theme,
                                move || {
                                    if signals.draft_target_file.get_untracked().as_deref()
                                        == Some(p_note.as_str())
                                    {
                                        signals.draft_target_file.set(None);
                                    } else {
                                        signals.draft_target_file.set(Some(p_note.clone()));
                                        signals.draft_target_line.set(None);
                                        signals.draft_target_side.set(None);
                                    }
                                },
                            )),
                    ),
            );

        if is_drafting {
            let target_file = path.clone();
            let b_save = bridge.clone();
            let anchor_label = signals.draft_target_line.get().map(|ln| {
                let raw_side = signals
                    .draft_target_side
                    .get()
                    .unwrap_or_else(|| "RIGHT".to_string());
                let side = match raw_side.as_str() {
                    "LEFT" => locale.tr("Left", "旧", "舊"),
                    "RIGHT" => locale.tr("Right", "新", "新"),
                    other => other,
                };
                format!("L{ln} · {side}")
            });

            let mut draft_row = view()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .bg(with_alpha(theme.info, if theme.dark { 0.10 } else { 0.06 }))
                .flex_row()
                .items_center()
                .gap(px(8.0));

            if let Some(badge) = anchor_label {
                draft_row = draft_row.child(muted_chip(badge, theme));
            }

            draft_row = draft_row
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
                                    "Add a local review note for this line",
                                    "为此行添加本地评审批注",
                                    "為此行新增本地評審批註",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| signals.draft_body.set(v.to_string())),
                        ),
                )
                .child(primary_btn(
                    locale.tr("Queue", "加入草稿", "加入草稿"),
                    None,
                    snap.busy_action,
                    theme,
                    move || {
                        let body = signals.draft_body.get_untracked();
                        if !body.trim().is_empty() {
                            b_save.send(ForgeHubCommand::AddReviewDraft {
                                file_path: target_file.clone(),
                                line_number: signals.draft_target_line.get_untracked(),
                                side: signals.draft_target_side.get_untracked(),
                                body,
                            });
                            signals.draft_body.set(String::new());
                            signals.draft_target_file.set(None);
                            signals.draft_target_line.set(None);
                            signals.draft_target_side.set(None);
                        }
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    13.0,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || {
                        signals.draft_target_file.set(None);
                        signals.draft_target_line.set(None);
                        signals.draft_target_side.set(None);
                    },
                ));

            file_card = file_card.child(draft_row);
        }

        if !viewed || is_focused {
            let max_lines = if is_expanded_full { 2500 } else { 160 };
            let (mut lines, remaining_lines) =
                parse_diff_lines(file.patch.as_deref().unwrap_or(""), max_lines);
            if lines.len() == 1 && lines[0].code == "(no text diff available)" {
                lines[0].code = locale
                    .tr(
                        "(no text diff available)",
                        "（无可用文本差异）",
                        "（無可用文字差異）",
                    )
                    .to_string();
            }

            let mut anchored_by_line: HashMap<usize, Vec<&ForgeReviewThread>> = HashMap::new();
            let mut unanchored_threads: Vec<&ForgeReviewThread> = Vec::new();
            for thread in file_threads {
                if let Some(line_idx) = lines
                    .iter()
                    .position(|dl| thread_matches_diff_line(thread, dl))
                {
                    anchored_by_line.entry(line_idx).or_default().push(*thread);
                } else {
                    unanchored_threads.push(*thread);
                }
            }

            if !unanchored_threads.is_empty() {
                let mut top_threads = view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(theme.canvas_bg)
                    .border_y(px(1.0))
                    .border_color(theme.border_subtle)
                    .flex_col()
                    .gap(px(8.0));
                for thread in unanchored_threads {
                    if !thread.is_resolved || expanded_resolved.contains(&thread.id) {
                        top_threads = top_threads.child(render_review_thread_card(
                            thread,
                            pr_num,
                            snap,
                            theme,
                            bridge.clone(),
                            signals,
                            false,
                        ));
                    } else {
                        top_threads = top_threads.child(render_collapsed_resolved_thread_row(
                            thread,
                            pr_num,
                            snap,
                            theme,
                            bridge.clone(),
                            signals,
                        ));
                    }
                }
                file_card = file_card.child(top_threads);
            }

            let mut diff_rows = view().w_full().flex_col().py(px(3.0));
            let mut chunk_has_rows = false;

            for (idx, dl) in lines.into_iter().enumerate() {
                let row_bg: Hsla = match dl.kind {
                    DiffLineKind::Added => {
                        with_alpha(theme.success, if theme.dark { 0.14 } else { 0.10 })
                    }
                    DiffLineKind::Removed => {
                        with_alpha(theme.danger, if theme.dark { 0.14 } else { 0.10 })
                    }
                    DiffLineKind::Hunk => {
                        with_alpha(theme.info, if theme.dark { 0.10 } else { 0.06 })
                    }
                    DiffLineKind::Context => rgba(0x00000000).into(),
                };
                let old_str = dl.old_line.map(|n| n.to_string()).unwrap_or_default();
                let new_str = dl.new_line.map(|n| n.to_string()).unwrap_or_default();
                let fp = path.clone();
                let ln = dl.anchor_line;
                let side = dl.side;

                let code_cell: AnyElement = if dl.kind == DiffLineKind::Hunk {
                    text(dl.code)
                        .flex_shrink_0()
                        .font_family(code_font.clone())
                        .text_size(px(code_px - 0.5))
                        .line_height(px(line_h))
                        .text_color(theme.info)
                        .into_element()
                } else {
                    let sign_color = match dl.kind {
                        DiffLineKind::Added => theme.success,
                        DiffLineKind::Removed => theme.danger,
                        _ => theme.fg_muted,
                    };
                    let tokens = highlight_line(&path, &dl.code);
                    let mut span_row = view().flex_row().items_center().flex_shrink_0().child(
                        text(dl.prefix.to_string())
                            .w(px(14.0))
                            .flex_shrink_0()
                            .font_family(code_font.clone())
                            .text_size(px(code_px))
                            .line_height(px(line_h))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(sign_color),
                    );
                    if tokens.is_empty() {
                        span_row = span_row.child(
                            text(" ")
                                .flex_shrink_0()
                                .font_family(code_font.clone())
                                .text_size(px(code_px))
                                .line_height(px(line_h)),
                        );
                    } else {
                        for tok in tokens {
                            span_row = span_row.child(
                                text(tok.text)
                                    .flex_shrink_0()
                                    .font_family(code_font.clone())
                                    .text_size(px(code_px))
                                    .line_height(px(line_h))
                                    .text_color(token_color(tok.kind, theme)),
                            );
                        }
                    }
                    span_row.into_element()
                };

                diff_rows = diff_rows.child(
                    button()
                        .on_press(move || {
                            if let Some(line_no) = ln {
                                signals.draft_target_file.set(Some(fp.clone()));
                                signals.draft_target_line.set(Some(line_no));
                                signals.draft_target_side.set(Some(side.to_string()));
                            }
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(1.0))
                        .bg(row_bg)
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .hover(move |s| {
                            if ln.is_some() {
                                s.bg(theme.surface_hover)
                            } else {
                                s
                            }
                        })
                        .child(
                            text(old_str)
                                .w(px(34.0))
                                .flex_shrink_0()
                                .font_family(code_font.clone())
                                .text_size(px(10.5))
                                .line_height(px(line_h))
                                .text_color(with_alpha(theme.fg_muted, 0.80)),
                        )
                        .child(
                            text(new_str)
                                .w(px(34.0))
                                .flex_shrink_0()
                                .font_family(code_font.clone())
                                .text_size(px(10.5))
                                .line_height(px(line_h))
                                .text_color(with_alpha(theme.fg_muted, 0.80)),
                        )
                        .child(code_cell),
                );
                chunk_has_rows = true;

                if let Some(line_threads) = anchored_by_line.get(&idx) {
                    file_card = file_card.child(scroll().horizontal().w_full().child(diff_rows));
                    diff_rows = view().w_full().flex_col().py(px(3.0));
                    chunk_has_rows = false;

                    let mut inline_strip = view()
                        .w_full()
                        .px(px(14.0))
                        .py(px(10.0))
                        .bg(theme.canvas_bg)
                        .border_y(px(1.0))
                        .border_color(theme.border_subtle)
                        .flex_col()
                        .gap(px(8.0));
                    for thread in line_threads {
                        if !thread.is_resolved || expanded_resolved.contains(&thread.id) {
                            inline_strip = inline_strip.child(render_review_thread_card(
                                thread,
                                pr_num,
                                snap,
                                theme,
                                bridge.clone(),
                                signals,
                                false,
                            ));
                        } else {
                            inline_strip =
                                inline_strip.child(render_collapsed_resolved_thread_row(
                                    thread,
                                    pr_num,
                                    snap,
                                    theme,
                                    bridge.clone(),
                                    signals,
                                ));
                        }
                    }
                    file_card = file_card.child(inline_strip);
                }
            }

            if chunk_has_rows {
                file_card = file_card.child(scroll().horizontal().w_full().child(diff_rows));
            }

            if remaining_lines > 0 {
                let p_expand = path.clone();
                file_card = file_card.child(
                    button()
                        .on_press(move || {
                            let mut next = signals.expanded_diff_files.get_untracked();
                            next.insert(p_expand.clone());
                            signals.expanded_diff_files.set(next);
                        })
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .border_t(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.surface_subtle)
                        .hover(move |s| s.bg(theme.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(
                            text(locale.tr_fmt(
                                "Show full diff ({n} more lines)",
                                "展开完整 Diff（剩余 {n} 行）",
                                "展開完整 Diff（剩餘 {n} 行）",
                                &[("n", remaining_lines.to_string())],
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.info),
                        ),
                );
            }
        }

        col = col.child(file_card);
    }

    col
}

pub fn render_redacted_log_card(
    tail: &vibex_core::RedactedLogTail,
    locale: crate::bridge::ForgeHubLocale,
    theme: ForgeTheme,
) -> impl IntoElement {
    let mut header_left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icons::terminal())
                .size(px(14.0))
                .text_color(theme.danger),
        )
        .child(
            text(locale.tr_fmt(
                "Failed Log Tail · Run #{id}",
                "失败日志片段 · 运行 #{id}",
                "失敗日誌片段 · 執行 #{id}",
                &[("id", tail.run_id.to_string())],
            ))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg),
        );

    if tail.redacted_secrets_count > 0 {
        header_left = header_left.child(muted_chip(
            locale.tr_fmt(
                "{n} secrets scrubbed",
                "已脱敏 {n} 处密钥",
                "已脫敏 {n} 處金鑰",
                &[("n", tail.redacted_secrets_count.to_string())],
            ),
            theme,
        ));
    }

    view()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .flex_col()
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(header_left),
        )
        .child(
            scroll().horizontal().w_full().max_h(px(360.0)).child(
                view().p(px(14.0)).child(
                    text(tail.content.clone())
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(theme.fg_secondary),
                ),
            ),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffLineKind {
    Hunk,
    Added,
    Removed,
    Context,
}

struct ParsedDiffLine {
    kind: DiffLineKind,
    old_line: Option<u32>,
    new_line: Option<u32>,
    anchor_line: Option<u32>,
    side: &'static str,
    prefix: char,
    code: String,
}

fn thread_matches_diff_line(thread: &ForgeReviewThread, dl: &ParsedDiffLine) -> bool {
    let Some(target_line) = thread.line else {
        return false;
    };
    if dl.kind == DiffLineKind::Hunk {
        return false;
    }
    match thread.side.as_deref() {
        Some(side) if side.eq_ignore_ascii_case("LEFT") => dl.old_line == Some(target_line),
        Some(_) => dl.new_line == Some(target_line),
        None => {
            dl.new_line == Some(target_line)
                || (dl.new_line.is_none() && dl.old_line == Some(target_line))
        }
    }
}

fn parse_hunk_start(token: &str, prefix: char) -> Option<u32> {
    let rest = token.strip_prefix(prefix)?;
    let num_str = rest.split(',').next().unwrap_or(rest);
    num_str.parse::<u32>().ok()
}

fn expand_diff_tabs(text: &str) -> String {
    text.replace('\t', "    ")
}

fn parse_diff_lines(patch: &str, max_lines: usize) -> (Vec<ParsedDiffLine>, usize) {
    let mut out = Vec::new();
    let mut remaining: usize = 0;
    let mut old_line: u32 = 0;
    let mut new_line: u32 = 0;

    for raw in patch.lines() {
        if out.len() >= max_lines {
            remaining = remaining.saturating_add(1);
            continue;
        }
        if raw.starts_with("@@") {
            for tok in raw.split_whitespace() {
                if let Some(n) = parse_hunk_start(tok, '-') {
                    old_line = n;
                } else if let Some(n) = parse_hunk_start(tok, '+') {
                    new_line = n;
                }
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Hunk,
                old_line: None,
                new_line: None,
                anchor_line: None,
                side: "RIGHT",
                prefix: '\0',
                code: raw.to_string(),
            });
        } else if let Some(body) = raw.strip_prefix('+').filter(|_| !raw.starts_with("+++")) {
            let ln = if new_line > 0 { Some(new_line) } else { None };
            if new_line > 0 {
                new_line = new_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: ln,
                anchor_line: ln,
                side: "RIGHT",
                prefix: '+',
                code: expand_diff_tabs(body),
            });
        } else if let Some(body) = raw.strip_prefix('-').filter(|_| !raw.starts_with("---")) {
            let ln = if old_line > 0 { Some(old_line) } else { None };
            if old_line > 0 {
                old_line = old_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Removed,
                old_line: ln,
                new_line: None,
                anchor_line: ln,
                side: "LEFT",
                prefix: '-',
                code: expand_diff_tabs(body),
            });
        } else if raw.starts_with('\\') {
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Context,
                old_line: None,
                new_line: None,
                anchor_line: None,
                side: "RIGHT",
                prefix: ' ',
                code: expand_diff_tabs(raw),
            });
        } else {
            let cur_old = if old_line > 0 { Some(old_line) } else { None };
            let cur_new = if new_line > 0 { Some(new_line) } else { None };
            if old_line > 0 {
                old_line = old_line.saturating_add(1);
            }
            if new_line > 0 {
                new_line = new_line.saturating_add(1);
            }
            let body = raw.strip_prefix(' ').unwrap_or(raw);
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Context,
                old_line: cur_old,
                new_line: cur_new,
                anchor_line: cur_new,
                side: "RIGHT",
                prefix: ' ',
                code: expand_diff_tabs(body),
            });
        }
    }

    if out.is_empty() {
        out.push(ParsedDiffLine {
            kind: DiffLineKind::Context,
            old_line: None,
            new_line: None,
            anchor_line: None,
            side: "RIGHT",
            prefix: ' ',
            code: "(no text diff available)".to_string(),
        });
    }
    (out, remaining)
}

/// Progressive Pull Request detail placeholder shown while full PR metadata,
/// checks, and comments load. When the list summary is already present, renders
/// the real sticky header immediately so clicking a PR never feels stuck on the
/// previous selection.
pub fn render_pr_detail_skeleton(
    summary: Option<&ChangeRequestSummary>,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
) -> impl IntoElement {
    let locale = snap.locale;
    let header = if let Some(pr) = summary {
        let rel_time = format_relative_time(pr.updated_at_ms, snap.now_ms, locale);
        let mut meta_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(status_pill(
                pr_state_label(pr.state, locale),
                pr_state_color(pr.state, theme),
                theme.dark,
            ))
            .child(
                text(if rel_time.is_empty() {
                    format!("@{}", pr.author_login)
                } else {
                    format!("@{} · {rel_time}", pr.author_login)
                })
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            );
        if !pr.head_ref.is_empty() && !pr.base_ref.is_empty() {
            meta_row = meta_row.child(muted_chip(
                format!("{} → {}", pr.head_ref, pr.base_ref),
                theme,
            ));
        }
        if pr.additions > 0 || pr.deletions > 0 {
            meta_row = meta_row.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        text(format!("+{}", pr.additions))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.success),
                    )
                    .child(
                        text(format!("-{}", pr.deletions))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger),
                    ),
            );
        }

        view()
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
                    .max_w(px(1360.0))
                    .px(px(24.0))
                    .py(px(18.0))
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(
                                text(format!("#{}", pr.number))
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                text(pr.title.clone())
                                    .flex_1()
                                    .text_size(px(18.0))
                                    .line_height(px(24.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                            ),
                    )
                    .child(meta_row),
            )
    } else {
        view()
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
                    .max_w(px(1360.0))
                    .px(px(24.0))
                    .py(px(20.0))
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        view()
                            .w_full()
                            .max_w(px(360.0))
                            .h(px(20.0))
                            .rounded(px(6.0))
                            .bg(theme.surface_subtle),
                    )
                    .child(
                        view()
                            .w(px(220.0))
                            .h(px(13.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.surface_subtle, 0.72)),
                    ),
            )
    };

    let body = view().w_full().flex_col().items_center().child(
        view()
            .w_full()
            .max_w(px(1360.0))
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
                        text(locale.tr(
                            "Loading pull request details",
                            "正在加载 Pull Request 详情",
                            "正在載入 Pull Request 詳情",
                        ))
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
                            .max_w(px(560.0))
                            .h(px(12.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border, 0.65)),
                    )
                    .child(
                        view()
                            .w_full()
                            .max_w(px(420.0))
                            .h(px(12.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border, 0.50)),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .p(px(18.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        view()
                            .w(px(180.0))
                            .h(px(11.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border_strong, 0.40)),
                    )
                    .child(
                        view()
                            .w_full()
                            .max_w(px(480.0))
                            .h(px(11.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border, 0.50)),
                    )
                    .child(
                        view()
                            .w_full()
                            .max_w(px(340.0))
                            .h(px(11.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(theme.border, 0.40)),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_diff_lines_tracks_dual_numbers_tabs_and_remainder() {
        let patch =
            "@@ -10,3 +20,4 @@ fn demo()\n context\n-\told_call()\n+\tnew_call()\n+extra_line()\n";
        let (lines, remaining) = parse_diff_lines(patch, 4);
        assert_eq!(lines.len(), 4);
        assert_eq!(remaining, 1);

        assert_eq!(lines[0].kind, DiffLineKind::Hunk);
        assert_eq!(lines[0].old_line, None);
        assert_eq!(lines[0].new_line, None);

        assert_eq!(lines[1].kind, DiffLineKind::Context);
        assert_eq!(lines[1].old_line, Some(10));
        assert_eq!(lines[1].new_line, Some(20));
        assert_eq!(lines[1].prefix, ' ');
        assert_eq!(lines[1].code, "context");

        assert_eq!(lines[2].kind, DiffLineKind::Removed);
        assert_eq!(lines[2].old_line, Some(11));
        assert_eq!(lines[2].new_line, None);
        assert_eq!(lines[2].side, "LEFT");
        assert_eq!(lines[2].prefix, '-');
        assert_eq!(lines[2].code, "    old_call()");

        assert_eq!(lines[3].kind, DiffLineKind::Added);
        assert_eq!(lines[3].old_line, None);
        assert_eq!(lines[3].new_line, Some(21));
        assert_eq!(lines[3].side, "RIGHT");
        assert_eq!(lines[3].prefix, '+');
        assert_eq!(lines[3].code, "    new_call()");
    }

    #[test]
    fn thread_matches_diff_line_respects_side_and_skips_hunks() {
        let patch = "@@ -10,2 +20,2 @@ fn demo()\n-old_call()\n+new_call()\n";
        let (lines, _) = parse_diff_lines(patch, 10);

        let left_thread = ForgeReviewThread {
            id: "PRRT_left".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(10),
            side: Some("LEFT".to_string()),
            is_resolved: false,
            is_outdated: false,
            comments: Vec::new(),
        };
        assert!(!thread_matches_diff_line(&left_thread, &lines[0]));
        assert!(thread_matches_diff_line(&left_thread, &lines[1]));
        assert!(!thread_matches_diff_line(&left_thread, &lines[2]));

        let right_thread = ForgeReviewThread {
            id: "PRRT_right".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(20),
            side: Some("RIGHT".to_string()),
            is_resolved: false,
            is_outdated: false,
            comments: Vec::new(),
        };
        assert!(!thread_matches_diff_line(&right_thread, &lines[1]));
        assert!(thread_matches_diff_line(&right_thread, &lines[2]));
    }
}
