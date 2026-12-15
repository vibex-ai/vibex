//! Calm, high-craft Pull Request detail pane for the NSH Repo Hub.
//!
//! Enforces strict visual hierarchy:
//! - Sticky header with title + single status pill + structured branch/stats line
//! - Strictly 1 primary CTA + 1 secondary action + `···` overflow menu
//! - Flush underline sub-tab bar (`Overview` / `Checks` / `Files`)
//! - Borderless `surface_subtle` Markdown plates via `nsh_base::text_view`
//! - Clean unified diff viewer with line-anchored local review drafts

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    ChangeRequestDetail, ChangeRequestState, ChangeRequestSummary, CheckRollupState, ReviewEvent,
};
use vibex_ui::{
    build_quote_diff_snippet, build_quote_review_thread_snippet, compute_pr_stacks,
    format_usage_attribution,
};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot, PrSubTab},
    controls::{
        check_state_color, check_state_label, format_relative_time, ghost_btn, icon_btn,
        markdown_view, menu_row, muted_chip, pr_state_color, pr_state_label, primary_btn,
        review_decision_label, secondary_btn, status_pill,
    },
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
        }
    }

    pub fn reset_for_pr(&self) {
        self.overflow_open.set(false);
        self.draft_target_file.set(None);
        self.draft_target_line.set(None);
        self.draft_target_side.set(None);
        self.draft_body.set(String::new());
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

    // Structured metadata row (single calm status pill + branch flow + stats)
    let stacks = compute_pr_stacks(&snap.prs);
    let stack_info = stacks
        .iter()
        .find(|s| s.pr_number == pr.number && s.stack_size > 1);
    let rel_time = format_relative_time(pr.updated_at_ms, snap.now_ms, locale);
    let usage_badge = detail
        .usage_attribution
        .as_ref()
        .filter(|u| u.linked_session_count > 0)
        .map(format_usage_attribution);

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
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(8.0))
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
                ),
        )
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
    if let Some(st) = stack_info {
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
    if let Some(usage) = usage_badge {
        meta_row = meta_row.child(muted_chip(usage, theme));
    }

    // Flush underline sub-tab bar
    let overview_count = detail.timeline_comments.len() + detail.review_threads.len();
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

    // Sticky PR header container
    let header = view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .bg(theme.canvas_bg)
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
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
        .child(sub_tab_bar);

    // Body content
    let mut body_col = view()
        .w_full()
        .max_w(px(940.0))
        .px(px(24.0))
        .py(px(20.0))
        .flex_col()
        .gap(px(18.0));

    if let Some(preview) = snap
        .active_preview
        .as_ref()
        .filter(|p| p.pr_number == pr_num)
    {
        let b_tear = bridge.clone();
        body_col = body_col.child(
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

    match snap.pr_sub_tab {
        PrSubTab::Overview => {
            body_col = render_pr_overview(body_col, detail, snap, theme, bridge.clone(), signals);
        }
        PrSubTab::Checks => {
            body_col = render_pr_checks(body_col, detail, snap, theme, bridge.clone());
        }
        PrSubTab::Files => {
            body_col = render_pr_files(body_col, detail, snap, theme, bridge.clone(), signals);
        }
    }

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
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body_col));

    if show_sticky_review_bar {
        let draft_count = snap.selected_pr_drafts.len();
        let b_comment = bridge.clone();
        let b_changes = bridge.clone();
        let b_approve = bridge.clone();
        root = root.child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(24.0))
                .py(px(11.0))
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .bg(theme.sidebar_bg)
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
        );
    }

    // Overflow popover anchored top-right inside PR detail
    if signals.overflow_open.get() {
        let url_copy = pr.html_url.clone();
        let url_open = pr.html_url.clone();
        let copied_toast = locale
            .tr("PR URL copied", "已复制 PR 链接", "已複製 PR 連結")
            .to_string();
        let b_merge = bridge.clone();
        let b_copy = bridge.clone();
        let b_open = bridge.clone();
        let b_close = bridge.clone();

        let mut menu = view()
            .w(px(210.0))
            .p(px(6.0))
            .rounded(px(12.0))
            .bg(theme.surface_elevated)
            .border(px(1.0))
            .border_color(theme.border)
            .shadow_lg()
            .flex_col()
            .gap(px(2.0))
            .on_press(|_ev: &PressEvent| {});

        if ci_failing && is_open && pr.state != ChangeRequestState::Draft {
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
                .items_end()
                .justify_start()
                .pt(px(54.0))
                .pr(px(24.0))
                .on_press(move || signals.overflow_open.set(false))
                .child(menu),
        );
    }

    root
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
    let pr_num = detail.summary.number;

    // Description plate (borderless module_surface style)
    col = col.child(
        view()
            .w_full()
            .p(px(18.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .child(markdown_view(
                detail.body.clone(),
                locale.tr("No description provided", "暂无描述", "暫無描述"),
                theme,
                bridge.clone(),
            )),
    );

    // Review threads
    if !detail.review_threads.is_empty() {
        let mut threads_col = view().w_full().flex_col().gap(px(10.0)).child(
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

        for thread in &detail.review_threads {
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
            let thread_path = thread.path.clone();
            let thread_line = thread.line;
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

            let mut card = view()
                .w_full()
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(10.0))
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
                                .gap(px(8.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .child(
                                    text(location)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(status_pill(status_label, status_color, theme.dark)),
                        )
                        .child(ghost_btn(
                            locale.tr("Quote", "引用到输入框", "引用到輸入框"),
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
                        )),
                );

            for comment in &thread.comments {
                card = card.child(
                    view()
                        .w_full()
                        .pt(px(8.0))
                        .border_t(px(1.0))
                        .border_color(theme.border_subtle)
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(format!("@{}", comment.author_login))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg_secondary),
                        )
                        .child(markdown_view(
                            comment.body.clone(),
                            "",
                            theme,
                            bridge.clone(),
                        )),
                );
            }
            threads_col = threads_col.child(card);
        }

        col = col.child(threads_col);
    }

    // Timeline comments
    if !detail.timeline_comments.is_empty() {
        let mut comments_col = view().w_full().flex_col().gap(px(10.0)).child(
            text(locale.tr_fmt(
                "Conversation ({n})",
                "讨论记录 ({n})",
                "討論紀錄 ({n})",
                &[("n", detail.timeline_comments.len().to_string())],
            ))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        );

        for comment in &detail.timeline_comments {
            comments_col = comments_col.child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(format!("@{}", comment.author_login))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_secondary),
                    )
                    .child(markdown_view(
                        comment.body.clone(),
                        "",
                        theme,
                        bridge.clone(),
                    )),
            );
        }
        col = col.child(comments_col);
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
    let b_comment = bridge.clone();
    let b_changes = bridge.clone();
    let b_approve = bridge.clone();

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
                        .value(signals.review_comment.get())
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
                    .child(secondary_btn(
                        locale.tr("Comment", "评论", "評論"),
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
    )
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
        let icon = match chk.status {
            CheckRollupState::Passing => icons::check_circle(),
            CheckRollupState::Failing | CheckRollupState::Cancelled => icons::x_circle(),
            _ => icons::clock(),
        };
        let duration_label = match (chk.started_at_ms, chk.completed_at_ms) {
            (Some(start), Some(end)) if end >= start => {
                let secs = (end - start) / 1000;
                if secs >= 60 {
                    Some(format!("{}m {}s", secs / 60, secs % 60))
                } else {
                    Some(format!("{secs}s"))
                }
            }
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

        if is_fail && let Some(rid) = chk.run_id {
            let repo_log = detail.summary.repo.clone();
            let repo_rerun = detail.summary.repo.clone();
            let repo_fix = detail.summary.repo.clone();
            let b_log = bridge.clone();
            let b_rerun = bridge.clone();
            let b_fix = bridge.clone();

            row = row.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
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
                    )),
            );
        }

        list_plate = list_plate.child(row);
    }

    col = col.child(list_plate);

    if let Some(tail) = snap.selected_log_tail.as_ref() {
        col = col.child(render_redacted_log_card(tail, locale, theme));
    }

    col
}

fn render_pr_files(
    mut col: View,
    detail: &ChangeRequestDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: PrDetailSignals,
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

    let active_draft_file = signals.draft_target_file.get();

    for file in &snap.selected_pr_diff {
        let path = file.path.clone();
        let viewed = file.viewed;
        let is_drafting = active_draft_file.as_deref() == Some(path.as_str());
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
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .child(
                                svg(icons::file_code())
                                    .size(px(13.5))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                text(path.clone())
                                    .flex_1()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if viewed { theme.fg_muted } else { theme.fg })
                                    .truncate(),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_shrink_0()
                                    .child(
                                        text(format!("+{}", file.additions))
                                            .text_size(px(11.5))
                                            .text_color(theme.success),
                                    )
                                    .child(
                                        text(format!("-{}", file.deletions))
                                            .text_size(px(11.5))
                                            .text_color(theme.danger),
                                    ),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(ghost_btn(
                                if viewed {
                                    locale.tr("Viewed", "已审阅", "已審閱")
                                } else {
                                    locale.tr("Mark Viewed", "标记已阅", "標記已閱")
                                },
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
                let side = signals
                    .draft_target_side
                    .get()
                    .unwrap_or_else(|| "RIGHT".to_string());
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
                                .value(signals.draft_body.get())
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

        if !viewed {
            let lines = parse_diff_lines(file.patch.as_deref().unwrap_or(""), 160);
            let mut diff_rows = view().w_full().flex_col().py(px(4.0));
            for dl in lines {
                let row_bg: Hsla = match dl.kind {
                    DiffLineKind::Added => {
                        with_alpha(theme.success, if theme.dark { 0.13 } else { 0.10 })
                    }
                    DiffLineKind::Removed => {
                        with_alpha(theme.danger, if theme.dark { 0.13 } else { 0.10 })
                    }
                    DiffLineKind::Hunk => theme.surface_subtle,
                    DiffLineKind::Context => rgba(0x00000000).into(),
                };
                let row_fg = match dl.kind {
                    DiffLineKind::Hunk => theme.fg_muted,
                    _ => theme.fg,
                };
                let line_num_str = dl.line_number.map(|n| n.to_string()).unwrap_or_default();
                let fp = path.clone();
                let ln = dl.line_number;
                let side = dl.side;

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
                        .py(px(1.5))
                        .bg(row_bg)
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .hover(move |s| {
                            if ln.is_some() {
                                s.bg(theme.surface_hover)
                            } else {
                                s
                            }
                        })
                        .child(
                            text(line_num_str)
                                .w(px(36.0))
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(dl.text)
                                .flex_1()
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .text_color(row_fg),
                        ),
                );
            }

            file_card = file_card.child(scroll().horizontal().w_full().child(diff_rows));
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
    line_number: Option<u32>,
    side: &'static str,
    text: String,
}

fn parse_hunk_start(token: &str, prefix: char) -> Option<u32> {
    let rest = token.strip_prefix(prefix)?;
    let num_str = rest.split(',').next().unwrap_or(rest);
    num_str.parse::<u32>().ok()
}

fn parse_diff_lines(patch: &str, max_lines: usize) -> Vec<ParsedDiffLine> {
    let mut out = Vec::new();
    let mut old_line: u32 = 0;
    let mut new_line: u32 = 0;

    for raw in patch.lines() {
        if out.len() >= max_lines {
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Hunk,
                line_number: None,
                side: "RIGHT",
                text: format!("… diff truncated at {max_lines} lines"),
            });
            break;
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
                line_number: None,
                side: "RIGHT",
                text: raw.to_string(),
            });
        } else if raw.starts_with('+') && !raw.starts_with("+++") {
            let ln = if new_line > 0 { Some(new_line) } else { None };
            if new_line > 0 {
                new_line = new_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Added,
                line_number: ln,
                side: "RIGHT",
                text: raw.to_string(),
            });
        } else if raw.starts_with('-') && !raw.starts_with("---") {
            let ln = if old_line > 0 { Some(old_line) } else { None };
            if old_line > 0 {
                old_line = old_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Removed,
                line_number: ln,
                side: "LEFT",
                text: raw.to_string(),
            });
        } else {
            let ln = if new_line > 0 { Some(new_line) } else { None };
            if old_line > 0 {
                old_line = old_line.saturating_add(1);
            }
            if new_line > 0 {
                new_line = new_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Context,
                line_number: ln,
                side: "RIGHT",
                text: raw.to_string(),
            });
        }
    }

    if out.is_empty() {
        out.push(ParsedDiffLine {
            kind: DiffLineKind::Context,
            line_number: None,
            side: "RIGHT",
            text: "(no text diff available)".to_string(),
        });
    }
    out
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
            .px(px(24.0))
            .py(px(18.0))
            .bg(theme.canvas_bg)
            .border_b(px(1.0))
            .border_color(theme.border_subtle)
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
            .child(meta_row)
    } else {
        view()
            .w_full()
            .flex_shrink_0()
            .px(px(24.0))
            .py(px(20.0))
            .bg(theme.canvas_bg)
            .border_b(px(1.0))
            .border_color(theme.border_subtle)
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
            )
    };

    let body = view()
        .w_full()
        .max_w(px(940.0))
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
