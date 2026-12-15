//! Calm, readable Issue detail pane for the NSH Repo Hub.

use std::sync::Arc;

use nsh_base::input;
use nsh_core::prelude::*;
use vibex_core::{ForgeIssueDetail, ForgeIssueSummary};
use vibex_ui::format_usage_attribution;

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot},
    controls::{
        format_relative_time, icon_btn, issue_state_label, markdown_view, menu_row, muted_chip,
        primary_btn, secondary_btn, status_pill,
    },
    icons,
    theme::{ForgeTheme, with_alpha},
};

pub fn render_issue_detail(
    detail: &ForgeIssueDetail,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    comment_draft: Signal<String>,
    overflow_open: Signal<bool>,
) -> impl IntoElement {
    let locale = snap.locale;
    let issue = &detail.summary;
    let is_closed = issue.state.eq_ignore_ascii_case("closed");
    let state_color = if is_closed {
        theme.merged
    } else {
        theme.success
    };
    let rel_time = format_relative_time(issue.updated_at_ms, snap.now_ms, locale);
    let usage_badge = detail
        .usage_attribution
        .as_ref()
        .filter(|u| u.linked_session_count > 0)
        .map(format_usage_attribution);

    let b_work = bridge.clone();
    let b_bot = bridge.clone();
    let b_submit = bridge.clone();

    let mut meta_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(status_pill(
            issue_state_label(&issue.state, locale),
            state_color,
            theme.dark,
        ))
        .child(
            text(if rel_time.is_empty() {
                format!("@{}", issue.author_login)
            } else {
                format!("@{} · {rel_time}", issue.author_login)
            })
            .text_size(px(12.0))
            .text_color(theme.fg_muted),
        );

    for lbl in issue.labels.iter().take(5) {
        meta_row = meta_row.child(muted_chip(lbl.clone(), theme));
    }
    if let Some(usage) = usage_badge {
        meta_row = meta_row.child(muted_chip(usage, theme));
    }

    let header = view()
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
                            text(format!("#{}", issue.number))
                                .text_size(px(16.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(issue.title.clone())
                                .flex_1()
                                .text_size(px(18.0))
                                .line_height(px(24.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(primary_btn(
                            locale.tr("Work on Issue", "开始处理", "開始處理"),
                            Some(icons::sparkles()),
                            snap.busy_action,
                            theme,
                            move || b_work.send(ForgeHubCommand::WorkOnSelectedIssue),
                        ))
                        .child(secondary_btn(
                            locale.tr("Hand Off to Bot", "交由 Bot 跟进", "交由 Bot 跟進"),
                            Some(icons::bot()),
                            snap.busy_action,
                            theme,
                            move || b_bot.send(ForgeHubCommand::DispatchSelectedIssueToBot),
                        ))
                        .child(icon_btn(
                            icons::more_horizontal(),
                            30.0,
                            15.0,
                            theme.fg_secondary,
                            if overflow_open.get() {
                                Some(theme.surface_active)
                            } else {
                                None
                            },
                            false,
                            theme,
                            move || overflow_open.set(!overflow_open.get_untracked()),
                        )),
                ),
        )
        .child(meta_row);

    let mut body_col = view()
        .w_full()
        .max_w(px(900.0))
        .px(px(24.0))
        .py(px(20.0))
        .flex_col()
        .gap(px(18.0))
        .child(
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

    if !detail.comments.is_empty() {
        let mut comments = view().w_full().flex_col().gap(px(10.0)).child(
            text(locale.tr_fmt(
                "Comments ({n})",
                "评论 ({n})",
                "評論 ({n})",
                &[("n", detail.comments.len().to_string())],
            ))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        );

        for c in &detail.comments {
            comments = comments.child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(format!("@{}", c.author_login))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_secondary),
                    )
                    .child(markdown_view(c.body.clone(), "", theme, bridge.clone())),
            );
        }
        body_col = body_col.child(comments);
    }

    body_col = body_col.child(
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
                        .value(comment_draft.get())
                        .placeholder(locale.tr(
                            "Write a comment (Markdown supported)",
                            "输入评论内容（支持 Markdown）",
                            "輸入評論內容（支援 Markdown）",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.fg)
                        .text_size(px(13.0))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| comment_draft.set(v.to_string())),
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
                    .child(primary_btn(
                        locale.tr("Post Comment", "发布评论", "發佈評論"),
                        None,
                        snap.busy_action,
                        theme,
                        move || {
                            let body = comment_draft.get_untracked();
                            if !body.trim().is_empty() {
                                comment_draft.set(String::new());
                                b_submit.send(ForgeHubCommand::SubmitIssueComment { body });
                            }
                        },
                    )),
            ),
    );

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

    if overflow_open.get() {
        let url_copy = issue.html_url.clone();
        let url_open = issue.html_url.clone();
        let copied_toast = locale
            .tr("Issue URL copied", "已复制 Issue 链接", "已複製 Issue 連結")
            .to_string();
        let b_copy = bridge.clone();
        let b_open = bridge.clone();

        let menu = view()
            .w(px(200.0))
            .p(px(6.0))
            .rounded(px(12.0))
            .bg(theme.surface_elevated)
            .border(px(1.0))
            .border_color(theme.border)
            .shadow_lg()
            .flex_col()
            .gap(px(2.0))
            .on_press(|_ev: &PressEvent| {})
            .child(menu_row(
                locale.tr("Copy URL", "复制链接", "複製連結"),
                icons::copy(),
                false,
                false,
                theme,
                move || {
                    overflow_open.set(false);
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
                    overflow_open.set(false);
                    b_open.send(ForgeHubCommand::OpenExternalUrl(url_open.clone()));
                },
            ));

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
                .on_press(move || overflow_open.set(false))
                .child(menu),
        );
    }

    root
}

/// Progressive Issue detail placeholder shown while full body & comments load.
/// When the list summary is already available, renders the real sticky header
/// immediately so clicking an Issue never feels stuck on the previous item.
pub fn render_issue_detail_skeleton(
    summary: Option<&ForgeIssueSummary>,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
) -> impl IntoElement {
    let locale = snap.locale;
    let header = if let Some(issue) = summary {
        let is_closed = issue.state.eq_ignore_ascii_case("closed");
        let state_color = if is_closed {
            theme.merged
        } else {
            theme.success
        };
        let rel_time = format_relative_time(issue.updated_at_ms, snap.now_ms, locale);
        let mut meta_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(status_pill(
                issue_state_label(&issue.state, locale),
                state_color,
                theme.dark,
            ))
            .child(
                text(if rel_time.is_empty() {
                    format!("@{}", issue.author_login)
                } else {
                    format!("@{} · {rel_time}", issue.author_login)
                })
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            );
        for lbl in issue.labels.iter().take(5) {
            meta_row = meta_row.child(muted_chip(lbl.clone(), theme));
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
                        text(format!("#{}", issue.number))
                            .text_size(px(16.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(issue.title.clone())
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
                    .max_w(px(340.0))
                    .h(px(20.0))
                    .rounded(px(6.0))
                    .bg(theme.surface_subtle),
            )
            .child(
                view()
                    .w(px(200.0))
                    .h(px(13.0))
                    .rounded(px(4.0))
                    .bg(with_alpha(theme.surface_subtle, 0.72)),
            )
    };

    let body = view()
        .w_full()
        .max_w(px(900.0))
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
                        "Loading issue details",
                        "正在加载议题详情",
                        "正在載入議題詳情",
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
                        .max_w(px(520.0))
                        .h(px(12.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.65)),
                )
                .child(
                    view()
                        .w_full()
                        .max_w(px(390.0))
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
                        .w(px(160.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border_strong, 0.40)),
                )
                .child(
                    view()
                        .w_full()
                        .max_w(px(460.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(with_alpha(theme.border, 0.50)),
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
