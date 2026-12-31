//! Native NSH modal overlays (Create PR/Issue, Merge Confirmation with pinned
//! SHA & strategy selector, External Fork Preview Security Guard) and CLI
//! Readiness setup screen.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{ForgeKind, ForgeReadiness, MergeMethod};

use crate::{
    bridge::{
        CreateComposerMode, ForgeHubBridge, ForgeHubCommand, ForgeHubLocale, ForgeHubSnapshot,
    },
    controls::{danger_btn, icon_btn, primary_btn, secondary_btn, toggle_switch},
    icons,
    theme::{ForgeTheme, with_alpha},
};

/// Centered CLI readiness onboarding plate when `gh` / `glab` / `tea` is missing or unauthenticated.
pub fn render_readiness_setup(
    readiness: &ForgeReadiness,
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let cli_bin = match readiness.kind {
        ForgeKind::GitHub => "gh",
        ForgeKind::GitLab => "glab",
        ForgeKind::Forgejo | ForgeKind::Gitea => "tea",
        _ => "gh",
    };
    let is_default_host = matches!(
        readiness.host.as_str(),
        "" | "github.com" | "gitlab.com" | "codeberg.org" | "gitea.com"
    );

    let (heading, diag, guide_cmd) = if !readiness.binary_present {
        let install_cmd = match (readiness.kind, std::env::consts::OS) {
            (ForgeKind::GitHub, "macos") => "brew install gh".to_string(),
            (ForgeKind::GitHub, "windows") => "winget install GitHub.cli".to_string(),
            (ForgeKind::GitHub, _) => "sudo apt install gh".to_string(),
            (ForgeKind::GitLab, "macos") => "brew install glab".to_string(),
            (ForgeKind::GitLab, "windows") => "winget install GLab.GLab".to_string(),
            (ForgeKind::GitLab, _) => "brew install glab".to_string(),
            (_, "macos") => format!("brew install {cli_bin}"),
            _ => format!("brew install {cli_bin}"),
        };
        (
            locale.tr(
                "Install Forge CLI",
                "安装本地 Forge CLI",
                "安裝本地 Forge CLI",
            ),
            readiness.diagnostic.clone().unwrap_or_else(|| {
                locale.tr_fmt(
                    "`{bin}` CLI was not found on PATH for {host}.",
                    "未在 PATH 中检测到适用于 {host} 的 `{bin}` CLI。",
                    "未在 PATH 中偵測到適用於 {host} 的 `{bin}` CLI。",
                    &[
                        ("bin", cli_bin.to_string()),
                        ("host", readiness.host.clone()),
                    ],
                )
            }),
            install_cmd,
        )
    } else if !readiness.version_supported {
        let upgrade_cmd = match (readiness.kind, std::env::consts::OS) {
            (ForgeKind::GitHub, "macos") => "brew upgrade gh".to_string(),
            (ForgeKind::GitHub, "windows") => "winget upgrade GitHub.cli".to_string(),
            (ForgeKind::GitHub, _) => "sudo apt update && sudo apt upgrade gh".to_string(),
            _ => format!("brew upgrade {cli_bin}"),
        };
        let detected = readiness.cli_version.as_deref().unwrap_or("unknown");
        (
            locale.tr(
                "Upgrade Forge CLI",
                "升级本地 Forge CLI",
                "升級本地 Forge CLI",
            ),
            readiness.diagnostic.clone().unwrap_or_else(|| {
                locale.tr_fmt(
                    "Detected `{bin}` {ver}; minimum supported version is 2.40.0.",
                    "当前检测到 `{bin}` {ver}，最低支持版本为 2.40.0。",
                    "目前偵測到 `{bin}` {ver}，最低支援版本為 2.40.0。",
                    &[("bin", cli_bin.to_string()), ("ver", detected.to_string())],
                )
            }),
            upgrade_cmd,
        )
    } else if !readiness.authenticated {
        let login_cmd = match readiness.kind {
            ForgeKind::GitHub if !is_default_host => {
                format!("gh auth login --hostname {}", readiness.host)
            }
            ForgeKind::GitHub => "gh auth login".to_string(),
            ForgeKind::GitLab if !is_default_host => {
                format!("glab auth login --hostname {}", readiness.host)
            }
            ForgeKind::GitLab => "glab auth login".to_string(),
            ForgeKind::Forgejo | ForgeKind::Gitea => "tea login add".to_string(),
            _ => format!("{cli_bin} auth login"),
        };
        (
            locale.tr(
                "Authenticate Forge CLI",
                "登录本地 Forge CLI",
                "登入本地 Forge CLI",
            ),
            readiness.diagnostic.clone().unwrap_or_else(|| {
                locale.tr_fmt(
                    "`{bin}` is not authenticated for {host}.",
                    "`{bin}` 尚未登录 {host}。",
                    "`{bin}` 尚未登入 {host}。",
                    &[
                        ("bin", cli_bin.to_string()),
                        ("host", readiness.host.clone()),
                    ],
                )
            }),
            login_cmd,
        )
    } else {
        let scopes = if readiness.missing_scopes.is_empty() {
            "repo,read:org,workflow".to_string()
        } else {
            readiness.missing_scopes.join(",")
        };
        let refresh_cmd = if !is_default_host && readiness.kind == ForgeKind::GitHub {
            format!("gh auth refresh --hostname {} -s {scopes}", readiness.host)
        } else {
            format!("{cli_bin} auth refresh -s {scopes}")
        };
        (
            locale.tr(
                "Grant Missing CLI Scopes",
                "补充 CLI 权限范围",
                "補充 CLI 權限範圍",
            ),
            readiness.diagnostic.clone().unwrap_or_else(|| {
                locale.tr_fmt(
                    "Missing required scopes: {scopes}.",
                    "缺少必需权限范围：{scopes}。",
                    "缺少必需權限範圍：{scopes}。",
                    &[("scopes", scopes)],
                )
            }),
            refresh_cmd,
        )
    };

    let b_retry = bridge.clone();
    let b_copy = bridge.clone();
    let copy_cmd = guide_cmd.clone();
    let copied_toast = locale
        .tr(
            "Command copied to clipboard",
            "已复制命令到剪贴板",
            "已複製指令到剪貼簿",
        )
        .to_string();

    view()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(28.0))
        .bg(theme.canvas_bg)
        .child(
            view()
                .w(px(480.0))
                .p(px(24.0))
                .rounded(px(16.0))
                .bg(theme.surface_subtle)
                .flex_col()
                .gap(px(16.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .size(px(40.0))
                                .rounded(px(11.0))
                                .bg(theme.surface_card)
                                .items_center()
                                .justify_center()
                                .child(svg(icons::terminal()).size(px(18.0)).text_color(theme.fg)),
                        )
                        .child(
                            view()
                                .flex_col()
                                .gap(px(3.0))
                                .flex_1()
                                .child(
                                    text(heading)
                                        .text_size(px(15.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                )
                                .child(
                                    text(diag)
                                        .text_size(px(12.5))
                                        .line_height(px(18.0))
                                        .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_card)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(guide_cmd)
                                .flex_1()
                                .text_size(px(12.5))
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(icon_btn(
                            icons::copy(),
                            26.0,
                            13.0,
                            theme.fg_muted,
                            None,
                            false,
                            theme,
                            move || {
                                b_copy.send(ForgeHubCommand::CopyText {
                                    text: copy_cmd.clone(),
                                    toast: copied_toast.clone(),
                                });
                            },
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(primary_btn(
                            locale.tr("Check Again", "重新检测", "重新檢測"),
                            Some(icons::refresh()),
                            snap.loading,
                            theme,
                            move || b_retry.send(ForgeHubCommand::Refresh),
                        )),
                ),
        )
}

/// Modal dialog for creating a new PR or Issue (replaces full-pane inline takeover).
///
/// The outer modal shell and text inputs stay mounted for the entire open
/// session while dynamic hints and footer busy states update in fine-grained
/// inner slots so keystrokes and background snapshot refreshes never replay the
/// entrance animation or drop input focus.
#[allow(clippy::too_many_arguments)]
pub fn render_create_modal(
    create_mode: CreateComposerMode,
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    title_draft: Signal<String>,
    body_draft: Signal<String>,
) -> AnyElement {
    if create_mode == CreateComposerMode::None {
        return view().size(px(0.0)).into_element();
    }

    let is_pr = create_mode == CreateComposerMode::CreatePr;
    let heading = if is_pr {
        locale.tr("New Pull Request", "创建 Pull Request", "建立 Pull Request")
    } else {
        locale.tr("New Issue", "创建 Issue", "建立 Issue")
    };

    let b_close_bg = bridge.clone();
    let b_close_btn = bridge.clone();
    let b_footer = bridge;

    let convention_hint_slot = dynamic(move || {
        let hint: Option<String> = snapshot.with(|snap| {
            if is_pr && !snap.conventions.suggested_reviewers.is_empty() {
                Some(locale.tr_fmt(
                    "Suggested reviewers from CODEOWNERS: {list}",
                    "CODEOWNERS 建议审阅人：{list}",
                    "CODEOWNERS 建議審閱人：{list}",
                    &[("list", snap.conventions.suggested_reviewers.join(", "))],
                ))
            } else if !is_pr && !snap.conventions.issue_templates.is_empty() {
                Some(locale.tr_fmt(
                    "Issue templates detected: {list}",
                    "检测到 Issue 模板：{list}",
                    "偵測到 Issue 範本：{list}",
                    &[("list", snap.conventions.issue_templates.join(", "))],
                ))
            } else {
                None
            }
        });
        if let Some(hint) = hint {
            text(hint)
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .into_element()
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let form_body = view()
        .w_full()
        .p(px(20.0))
        .flex_col()
        .gap(px(14.0))
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr("Title", "标题", "標題"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .value(move || title_draft.get())
                                .placeholder(locale.tr(
                                    "Concise summary of the change",
                                    "简明扼要地概括本次变更",
                                    "簡明扼要地概括本次變更",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(13.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| title_draft.set(v.to_string())),
                        ),
                ),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr("Description", "描述", "描述"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .multiline(true)
                                .min_h(px(150.0))
                                .value(move || body_draft.get())
                                .placeholder(locale.tr(
                                    "Context, motivation, and testing notes (Markdown supported)",
                                    "补充背景、动机与验证方式（支持 Markdown）",
                                    "補充背景、動機與驗證方式（支援 Markdown）",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| body_draft.set(v.to_string())),
                        ),
                ),
        )
        .child(convention_hint_slot);

    let footer_state_memo =
        computed(move || snapshot.with(|s| (s.busy_action, s.ai_draft_running)));
    let footer_slot = dynamic(move || {
        let (busy_action, ai_draft_running) = footer_state_memo.get();
        let b_cancel = b_footer.clone();
        let b_draft = b_footer.clone();
        let b_submit = b_footer.clone();

        let mut footer_right = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                busy_action,
                theme,
                move || b_cancel.send(ForgeHubCommand::CloseCreateModal),
            ));

        if is_pr {
            footer_right = footer_right.child(secondary_btn(
                locale.tr("Create Draft", "创建为草稿", "建立為草稿"),
                None,
                busy_action,
                theme,
                move || {
                    b_draft.send(ForgeHubCommand::SubmitCreate {
                        title: title_draft.get_untracked(),
                        body: body_draft.get_untracked(),
                        draft: true,
                    });
                },
            ));
        }

        footer_right = footer_right.child(primary_btn(
            if is_pr {
                locale.tr("Create PR", "创建 PR", "建立 PR")
            } else {
                locale.tr("Create Issue", "创建 Issue", "建立 Issue")
            },
            None,
            busy_action,
            theme,
            move || {
                b_submit.send(ForgeHubCommand::SubmitCreate {
                    title: title_draft.get_untracked(),
                    body: body_draft.get_untracked(),
                    draft: false,
                });
            },
        ));

        let mut footer_row = view()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0));

        if is_pr {
            let b_ai_draft = b_footer.clone();
            let ai_label = if ai_draft_running {
                locale.tr("Drafting", "起草中", "起草中")
            } else {
                locale.tr("AI Draft", "AI 起草", "AI 起草")
            };
            footer_row = footer_row.child(secondary_btn(
                ai_label,
                Some(icons::sparkles()),
                busy_action || ai_draft_running,
                theme,
                move || b_ai_draft.send(ForgeHubCommand::DraftPrWithAi),
            ));
        } else {
            footer_row = footer_row.child(view());
        }

        footer_row.child(footer_right).into_element()
    });

    let modal = view()
        .w(px(560.0))
        .max_w(px(620.0))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_ev: &PressEvent| {})
        // Header
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(15.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(if is_pr {
                                icons::git_pull_request()
                            } else {
                                icons::circle_dot()
                            })
                            .size(px(16.0))
                            .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(heading)
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    14.0,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || b_close_btn.send(ForgeHubCommand::CloseCreateModal),
                )),
        )
        .child(form_body)
        .child(footer_slot);

    modal_scrim(theme, modal, move || {
        b_close_bg.send(ForgeHubCommand::CloseCreateModal)
    })
    .into_element()
}

/// Modal dialog for confirming PR merge with pinned `head_sha`, merge method, and delete-branch toggle.
pub fn render_merge_modal(
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> AnyElement {
    let Some(initial) = snapshot.with_untracked(|s| s.pending_merge.clone()) else {
        return view().size(px(0.0)).into_element();
    };
    let short_sha: String = initial.head_sha.chars().take(8).collect();
    let b_bg = bridge.clone();
    let b_close = bridge.clone();
    let b_controls = bridge.clone();
    let b_footer = bridge;

    let merge_controls_slot = dynamic(move || {
        let Some((current_method, del_branch)) = snapshot.with(|s| {
            s.pending_merge
                .as_ref()
                .map(|m| (m.method, m.delete_branch))
        }) else {
            return view().size(px(0.0)).into_element();
        };

        let methods = [
            (
                MergeMethod::Squash,
                locale.tr("Squash", "压缩合并", "壓縮合併"),
            ),
            (
                MergeMethod::Merge,
                locale.tr("Merge Commit", "合并提交", "合併提交"),
            ),
            (
                MergeMethod::Rebase,
                locale.tr("Rebase", "变基合并", "變基合併"),
            ),
        ];

        let mut method_row = view()
            .w_full()
            .p(px(3.0))
            .rounded(px(9.0))
            .bg(theme.pill_track)
            .flex_row()
            .gap(px(3.0));

        for (method, label) in methods {
            let active = current_method == method;
            let b_m = b_controls.clone();
            let mut btn = button()
                .on_press(move || b_m.send(ForgeHubCommand::SetMergeMethod(method)))
                .flex_1()
                .h(px(28.0))
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .bg(if active {
                    theme.surface_card
                } else {
                    rgba(0x00000000).into()
                })
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { theme.fg } else { theme.fg_muted }),
                );
            if active {
                btn = btn.shadow_xs();
            }
            method_row = method_row.child(btn);
        }

        let b_del = b_controls.clone();
        view()
            .w_full()
            .flex_col()
            .gap(px(14.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("Merge Strategy", "合并策略", "合併策略"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(method_row),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr(
                            "Delete source branch after merge",
                            "合并后删除源分支",
                            "合併後刪除來源分支",
                        ))
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                    )
                    .child(toggle_switch(del_branch, theme, move || {
                        b_del.send(ForgeHubCommand::SetMergeDeleteBranch(!del_branch));
                    })),
            )
            .into_element()
    });

    let busy_memo = computed(move || snapshot.with(|s| s.busy_action));
    let footer_slot = dynamic(move || {
        let busy_action = busy_memo.get();
        let b_cancel = b_footer.clone();
        let b_confirm = b_footer.clone();
        view()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                busy_action,
                theme,
                move || b_cancel.send(ForgeHubCommand::CancelMergeModal),
            ))
            .child(primary_btn(
                locale.tr("Confirm Merge", "确认合并", "確認合併"),
                Some(icons::git_merge()),
                busy_action,
                theme,
                move || b_confirm.send(ForgeHubCommand::ConfirmMergePr),
            ))
            .into_element()
    });

    let modal = view()
        .w(px(460.0))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_ev: &PressEvent| {})
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(15.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::git_merge())
                                .size(px(16.0))
                                .text_color(theme.merged),
                        )
                        .child(
                            text(locale.tr_fmt(
                                "Merge Pull Request #{num}",
                                "合并 Pull Request #{num}",
                                "合併 Pull Request #{num}",
                                &[("num", initial.pr_number.to_string())],
                            ))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        ),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    14.0,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || b_close.send(ForgeHubCommand::CancelMergeModal),
                )),
        )
        .child(
            view()
                .w_full()
                .p(px(20.0))
                .flex_col()
                .gap(px(14.0))
                .child(
                    view()
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(initial.title)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr_fmt(
                                "Pinned head commit: {sha}",
                                "锁定提交 SHA：{sha}（若远端有新提交将自动中止）",
                                "鎖定提交 SHA：{sha}（若遠端有新提交將自動中止）",
                                &[("sha", short_sha)],
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(merge_controls_slot),
        )
        .child(footer_slot);

    modal_scrim(theme, modal, move || {
        b_bg.send(ForgeHubCommand::CancelMergeModal)
    })
    .into_element()
}

/// Security confirmation modal before checking out and running an untrusted external fork PR.
pub fn render_fork_preview_modal(
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
) -> AnyElement {
    let Some(guard) = snapshot.with_untracked(|s| s.pending_fork_preview.clone()) else {
        return view().size(px(0.0)).into_element();
    };
    let b_bg = bridge.clone();
    let b_footer = bridge;

    let busy_memo = computed(move || snapshot.with(|s| s.busy_action));
    let footer_slot = dynamic(move || {
        let busy_action = busy_memo.get();
        let b_cancel = b_footer.clone();
        let b_confirm = b_footer.clone();
        view()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                busy_action,
                theme,
                move || b_cancel.send(ForgeHubCommand::CancelForkPreviewModal),
            ))
            .child(danger_btn(
                locale.tr("Confirm Preview", "确认并创建预览", "確認並建立預覽"),
                busy_action,
                theme,
                move || {
                    b_confirm.send(ForgeHubCommand::StartPrPreview {
                        confirmed_external_fork: true,
                    });
                },
            ))
            .into_element()
    });

    let modal = view()
        .w(px(440.0))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_ev: &PressEvent| {})
        .child(
            view()
                .p(px(20.0))
                .flex_col()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            view()
                                .size(px(36.0))
                                .rounded(px(10.0))
                                .bg(with_alpha(theme.warning, if theme.dark { 0.16 } else { 0.12 }))
                                .items_center()
                                .justify_center()
                                .child(
                                    svg(icons::shield_alert())
                                        .size(px(18.0))
                                        .text_color(theme.warning),
                                ),
                        )
                        .child(
                            view()
                                .flex_col()
                                .gap(px(2.0))
                                .flex_1()
                                .child(
                                    text(locale.tr(
                                        "External Fork Preview",
                                        "外部 Fork 预览确认",
                                        "外部 Fork 預覽確認",
                                    ))
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    text(format!(
                                        "PR #{} ({}) · @{}",
                                        guard.pr_number, guard.head_ref, guard.author_login
                                    ))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(
                    text(locale.tr(
                        "Previewing an external fork checks out third-party code into a local worktree. Review the diff before running build or dev commands.",
                        "预览外部 Fork 会将第三方提交的代码检出到本地工作树，请先审查 Diff 再继续运行构建或开发服务。",
                        "預覽外部 Fork 會將第三方提交的程式碼檢出到本地工作樹，請先審查 Diff 再繼續執行建置或開發服務。",
                    ))
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_color(theme.fg_secondary),
                ),
        )
        .child(footer_slot);

    modal_scrim(theme, modal, move || {
        b_bg.send(ForgeHubCommand::CancelForkPreviewModal)
    })
    .into_element()
}

/// Parse `key=value` lines for manual `workflow_dispatch` inputs.
/// Ignores blank lines and `#` comments; splits on the first `=` so values may contain `=`.
pub fn parse_workflow_dispatch_inputs(raw: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                map.insert(key.to_string(), v.trim().to_string());
            }
        }
    }
    map
}

/// Modal dialog for manually triggering a GitHub Actions `workflow_dispatch` run.
#[allow(clippy::too_many_arguments)]
pub fn render_dispatch_workflow_modal(
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    selected_workflow_id: Signal<String>,
    git_ref_draft: Signal<String>,
    inputs_draft: Signal<String>,
) -> AnyElement {
    let b_bg = bridge.clone();
    let b_close = bridge.clone();
    let b_footer = bridge;

    let resolve_workflow_id = move |snap: &ForgeHubSnapshot, cur: &str| -> String {
        if !cur.trim().is_empty()
            && snap
                .ci_workflows
                .iter()
                .any(|w| w.id.to_string() == cur || w.path == cur)
        {
            cur.to_string()
        } else {
            snap.ci_workflows
                .first()
                .map(|w| w.id.to_string())
                .unwrap_or_default()
        }
    };

    let wf_list_slot = dynamic(move || {
        let cur = selected_workflow_id.get();
        let (workflows, loading_or_refreshing, current_wf_id) = snapshot.with(|snap| {
            let resolved = resolve_workflow_id(snap, &cur);
            (
                snap.ci_workflows.clone(),
                snap.loading || snap.refreshing,
                resolved,
            )
        });

        let mut wf_list = view().w_full().flex_col().gap(px(6.0));
        if workflows.is_empty() {
            wf_list = wf_list.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(14.0))
                    .rounded(px(9.0))
                    .bg(theme.surface_subtle)
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
                    .child(
                        text(if loading_or_refreshing {
                            locale.tr(
                                "Loading repository workflows",
                                "正在加载仓库工作流定义",
                                "正在載入倉庫工作流定義",
                            )
                        } else {
                            locale.tr(
                                "No active workflows found in this repository.",
                                "当前仓库未发现可手动触发的活跃工作流。",
                                "目前倉庫未發現可手動觸發的活躍工作流。",
                            )
                        })
                        .text_size(px(12.5))
                        .text_color(theme.fg_muted),
                    ),
            );
        } else {
            for wf in &workflows {
                let wf_id = wf.id.to_string();
                let is_selected = wf_id == current_wf_id || wf.path == current_wf_id;
                let wf_id_click = wf_id.clone();
                let border_c = if is_selected {
                    theme.primary
                } else {
                    theme.border_subtle
                };
                let bg_c = if is_selected {
                    with_alpha(theme.primary, if theme.dark { 0.14 } else { 0.08 })
                } else {
                    theme.surface_card
                };
                let hover_c = theme.surface_hover;

                wf_list = wf_list.child(
                    button()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(bg_c)
                        .border(px(1.0))
                        .border_color(border_c)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .hover(move |s| s.bg(if is_selected { bg_c } else { hover_c }))
                        .on_press(move || selected_workflow_id.set(wf_id_click.clone()))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(wf.name.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(wf.path.clone())
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .size(px(14.0))
                                .rounded_full()
                                .border(px(1.5))
                                .border_color(if is_selected {
                                    theme.primary
                                } else {
                                    theme.border_strong
                                })
                                .items_center()
                                .justify_center()
                                .child(view().size(px(6.5)).rounded_full().bg(if is_selected {
                                    theme.primary
                                } else {
                                    rgba(0x00000000).into()
                                })),
                        ),
                );
            }
        }
        wf_list.into_element()
    });

    let inputs_label_slot = dynamic(move || {
        let parsed_input_count = parse_workflow_dispatch_inputs(&inputs_draft.get()).len();
        let inputs_label = if parsed_input_count > 0 {
            locale.tr_fmt(
                "Inputs (optional · {count} parsed)",
                "输入参数（可选 · 已解析 {count} 项）",
                "輸入參數（可選 · 已解析 {count} 項）",
                &[("count", parsed_input_count.to_string())],
            )
        } else {
            locale
                .tr(
                    "Inputs (optional, key=value per line)",
                    "输入参数（可选，每行 key=value）",
                    "輸入參數（可選，每行 key=value）",
                )
                .to_string()
        };
        text(inputs_label)
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_secondary)
            .into_element()
    });

    let footer_state_memo = computed(move || {
        let cur = selected_workflow_id.get();
        let has_ref = git_ref_draft.with(|s| !s.trim().is_empty());
        let (busy_action, has_wf) = snapshot.with(|snap| {
            (
                snap.busy_action,
                !resolve_workflow_id(snap, &cur).trim().is_empty(),
            )
        });
        (busy_action, !busy_action && has_wf && has_ref)
    });
    let footer_slot = dynamic(move || {
        let (busy_action, can_submit) = footer_state_memo.get();
        let b_cancel = b_footer.clone();
        let b_run = b_footer.clone();

        view()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                busy_action,
                theme,
                move || b_cancel.send(ForgeHubCommand::CloseDispatchWorkflowModal),
            ))
            .child(primary_btn(
                locale.tr("Run Workflow", "触发工作流", "觸發工作流"),
                Some(icons::play_circle()),
                !can_submit,
                theme,
                move || {
                    let cur = selected_workflow_id.get_untracked();
                    let submit_wf_id =
                        snapshot.with_untracked(|snap| resolve_workflow_id(snap, &cur));
                    let git_ref = git_ref_draft.get_untracked().trim().to_string();
                    let inputs = parse_workflow_dispatch_inputs(&inputs_draft.get_untracked());
                    if !submit_wf_id.is_empty() && !git_ref.is_empty() {
                        b_run.send(ForgeHubCommand::DispatchWorkflow {
                            workflow_id: submit_wf_id,
                            git_ref,
                            inputs,
                        });
                    }
                },
            ))
            .into_element()
    });

    let modal = view()
        .w(px(520.0))
        .max_w(px(580.0))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_ev: &PressEvent| {})
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(15.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::play_circle())
                                .size(px(16.0))
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(locale.tr("Run Workflow", "手动触发工作流", "手動觸發工作流"))
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    14.0,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || b_close.send(ForgeHubCommand::CloseDispatchWorkflowModal),
                )),
        )
        .child(
            view()
                .w_full()
                .p(px(20.0))
                .flex_col()
                .gap(px(14.0))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("Workflow", "工作流", "工作流"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(scroll().max_h(px(200.0)).w_full().child(wf_list_slot)),
                )
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("Branch or Tag", "分支或标签", "分支或標籤"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border(px(1.0))
                                .border_color(theme.border)
                                .child(
                                    input()
                                        .w_full()
                                        .value(move || git_ref_draft.get())
                                        .placeholder("main")
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.fg)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| git_ref_draft.set(v.to_string())),
                                ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.0))
                        .child(inputs_label_slot)
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border(px(1.0))
                                .border_color(theme.border)
                                .child(
                                    input()
                                        .w_full()
                                        .multiline(true)
                                        .min_h(px(72.0))
                                        .value(move || inputs_draft.get())
                                        .placeholder("environment=staging\ndry_run=true")
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.fg)
                                        .text_size(px(12.5))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| inputs_draft.set(v.to_string())),
                                ),
                        ),
                ),
        )
        .child(footer_slot);

    modal_scrim(theme, modal, move || {
        b_bg.send(ForgeHubCommand::CloseDispatchWorkflowModal)
    })
    .into_element()
}

/// Modal dialog for creating a new GitHub Release Draft (always saves as draft).
#[allow(clippy::too_many_arguments)]
pub fn render_create_release_draft_modal(
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    tag_draft: Signal<String>,
    target_draft: Signal<String>,
    title_draft: Signal<String>,
    notes_draft: Signal<String>,
    prerelease_draft: Signal<bool>,
) -> AnyElement {
    let b_bg = bridge.clone();
    let b_close = bridge.clone();
    let b_footer = bridge;

    let repo_label = snapshot.with_untracked(|snap| {
        snap.repo
            .as_ref()
            .map(|r| format!("{}/{}", r.owner, r.name))
            .unwrap_or_default()
    });

    let prerelease_toggle_slot = dynamic(move || {
        let is_prerelease = prerelease_draft.get();
        toggle_switch(is_prerelease, theme, move || {
            prerelease_draft.set(!prerelease_draft.get_untracked());
        })
        .into_element()
    });

    let footer_state_memo = computed(move || {
        let busy_action = snapshot.with(|s| s.busy_action);
        let has_tag = tag_draft.with(|s| !s.trim().is_empty());
        (busy_action, !busy_action && has_tag)
    });
    let footer_slot = dynamic(move || {
        let (busy_action, can_submit) = footer_state_memo.get();
        let b_cancel = b_footer.clone();
        let b_submit = b_footer.clone();
        view()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                busy_action,
                theme,
                move || b_cancel.send(ForgeHubCommand::CloseCreateReleaseDraftModal),
            ))
            .child(primary_btn(
                locale.tr("Create Draft", "创建发布草稿", "建立發佈草稿"),
                Some(icons::tag()),
                !can_submit,
                theme,
                move || {
                    let tag_name = tag_draft.get_untracked().trim().to_string();
                    if tag_name.is_empty() {
                        return;
                    }
                    let target_raw = target_draft.get_untracked();
                    let target_trimmed = target_raw.trim();
                    let target_commitish = if target_trimmed.is_empty() {
                        None
                    } else {
                        Some(target_trimmed.to_string())
                    };
                    b_submit.send(ForgeHubCommand::CreateReleaseDraft {
                        tag_name,
                        target_commitish,
                        title: title_draft.get_untracked(),
                        notes: notes_draft.get_untracked(),
                        prerelease: prerelease_draft.get_untracked(),
                    });
                },
            ))
            .into_element()
    });

    let modal = view()
        .w(px(560.0))
        .max_w(px(620.0))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_ev: &PressEvent| {})
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(15.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::tag())
                                .size(px(16.0))
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(locale.tr(
                                "New Release Draft",
                                "新建发布草稿",
                                "新建發佈草稿",
                            ))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(if !repo_label.is_empty() {
                            text(repo_label)
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted)
                                .into_element()
                        } else {
                            view().into_element()
                        }),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    14.0,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || b_close.send(ForgeHubCommand::CloseCreateReleaseDraftModal),
                )),
        )
        .child(
            view()
                .w_full()
                .p(px(20.0))
                .flex_col()
                .gap(px(14.0))
                // Tag + Target row
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    text(locale.tr("Tag Name", "版本标签", "版本標籤"))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_secondary),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .rounded(px(9.0))
                                        .bg(theme.input_bg)
                                        .border(px(1.0))
                                        .border_color(theme.border)
                                        .child(
                                            input()
                                                .w_full()
                                                .value(move || tag_draft.get())
                                                .placeholder("v0.1.18")
                                                .placeholder_color(theme.fg_muted)
                                                .caret_color(theme.fg)
                                                .text_size(px(13.0))
                                                .text_color(theme.fg)
                                                .on_change(move |v: &str| {
                                                    tag_draft.set(v.to_string())
                                                }),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    text(locale.tr(
                                        "Target Branch or Commit (optional)",
                                        "目标分支或提交（可选）",
                                        "目標分支或提交（可選）",
                                    ))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .rounded(px(9.0))
                                        .bg(theme.input_bg)
                                        .border(px(1.0))
                                        .border_color(theme.border)
                                        .child(
                                            input()
                                                .w_full()
                                                .value(move || target_draft.get())
                                                .placeholder("main")
                                                .placeholder_color(theme.fg_muted)
                                                .caret_color(theme.fg)
                                                .text_size(px(13.0))
                                                .text_color(theme.fg)
                                                .on_change(move |v: &str| {
                                                    target_draft.set(v.to_string())
                                                }),
                                        ),
                                ),
                        ),
                )
                // Title
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr(
                                "Release Title (optional)",
                                "发布标题（可选）",
                                "發佈標題（可選）",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border(px(1.0))
                                .border_color(theme.border)
                                .child(
                                    input()
                                        .w_full()
                                        .value(move || title_draft.get())
                                        .placeholder(locale.tr(
                                            "Defaults to tag name if left empty",
                                            "留空时默认使用版本标签",
                                            "留空時預設使用版本標籤",
                                        ))
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.fg)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| title_draft.set(v.to_string())),
                                ),
                        ),
                )
                // Notes
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("Release Notes", "发布说明", "發佈說明"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border(px(1.0))
                                .border_color(theme.border)
                                .child(
                                    input()
                                        .w_full()
                                        .multiline(true)
                                        .min_h(px(130.0))
                                        .value(move || notes_draft.get())
                                        .placeholder(locale.tr(
                                            "Highlights, fixes, and upgrade notes (Markdown supported)",
                                            "填写主要变更、修复与升级说明（支持 Markdown）",
                                            "填寫主要變更、修復與升級說明（支援 Markdown）",
                                        ))
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.fg)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| notes_draft.set(v.to_string())),
                                ),
                        ),
                )
                // Pre-release toggle
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .border(px(1.0))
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
                                .gap(px(2.0))
                                .child(
                                    text(locale.tr(
                                        "Mark as Pre-release",
                                        "标记为预发布版本",
                                        "標記為預發佈版本",
                                    ))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    text(locale.tr(
                                        "Flag this draft as a preview build before final publication.",
                                        "正式发布前标记为测试或候选预览版本。",
                                        "正式發佈前標記為測試或候選預覽版本。",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted),
                                ),
                        )
                        .child(prerelease_toggle_slot),
                )
                // Safe draft-only notice
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(with_alpha(theme.info, if theme.dark { 0.14 } else { 0.08 }))
                        .border(px(1.0))
                        .border_color(with_alpha(theme.info, if theme.dark { 0.30 } else { 0.22 }))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::shield_check())
                                .size(px(14.5))
                                .flex_shrink_0()
                                .text_color(theme.info),
                        )
                        .child(
                            text(locale.tr(
                                "Always saved as a Draft release — publish manually on the forge after review.",
                                "始终保存为 Draft 草稿，需在代码托管平台人工核对后手动发布。",
                                "始終儲存為 Draft 草稿，需在程式碼託管平台人工核對後手動發佈。",
                            ))
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                        ),
                ),
        )
        .child(footer_slot);

    modal_scrim(theme, modal, move || {
        b_bg.send(ForgeHubCommand::CloseCreateReleaseDraftModal)
    })
    .into_element()
}

/// Modal dialog for verifying and storing a GitHub App identity (`<slug>[bot]`)
/// for Repo Steward automation. Private keys are stored exclusively in the host
/// secret store (OS Keychain / host secret file) and never persisted in SQLite.
///
/// The modal shell and all four inputs stay stably mounted for the entire open
/// session while error state, saving status, and submit availability update in
/// localized inner `dynamic` slots — eliminating entrance-animation flicker and
/// focus/caret disruption on every keystroke or background snapshot refresh.
#[allow(clippy::too_many_arguments)]
pub fn render_github_app_modal(
    snapshot: Signal<Arc<ForgeHubSnapshot>>,
    locale: ForgeHubLocale,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    host_draft: Signal<String>,
    app_id_draft: Signal<String>,
    pem_path_draft: Signal<String>,
    pem_draft: Signal<String>,
) -> AnyElement {
    let b_close = bridge.clone();
    let b_footer = bridge.clone();
    let b_bg = bridge;

    let repo_label = snapshot.with_untracked(|snap| {
        snap.repo
            .as_ref()
            .map(|r| format!("{}/{}", r.owner, r.name))
            .unwrap_or_default()
    });

    let error_memo = computed(move || {
        snapshot.with(|snap| {
            snap.github_app_error
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
    });
    let error_slot = dynamic(move || {
        let Some(err) = error_memo.get() else {
            return view().size(px(0.0)).into_element();
        };
        view()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .bg(with_alpha(
                theme.danger,
                if theme.dark { 0.16 } else { 0.09 },
            ))
            .border(px(1.0))
            .border_color(with_alpha(
                theme.danger,
                if theme.dark { 0.38 } else { 0.26 },
            ))
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .child(
                svg(icons::shield_alert())
                    .size(px(14.5))
                    .flex_shrink_0()
                    .text_color(theme.danger),
            )
            .child(
                text(err)
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(theme.fg)
                    .flex_1(),
            )
            .into_element()
    });

    let body = view()
        .w_full()
        .p(px(20.0))
        .flex_col()
        .gap(px(14.0))
        // Host + App ID row
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("GitHub Host", "GitHub 主机", "GitHub 主機"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border(px(1.0))
                                .border_color(theme.border)
                                .child(
                                    input()
                                        .w_full()
                                        .value(move || host_draft.get())
                                        .placeholder("github.com")
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.fg)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| host_draft.set(v.to_string())),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("App ID", "App ID", "App ID"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
                                .border(px(1.0))
                                .border_color(theme.border)
                                .child(
                                    input()
                                        .w_full()
                                        .value(move || app_id_draft.get())
                                        .placeholder("1234567")
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.fg)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| {
                                            app_id_draft.set(v.to_string())
                                        }),
                                ),
                        ),
                ),
        )
        // PEM file path
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "Private Key File Path (.pem)",
                        "私钥文件路径 (.pem)",
                        "私鑰檔案路徑 (.pem)",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .value(move || pem_path_draft.get())
                                .placeholder("~/Downloads/vibex-ai.private-key.pem")
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| pem_path_draft.set(v.to_string())),
                        ),
                ),
        )
        // Or paste raw PEM
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "Or Paste Private Key PEM",
                        "或直接粘贴私钥 PEM 内容",
                        "或直接貼上私鑰 PEM 內容",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .multiline(true)
                                .min_h(px(108.0))
                                .value(move || pem_draft.get())
                                .placeholder("-----BEGIN RSA PRIVATE KEY-----\n...\n-----END RSA PRIVATE KEY-----")
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| pem_draft.set(v.to_string())),
                        ),
                ),
        )
        // Security notice
        .child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(9.0))
                .bg(with_alpha(
                    theme.info,
                    if theme.dark { 0.14 } else { 0.08 },
                ))
                .border(px(1.0))
                .border_color(with_alpha(
                    theme.info,
                    if theme.dark { 0.30 } else { 0.22 },
                ))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(icons::shield_check())
                        .size(px(14.5))
                        .flex_shrink_0()
                        .text_color(theme.info),
                )
                .child(
                    text(locale.tr(
                        "Stored exclusively in your OS Keychain / host secret store (never in SQLite). Installation ID and bot login are auto-discovered via GitHub API.",
                        "私钥仅存入系统钥匙串 / 宿主机密钥库（绝不写入 SQLite）；验证时自动识别 Bot 账号与当前仓库的安装 ID。",
                        "私鑰僅存入系統鑰匙圈 / 宿主題金鑰庫（絕不寫入 SQLite）；驗證時自動識別 Bot 帳號與目前倉庫的安裝 ID。",
                    ))
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(theme.fg_secondary)
                    .flex_1(),
                ),
        )
        .child(error_slot);

    let saving_memo = computed(move || snapshot.with(|s| s.github_app_saving));
    let close_btn_slot = dynamic(move || {
        let saving = saving_memo.get();
        let b_close = b_close.clone();
        icon_btn(
            icons::x_mark(),
            26.0,
            14.0,
            theme.fg_muted,
            None,
            saving,
            theme,
            move || b_close.send(ForgeHubCommand::CloseGitHubAppModal),
        )
        .into_element()
    });

    let footer_state_memo = computed(move || {
        let saving = saving_memo.get();
        let valid_app_id =
            app_id_draft.with(|raw| raw.trim().parse::<u64>().ok().is_some_and(|id| id > 0));
        let has_key_material = pem_path_draft.with(|s| !s.trim().is_empty())
            || pem_draft.with(|s| !s.trim().is_empty());
        (saving, !saving && valid_app_id && has_key_material)
    });
    let footer_slot = dynamic(move || {
        let (saving, can_submit) = footer_state_memo.get();
        let b_cancel = b_footer.clone();
        let b_submit = b_footer.clone();

        view()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                saving,
                theme,
                move || b_cancel.send(ForgeHubCommand::CloseGitHubAppModal),
            ))
            .child(primary_btn(
                if saving {
                    locale.tr("Verifying", "正在验证", "正在驗證")
                } else {
                    locale.tr("Verify & Connect", "验证并连接", "驗證並連接")
                },
                Some(icons::shield_check()),
                !can_submit,
                theme,
                move || {
                    let Some(app_id) = app_id_draft
                        .get_untracked()
                        .trim()
                        .parse::<u64>()
                        .ok()
                        .filter(|id| *id > 0)
                    else {
                        return;
                    };
                    let host = host_draft.get_untracked().trim().to_string();
                    let path_raw = pem_path_draft.get_untracked();
                    let pem_raw = pem_draft.get_untracked();
                    let private_key_path =
                        (!path_raw.trim().is_empty()).then(|| path_raw.trim().to_string());
                    let private_key_pem =
                        (!pem_raw.trim().is_empty()).then(|| pem_raw.trim().to_string());
                    if private_key_path.is_none() && private_key_pem.is_none() {
                        return;
                    }
                    b_submit.send(ForgeHubCommand::SaveGitHubAppProfile {
                        host,
                        app_id,
                        private_key_path,
                        private_key_pem,
                    });
                },
            ))
            .into_element()
    });

    let modal = view()
        .w(px(560.0))
        .max_w(px(620.0))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border(px(1.0))
        .border_color(theme.border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_ev: &PressEvent| {})
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(15.0))
                .border_b(px(1.0))
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::bot())
                                .size(px(16.0))
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(locale.tr(
                                "Connect GitHub App",
                                "连接 GitHub App",
                                "連接 GitHub App",
                            ))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(if !repo_label.is_empty() {
                            text(repo_label)
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted)
                                .into_element()
                        } else {
                            view().into_element()
                        }),
                )
                .child(close_btn_slot),
        )
        .child(body)
        .child(footer_slot);

    modal_scrim(theme, modal, move || {
        if !snapshot.with_untracked(|s| s.github_app_saving) {
            b_bg.send(ForgeHubCommand::CloseGitHubAppModal);
        }
    })
    .into_element()
}

fn modal_scrim(theme: ForgeTheme, modal: View, on_dismiss: impl Fn() + 'static) -> View {
    use nsh_core::animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec};

    let mut scrim = view()
        .absolute()
        .inset(px(0.0))
        .z_index(45)
        .bg(theme.scrim)
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_press(on_dismiss);

    let mut card = modal;
    if !reduce_motion() {
        let scrim_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(180.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::Opacity, [0.0, 1.0]),
        );
        let card_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(220.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::Opacity, [0.0, 1.0])
            .values(MotionChannel::ScaleX, [0.98, 1.0])
            .values(MotionChannel::ScaleY, [0.98, 1.0])
            .values(MotionChannel::TranslateY, [-6.0, 0.0]),
        );
        scrim = scrim.bind_motion(&scrim_motion);
        card = card.bind_motion(&card_motion);
    }

    scrim.child(card)
}

#[cfg(test)]
mod tests {
    use super::parse_workflow_dispatch_inputs;

    #[test]
    fn parses_key_value_lines_and_ignores_comments() {
        let parsed = parse_workflow_dispatch_inputs(
            "\n# comment\n  environment = staging \nflags=--a=1 --b=2\ninvalid_line\n=missing_key\ndry_run=true\n",
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed.get("environment").map(String::as_str),
            Some("staging")
        );
        assert_eq!(parsed.get("flags").map(String::as_str), Some("--a=1 --b=2"));
        assert_eq!(parsed.get("dry_run").map(String::as_str), Some("true"));
    }

    #[test]
    fn empty_input_produces_empty_map() {
        assert!(parse_workflow_dispatch_inputs("   \n# only comment\n").is_empty());
    }
}
