//! Detail panes for CI Runs, Releases, and Projects V2 Kanban Boards.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{CheckRollupState, ForgeEntityKind};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot},
    controls::{
        check_state_color, check_state_label, empty_state, format_relative_time, ghost_btn,
        icon_btn, muted_chip, primary_btn, secondary_btn, status_pill,
    },
    icons,
    pr_detail::render_redacted_log_card,
    theme::{ForgeTheme, with_alpha},
};

/// Detail stage for CI Runs — always renders full workflow metadata + actions + log tail.
pub fn render_ci_detail(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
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
                    view()
                        .w_full()
                        .max_w(px(940.0))
                        .p(px(24.0))
                        .child(render_redacted_log_card(tail, locale, theme)),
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
        return empty_state(
            icons::play_circle(),
            locale.tr("No CI Run Selected", "尚未选择 CI 运行", "尚未選擇 CI 執行"),
            locale.tr(
                "Select a workflow run on the left to inspect status, rerun failed jobs, or view redacted logs.",
                "在左侧选择一条工作流运行记录，即可查看状态、重跑失败任务或查阅脱敏日志。",
                "在左側選擇一條工作流執行紀錄，即可檢視狀態、重跑失敗任務或查閱脫敏日誌。",
            ),
            theme,
        )
        .into_element();
    };

    let run_id = run.run_id;
    let failed = run.status == CheckRollupState::Failing;
    let short_sha: String = run.head_sha.chars().take(8).collect();
    let rel_time = format_relative_time(run.updated_at_ms, snap.now_ms, locale);
    let title = if run.display_title.trim().is_empty() {
        run.workflow_name.clone()
    } else {
        run.display_title.clone()
    };

    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    if failed {
        let repo_log = run.repo.clone();
        let repo_rerun = run.repo.clone();
        let b_log = bridge.clone();
        let b_rerun = bridge.clone();
        actions = actions
            .child(primary_btn(
                locale.tr("Inspect Log", "查看失败日志", "檢視失敗日誌"),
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
                locale.tr("Rerun Failed", "重跑失败任务", "重跑失敗任務"),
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

    if !run.html_url.is_empty() {
        let url = run.html_url.clone();
        let b_open = bridge.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Browser", "浏览器打开", "瀏覽器開啟"),
            Some(icons::external_link()),
            false,
            theme,
            move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
        ));
    }

    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .py(px(18.0))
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
                            text(format!("{} · Run #{run_id}", run.workflow_name))
                                .text_size(px(12.5))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(actions),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(status_pill(
                    check_state_label(run.status, locale),
                    check_state_color(run.status, theme),
                    theme.dark,
                ))
                .child(muted_chip(run.head_branch.clone(), theme))
                .child(muted_chip(short_sha, theme))
                .child(muted_chip(run.event.clone(), theme))
                .child(
                    text(rel_time)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );

    let mut body = view()
        .w_full()
        .max_w(px(940.0))
        .px(px(24.0))
        .py(px(20.0))
        .flex_col()
        .gap(px(16.0));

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
                .p(px(20.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "Failed job log not loaded yet",
                        "尚未加载失败日志",
                        "尚未載入失敗日誌",
                    ))
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Click \"Inspect Log\" above to fetch a secret-scrubbed failure tail.",
                        "点击上方「查看失败日志」拉取自动脱敏后的失败片段。",
                        "點擊上方「檢視失敗日誌」拉取自動脫敏後的失敗片段。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                ),
        );
    } else {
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
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body))
        .into_element()
}

/// Detail stage for Releases — replaces the previous empty dead-end screen.
pub fn render_release_detail(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let selected = snap
        .selected_release_tag
        .as_deref()
        .and_then(|tag| snap.releases.iter().find(|r| r.tag_name == tag))
        .or_else(|| snap.releases.first());

    let Some(rel) = selected else {
        if snap.loading {
            return render_generic_detail_skeleton(
                locale.tr("Loading releases", "正在加载发布版本", "正在載入發佈版本"),
                theme,
            );
        }
        return empty_state(
            icons::tag(),
            locale.tr("No Releases Yet", "暂无发布版本", "暫無發佈版本"),
            locale.tr(
                "Published repository tags and releases will appear here once created.",
                "仓库发布版本后将在此展示版本信息与外链入口。",
                "倉庫發佈版本後將在此顯示版本資訊與外連入口。",
            ),
            theme,
        )
        .into_element();
    };

    let rel_time = rel
        .published_at_ms
        .map(|ts| format_relative_time(ts, snap.now_ms, locale))
        .unwrap_or_default();
    let url_open = rel.html_url.clone();
    let url_copy = rel.html_url.clone();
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
                .px(px(24.0))
                .py(px(20.0))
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
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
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
                                    locale.tr("Open Release", "查看完整发布页", "檢視完整發佈頁"),
                                    Some(icons::external_link()),
                                    false,
                                    theme,
                                    move || {
                                        b_open.send(ForgeHubCommand::OpenExternalUrl(
                                            url_open.clone(),
                                        ))
                                    },
                                )),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(status_pill(status_label, status_color, theme.dark))
                        .child(muted_chip(rel.tag_name.clone(), theme))
                        .child(
                            text(rel_time)
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(
            view().w_full().max_w(px(760.0)).p(px(24.0)).child(
                view()
                    .w_full()
                    .p(px(18.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(10.0))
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
                    )),
            ),
        )
        .into_element()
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

/// Detects GitHub CLI / GraphQL errors caused by a missing `read:project`
/// OAuth token scope when querying Projects V2 boards.
pub fn is_missing_project_scope_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("read:project")
        || lower.contains("not been granted the required scopes")
        || (lower.contains("projectsv2") && lower.contains("scope"))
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
        "gh auth refresh -s read:project".to_string()
    } else {
        format!("gh auth refresh --hostname {host} -s read:project")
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
                                "需要 read:project 权限",
                                "需要 read:project 權限",
                            ))
                            .text_size(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Your GitHub CLI token does not include the read:project scope needed to read Projects V2 boards. Grant the scope once in your terminal and refresh.",
                                "当前 GitHub CLI 令牌未包含读取 Projects V2 看板所需的 read:project 权限。请在终端执行下方命令补充授权后刷新。",
                                "目前 GitHub CLI 權杖未包含讀取 Projects V2 看板所需的 read:project 權限。請在終端執行下方指令補充授權後重新整理。",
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

/// Calm Projects V2 Kanban board with borderless column wells and quiet item cards.
pub fn render_projects_detail(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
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

    let mut header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .py(px(18.0))
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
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
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    text(subtitle)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );

    if !board.html_url.is_empty() {
        let url = board.html_url.clone();
        let b_open = bridge.clone();
        header = header.child(secondary_btn(
            locale.tr("Open in Browser", "在浏览器打开", "在瀏覽器開啟"),
            Some(icons::external_link()),
            false,
            theme,
            move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
        ));
    }

    let mut cols_row = view().flex_row().items_start().gap(px(14.0)).p(px(24.0));

    for col in &board.columns {
        let mut column_well = view()
            .w(px(276.0))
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
                    .child(muted_chip(col.items.len().to_string(), theme)),
            );

        for item in &col.items {
            let mut card = view()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(theme.surface_card)
                .shadow_xs()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(match item.entity_number {
                        Some(n) => format!("#{n} {}", item.title),
                        None => item.title.clone(),
                    })
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                );

            if !item.assignees.is_empty() {
                card = card.child(
                    text(
                        item.assignees
                            .iter()
                            .map(|a| format!("@{a}"))
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
            }

            let mut card_actions = view().flex_row().items_center().gap(px(4.0)).pt(px(2.0));
            if item.entity_kind == Some(ForgeEntityKind::Issue)
                && let Some(num) = item.entity_number
            {
                let title = item.title.clone();
                let b_work = bridge.clone();
                let b_bot = bridge.clone();
                card_actions = card_actions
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
                card_actions = card_actions.child(ghost_btn(
                    locale.tr("Open", "打开", "開啟"),
                    Some(icons::external_link()),
                    false,
                    false,
                    theme,
                    move || b_open.send(ForgeHubCommand::OpenExternalUrl(url.clone())),
                ));
            }

            card = card.child(card_actions);
            column_well = column_well.child(card);
        }

        cols_row = cols_row.child(column_well);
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
                .child(scroll().horizontal().w_full().child(cols_row)),
        )
        .into_element()
}

fn render_generic_detail_skeleton(status_label: &'static str, theme: ForgeTheme) -> AnyElement {
    let header = view()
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
        );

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
