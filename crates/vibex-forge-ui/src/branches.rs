//! Wide-canvas local Git Branches & All-Branches Commit Topology workspace for
//! the NSH Repo Hub.
//!
//! Works for both remote-connected repositories and local-only Git repositories
//! (without requiring `gh` / `glab` / `tea` authentication).

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{GitBranchSummary, GitChangeKind, GitCommitSummary};
use vibex_ui::{CommitRefBadgeKind, project_commit_ref_badges};

use crate::{
    bridge::{ForgeHubBridge, ForgeHubCommand, ForgeHubSnapshot},
    controls::{
        danger_btn, empty_state, format_relative_time, ghost_btn, icon_btn, muted_chip,
        primary_btn, secondary_btn, spinning_icon_btn, toggle_switch,
    },
    icons,
    theme::{ForgeTheme, with_alpha},
};

const MAX_WIDE_GRAPH_LANES: usize = 10;

/// Local reactive UI state for the Repo Hub `Branches` tab.
#[derive(Clone, Copy)]
pub struct BranchesSignals {
    pub branch_search: Signal<String>,
    pub commit_search: Signal<String>,
    pub create_open: Signal<bool>,
    pub new_branch_name: Signal<String>,
    pub new_branch_base: Signal<Option<String>>,
    pub new_branch_checkout: Signal<bool>,
    pub rename_target: Signal<Option<String>>,
    pub rename_draft: Signal<String>,
    pub delete_target: Signal<Option<String>>,
}

impl BranchesSignals {
    pub fn new() -> Self {
        Self {
            branch_search: signal(String::new()),
            commit_search: signal(String::new()),
            create_open: signal(false),
            new_branch_name: signal(String::new()),
            new_branch_base: signal(None),
            new_branch_checkout: signal(true),
            rename_target: signal(None),
            rename_draft: signal(String::new()),
            delete_target: signal(None),
        }
    }

    pub fn reset_for_workspace(&self) {
        self.branch_search.set(String::new());
        self.commit_search.set(String::new());
        self.create_open.set(false);
        self.new_branch_name.set(String::new());
        self.new_branch_base.set(None);
        self.new_branch_checkout.set(true);
        self.rename_target.set(None);
        self.rename_draft.set(String::new());
        self.delete_target.set(None);
    }
}

impl Default for BranchesSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
struct CommitLaneRow {
    lane: usize,
    active_lanes: Vec<usize>,
}

fn compute_commit_lanes(commits: &[GitCommitSummary]) -> (Vec<CommitLaneRow>, usize) {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    let mut max_lanes = 1usize;

    for commit in commits {
        let lane = if let Some(idx) = lanes
            .iter()
            .position(|slot| slot.as_deref() == Some(commit.hash.as_str()))
        {
            idx
        } else if let Some(empty_idx) = lanes.iter().position(Option::is_none) {
            lanes[empty_idx] = Some(commit.hash.clone());
            empty_idx
        } else if lanes.len() < MAX_WIDE_GRAPH_LANES {
            lanes.push(Some(commit.hash.clone()));
            lanes.len() - 1
        } else {
            MAX_WIDE_GRAPH_LANES - 1
        };

        // Collapse any duplicate lanes waiting for this same commit (merge convergence).
        for (idx, slot) in lanes.iter_mut().enumerate() {
            if idx != lane && slot.as_deref() == Some(commit.hash.as_str()) {
                *slot = None;
            }
        }

        let active_lanes: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| slot.is_some().then_some(idx))
            .collect();
        max_lanes = max_lanes
            .max(lane + 1)
            .max(active_lanes.iter().copied().max().map_or(1, |m| m + 1));

        rows.push(CommitLaneRow { lane, active_lanes });

        // Advance lane to first parent, allocate lanes for additional merge parents.
        if let Some(first_parent) = commit.parents.first() {
            if let Some(slot) = lanes.get_mut(lane) {
                *slot = Some(first_parent.clone());
            }
            for parent in commit.parents.iter().skip(1) {
                if lanes
                    .iter()
                    .any(|slot| slot.as_deref() == Some(parent.as_str()))
                {
                    continue;
                }
                if let Some(empty_idx) = lanes.iter().position(Option::is_none) {
                    lanes[empty_idx] = Some(parent.clone());
                } else if lanes.len() < MAX_WIDE_GRAPH_LANES {
                    lanes.push(Some(parent.clone()));
                }
            }
        } else if let Some(slot) = lanes.get_mut(lane) {
            *slot = None;
        }
    }

    (rows, max_lanes.clamp(1, MAX_WIDE_GRAPH_LANES))
}

fn branch_is_remote(name: &str, remote_names: &BTreeSet<&str>) -> bool {
    remote_names
        .iter()
        .any(|remote| name == *remote || name.starts_with(&format!("{remote}/")))
}

fn suggested_local_name_from_remote(remote_branch: &str, remote_names: &BTreeSet<&str>) -> String {
    for remote in remote_names {
        if let Some(rest) = remote_branch.strip_prefix(&format!("{remote}/"))
            && !rest.is_empty()
        {
            return rest.to_string();
        }
    }
    remote_branch.to_string()
}

/// Renders the full-width local Git Branches & Commit Topology workspace.
pub fn render_branches_workspace(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: BranchesSignals,
) -> AnyElement {
    let locale = snap.locale;
    if !snap.is_git_repo {
        return empty_state(
            icons::git_branch(),
            locale.tr("Not a Git Repository", "非 Git 仓库目录", "非 Git 倉庫目錄"),
            locale.tr(
                "Initialize Git in this workspace or select a Git repository from the top switcher to manage branches and view commit history.",
                "请在当前工作区初始化 Git，或在顶部仓库切换器中选择一个 Git 仓库以管理分支与查看提交历史。",
                "請在目前工作區初始化 Git，或在頂部倉庫切換器中選擇一個 Git 倉庫以管理分支與檢視提交歷史。",
            ),
            theme,
        )
        .into_element();
    }

    let left_pane = render_branches_sidebar(snap, theme, bridge.clone(), signals);
    let right_pane = render_commit_topology_pane(snap, theme, bridge, signals);

    view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_row()
        .child(
            view()
                .w(px(308.0))
                .flex_shrink_0()
                .h_full()
                .min_h(px(0.0))
                .border_r(px(1.0))
                .border_color(theme.border_subtle)
                .bg(theme.sidebar_bg)
                .child(left_pane),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .min_h(px(0.0))
                .bg(theme.canvas_bg)
                .child(right_pane),
        )
        .into_element()
}

fn render_branches_sidebar(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: BranchesSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let remote_names: BTreeSet<&str> = snap.git_remotes.iter().map(|r| r.name.as_str()).collect();
    let search_q = signals.branch_search.get();
    let needle = search_q.trim().to_ascii_lowercase();
    let create_open = signals.create_open.get();
    let rename_target = signals.rename_target.get();
    let delete_target = signals.delete_target.get();
    let busy = snap.git_mutating;

    let mut local_branches: Vec<&GitBranchSummary> = Vec::new();
    let mut remote_branches: Vec<&GitBranchSummary> = Vec::new();
    for br in &snap.git_branches {
        if !needle.is_empty() && !br.name.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        if branch_is_remote(&br.name, &remote_names) {
            remote_branches.push(br);
        } else {
            local_branches.push(br);
        }
    }
    local_branches.sort_by(|a, b| {
        b.current.cmp(&a.current).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    remote_branches.sort_by_key(|a| a.name.to_ascii_lowercase());

    let b_fetch = bridge.clone();
    let mut header_actions = view().flex_row().items_center().gap(px(4.0));
    if !snap.git_remotes.is_empty() {
        header_actions = header_actions.child(spinning_icon_btn(
            icons::download(),
            26.0,
            13.0,
            theme.fg_secondary,
            snap.git_mutating,
            busy,
            theme,
            move || b_fetch.send(ForgeHubCommand::FetchGitRemotes),
        ));
    }
    header_actions = header_actions.child(secondary_btn(
        locale.tr("New Branch", "新建分支", "新建分支"),
        Some(icons::plus()),
        busy,
        theme,
        move || {
            let next = !signals.create_open.get_untracked();
            signals.create_open.set(next);
            if next {
                signals.new_branch_base.set(None);
                signals.new_branch_name.set(String::new());
            }
        },
    ));

    let mut container = view()
        .size_full()
        .flex_col()
        .child(
            view()
                .w_full()
                .px(px(12.0))
                .pt(px(12.0))
                .pb(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Branches", "本地分支", "本機分支"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(header_actions),
        )
        .child(
            view().w_full().px(px(12.0)).pb(px(8.0)).child(
                view()
                    .w_full()
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.input_bg)
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::search())
                            .size(px(13.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            input()
                                .w_full()
                                .value(search_q.clone())
                                .placeholder(locale.tr("Filter branches", "搜索分支", "搜尋分支"))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| signals.branch_search.set(v.to_string())),
                        ),
                    )
                    .child(if !search_q.is_empty() {
                        icon_btn(
                            icons::x_mark(),
                            18.0,
                            11.0,
                            theme.fg_muted,
                            None,
                            false,
                            theme,
                            move || signals.branch_search.set(String::new()),
                        )
                        .into_element()
                    } else {
                        view().into_element()
                    }),
            ),
        );

    if create_open {
        let base_val = signals.new_branch_base.get();
        let checkout_val = signals.new_branch_checkout.get();
        let b_create = bridge.clone();
        let create_btn_slot = dynamic(move || {
            let can_submit = !signals.new_branch_name.get().trim().is_empty() && !busy;
            let b_create = b_create.clone();
            primary_btn(
                locale.tr("Create Branch", "创建分支", "建立分支"),
                None,
                !can_submit,
                theme,
                move || {
                    let name = signals.new_branch_name.get_untracked().trim().to_string();
                    if name.is_empty() {
                        return;
                    }
                    let base_ref = signals.new_branch_base.get_untracked();
                    let checkout = signals.new_branch_checkout.get_untracked();
                    signals.create_open.set(false);
                    signals.new_branch_name.set(String::new());
                    signals.new_branch_base.set(None);
                    b_create.send(ForgeHubCommand::CreateGitBranch {
                        name,
                        base_ref,
                        checkout,
                    });
                },
            )
            .into_element()
        });
        let mut form = view()
            .mx(px(12.0))
            .mb(px(8.0))
            .p(px(10.0))
            .rounded(px(9.0))
            .bg(theme.surface_card)
            .border(px(1.0))
            .border_color(theme.border)
            .flex_col()
            .gap(px(8.0))
            .child(
                view()
                    .w_full()
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.input_bg)
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
                    .flex_row()
                    .items_center()
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            input()
                                .w_full()
                                .value(move || signals.new_branch_name.get())
                                .placeholder(locale.tr(
                                    "feature/branch-name",
                                    "输入新分支名，如 feat/foo",
                                    "輸入新分支名，如 feat/foo",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| {
                                    signals.new_branch_name.set(v.to_string());
                                }),
                        ),
                    ),
            );
        if let Some(base) = base_val {
            form = form.child(
                text(locale.tr_fmt(
                    "From: {base}",
                    "基于分支：{base}",
                    "基於分支：{base}",
                    &[("base", base)],
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
            );
        }
        form = form
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr(
                            "Switch after creating",
                            "创建后立即切换",
                            "建立後立即切換",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                    )
                    .child(toggle_switch(checkout_val, theme, move || {
                        signals
                            .new_branch_checkout
                            .set(!signals.new_branch_checkout.get_untracked());
                    })),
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
                        move || signals.create_open.set(false),
                    ))
                    .child(create_btn_slot),
            );
        container = container.child(form);
    }

    // All Branches global topology selector
    let all_active = snap.git_history_all_branches;
    let b_all = bridge.clone();
    container = container.child(
        view().w_full().px(px(8.0)).pb(px(6.0)).child(
            button()
                .on_press(move || {
                    b_all.send(ForgeHubCommand::SelectGitHistoryScope {
                        all_branches: true,
                        ref_name: None,
                    });
                })
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .bg(if all_active {
                    theme.surface_active
                } else {
                    rgba(0x00000000).into()
                })
                .hover(move |s| {
                    s.bg(if all_active {
                        theme.surface_active
                    } else {
                        theme.surface_hover
                    })
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            svg(icons::layers())
                                .size(px(13.5))
                                .text_color(if all_active {
                                    theme.primary
                                } else {
                                    theme.fg_muted
                                }),
                        )
                        .child(
                            text(locale.tr("All Branches", "全部分支总览", "全部分支總覽"))
                                .text_size(px(12.5))
                                .font_weight(if all_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(theme.fg),
                        ),
                )
                .child(muted_chip(snap.git_branches.len().to_string(), theme)),
        ),
    );

    // Scrollable Local + Remote branch lists
    let mut list_col = view()
        .w_full()
        .px(px(8.0))
        .pb(px(16.0))
        .flex_col()
        .gap(px(2.0));

    list_col = list_col.child(
        view().px(px(8.0)).pt(px(6.0)).pb(px(4.0)).child(
            text(locale.tr_fmt(
                "LOCAL ({n})",
                "本地分支 ({n})",
                "本機分支 ({n})",
                &[("n", local_branches.len().to_string())],
            ))
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        ),
    );

    for br in &local_branches {
        let is_selected = !snap.git_history_all_branches
            && snap.git_history_branch_filter.as_deref() == Some(br.name.as_str());
        let is_renaming = rename_target.as_deref() == Some(br.name.as_str());
        let is_deleting = delete_target.as_deref() == Some(br.name.as_str());
        let br_name = br.name.clone();
        let br_name_sel = br.name.clone();
        let br_name_chk = br.name.clone();
        let br_name_ren = br.name.clone();
        let br_name_del = br.name.clone();
        let b_sel = bridge.clone();
        let b_chk = bridge.clone();

        let incoming = if br.upstream.is_some() || br.current {
            br.behind
        } else {
            br.current_ahead
        };
        let outgoing = if br.upstream.is_some() || br.current {
            br.ahead
        } else {
            br.current_behind
        };

        let mut row_top =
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
                        .flex_1()
                        .min_w(px(0.0))
                        .child(view().size(px(6.5)).rounded_full().flex_shrink_0().bg(
                            if br.current {
                                theme.primary
                            } else {
                                theme.border_strong
                            },
                        ))
                        .child(
                            text(br_name)
                                .text_size(px(12.5))
                                .font_weight(if br.current || is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                );

        let mut right_meta = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0();
        if incoming > 0 {
            right_meta = right_meta.child(
                text(format!("↓{incoming}"))
                    .text_size(px(10.5))
                    .text_color(theme.info),
            );
        }
        if outgoing > 0 {
            right_meta = right_meta.child(
                text(format!("↑{outgoing}"))
                    .text_size(px(10.5))
                    .text_color(theme.success),
            );
        }
        if br.current {
            right_meta = right_meta.child(
                view()
                    .px(px(5.0))
                    .h(px(17.0))
                    .rounded(px(4.0))
                    .bg(with_alpha(
                        theme.primary,
                        if theme.dark { 0.22 } else { 0.14 },
                    ))
                    .items_center()
                    .justify_center()
                    .child(
                        text("HEAD")
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.primary),
                    ),
            );
        } else if !br.detached {
            right_meta = right_meta
                .child(ghost_btn(
                    locale.tr("Switch", "切换", "切換"),
                    None,
                    false,
                    busy,
                    theme,
                    move || b_chk.send(ForgeHubCommand::CheckoutGitBranch(br_name_chk.clone())),
                ))
                .child(icon_btn(
                    icons::edit(),
                    22.0,
                    11.5,
                    theme.fg_muted,
                    None,
                    busy,
                    theme,
                    move || {
                        signals.delete_target.set(None);
                        signals.rename_draft.set(br_name_ren.clone());
                        signals.rename_target.set(Some(br_name_ren.clone()));
                    },
                ))
                .child(icon_btn(
                    icons::trash(),
                    22.0,
                    11.5,
                    theme.fg_muted,
                    None,
                    busy,
                    theme,
                    move || {
                        signals.rename_target.set(None);
                        signals.delete_target.set(Some(br_name_del.clone()));
                    },
                ));
        }
        row_top = row_top.child(right_meta);

        let mut item_box = view()
            .w_full()
            .flex_col()
            .gap(px(4.0))
            .rounded(px(8.0))
            .bg(if is_selected {
                theme.surface_active
            } else {
                rgba(0x00000000).into()
            })
            .child(
                button()
                    .on_press(move || {
                        b_sel.send(ForgeHubCommand::SelectGitHistoryScope {
                            all_branches: false,
                            ref_name: Some(br_name_sel.clone()),
                        });
                    })
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .hover(move |s| {
                        s.bg(if is_selected {
                            theme.surface_active
                        } else {
                            theme.surface_hover
                        })
                    })
                    .child(row_top),
            );

        if is_renaming {
            let old_name = br.name.clone();
            let b_do_rename = bridge.clone();
            let rename_btn_slot = dynamic(move || {
                let draft_val = signals.rename_draft.get();
                let can_rename =
                    !draft_val.trim().is_empty() && draft_val.trim() != old_name && !busy;
                let old_name = old_name.clone();
                let b_do_rename = b_do_rename.clone();
                primary_btn(
                    locale.tr("Rename", "重命名", "重新命名"),
                    None,
                    !can_rename,
                    theme,
                    move || {
                        let new_name = signals.rename_draft.get_untracked().trim().to_string();
                        signals.rename_target.set(None);
                        if !new_name.is_empty() && new_name != old_name {
                            b_do_rename.send(ForgeHubCommand::RenameGitBranch {
                                old_name: old_name.clone(),
                                new_name,
                            });
                        }
                    },
                )
                .into_element()
            });
            item_box = item_box.child(
                view()
                    .mx(px(8.0))
                    .mb(px(6.0))
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_card)
                    .border(px(1.0))
                    .border_color(theme.border)
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .h(px(28.0))
                            .px(px(7.0))
                            .rounded(px(6.0))
                            .bg(theme.input_bg)
                            .border(px(1.0))
                            .border_color(theme.border_subtle)
                            .flex_row()
                            .items_center()
                            .child(
                                view().flex_1().min_w(px(0.0)).child(
                                    input()
                                        .w_full()
                                        .value(move || signals.rename_draft.get())
                                        .caret_color(theme.fg)
                                        .text_size(px(12.0))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| {
                                            signals.rename_draft.set(v.to_string());
                                        }),
                                ),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .justify_end()
                            .gap(px(6.0))
                            .child(ghost_btn(
                                locale.tr("Cancel", "取消", "取消"),
                                None,
                                false,
                                false,
                                theme,
                                move || signals.rename_target.set(None),
                            ))
                            .child(rename_btn_slot),
                    ),
            );
        }

        if is_deleting {
            let target_safe = br.name.clone();
            let target_force = br.name.clone();
            let b_del_safe = bridge.clone();
            let b_del_force = bridge.clone();
            item_box = item_box.child(
                view()
                    .mx(px(8.0))
                    .mb(px(6.0))
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_card)
                    .border(px(1.0))
                    .border_color(with_alpha(
                        theme.danger,
                        if theme.dark { 0.45 } else { 0.35 },
                    ))
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr_fmt(
                            "Delete branch \"{name}\"?",
                            "确认删除分支「{name}」？",
                            "確認刪除分支「{name}」？",
                            &[("name", br.name.clone())],
                        ))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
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
                                move || signals.delete_target.set(None),
                            ))
                            .child(secondary_btn(
                                locale.tr("Force Delete", "强制删除", "強制刪除"),
                                None,
                                busy,
                                theme,
                                move || {
                                    signals.delete_target.set(None);
                                    b_del_force.send(ForgeHubCommand::DeleteGitBranch {
                                        name: target_force.clone(),
                                        force: true,
                                    });
                                },
                            ))
                            .child(danger_btn(
                                locale.tr("Delete", "删除", "刪除"),
                                busy,
                                theme,
                                move || {
                                    signals.delete_target.set(None);
                                    b_del_safe.send(ForgeHubCommand::DeleteGitBranch {
                                        name: target_safe.clone(),
                                        force: false,
                                    });
                                },
                            )),
                    ),
            );
        }

        list_col = list_col.child(item_box);
    }

    if !remote_branches.is_empty() {
        list_col = list_col.child(
            view().px(px(8.0)).pt(px(12.0)).pb(px(4.0)).child(
                text(locale.tr_fmt(
                    "REMOTES ({n})",
                    "远程分支 ({n})",
                    "遠端分支 ({n})",
                    &[("n", remote_branches.len().to_string())],
                ))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
            ),
        );

        for br in &remote_branches {
            let is_selected = !snap.git_history_all_branches
                && snap.git_history_branch_filter.as_deref() == Some(br.name.as_str());
            let br_name_sel = br.name.clone();
            let br_name_base = br.name.clone();
            let suggested_local = suggested_local_name_from_remote(&br.name, &remote_names);
            let b_sel = bridge.clone();

            list_col = list_col.child(
                button()
                    .on_press(move || {
                        b_sel.send(ForgeHubCommand::SelectGitHistoryScope {
                            all_branches: false,
                            ref_name: Some(br_name_sel.clone()),
                        });
                    })
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.5))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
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
                    .child(
                        text(br.name.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    )
                    .child(ghost_btn(
                        locale.tr("Checkout", "检出", "檢出"),
                        None,
                        false,
                        busy,
                        theme,
                        move || {
                            signals.new_branch_base.set(Some(br_name_base.clone()));
                            signals.new_branch_name.set(suggested_local.clone());
                            signals.new_branch_checkout.set(true);
                            signals.create_open.set(true);
                        },
                    )),
            );
        }
    }

    container.child(scroll().flex_1().min_h(px(0.0)).w_full().child(list_col))
}

fn render_commit_topology_pane(
    snap: &ForgeHubSnapshot,
    theme: ForgeTheme,
    bridge: Arc<ForgeHubBridge>,
    signals: BranchesSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let has_snap_search = !snap.git_history_search.trim().is_empty();
    let b_submit = bridge.clone();
    let b_clear = bridge.clone();
    let b_refresh = bridge.clone();
    let b_all = bridge.clone();
    let b_more = bridge.clone();

    let scope_heading = if snap.git_history_all_branches {
        locale
            .tr("All Branches", "全部分支提交拓扑", "全部分支提交拓撲")
            .to_string()
    } else {
        snap.git_history_branch_filter
            .clone()
            .unwrap_or_else(|| "HEAD".to_string())
    };

    let mut toolbar_left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .child(
            svg(icons::git_commit())
                .size(px(14.5))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        )
        .child(
            text(scope_heading)
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if !snap.git_history_all_branches {
        toolbar_left = toolbar_left.child(ghost_btn(
            locale.tr("Show All Branches", "查看全部分支", "檢視全部分支"),
            Some(icons::layers()),
            false,
            false,
            theme,
            move || {
                b_all.send(ForgeHubCommand::SelectGitHistoryScope {
                    all_branches: true,
                    ref_name: None,
                });
            },
        ));
    }

    let clear_search_slot = dynamic(move || {
        let has_search = !signals.commit_search.get().trim().is_empty() || has_snap_search;
        if has_search {
            let b_clear = b_clear.clone();
            icon_btn(
                icons::x_mark(),
                18.0,
                11.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || {
                    signals.commit_search.set(String::new());
                    b_clear.send(ForgeHubCommand::SearchGitHistory(String::new()));
                },
            )
            .into_element()
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let search_box = view()
        .w(px(240.0))
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(theme.input_bg)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            svg(icons::search())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                input()
                    .w_full()
                    .value(move || signals.commit_search.get())
                    .placeholder(locale.tr(
                        "Search commits or hash",
                        "搜索提交信息或哈希",
                        "搜尋提交訊息或雜湊",
                    ))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.fg)
                    .text_size(px(12.0))
                    .text_color(theme.fg)
                    .on_change(move |v: &str| signals.commit_search.set(v.to_string()))
                    .on_submit(move |v: &str| {
                        b_submit.send(ForgeHubCommand::SearchGitHistory(v.to_string()));
                    }),
            ),
        )
        .child(clear_search_slot);

    let toolbar = view()
        .w_full()
        .h(px(46.0))
        .flex_shrink_0()
        .px(px(16.0))
        .border_b(px(1.0))
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(toolbar_left)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(search_box)
                .child(spinning_icon_btn(
                    icons::refresh(),
                    28.0,
                    13.5,
                    theme.fg_secondary,
                    snap.git_loading,
                    snap.git_loading,
                    theme,
                    move || b_refresh.send(ForgeHubCommand::RefreshLocalGit),
                )),
        );

    let lane_palette = [
        theme.primary,
        theme.info,
        theme.success,
        theme.warning,
        theme.merged,
        theme.danger,
    ];

    let list_body: AnyElement = if snap.git_history.is_empty() {
        if snap.git_loading {
            view()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .child(
                    text(locale.tr(
                        "Loading commit history",
                        "正在加载提交历史",
                        "正在載入提交歷史",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                )
                .into_element()
        } else {
            empty_state(
                icons::git_commit(),
                locale.tr("No Commits Found", "未找到提交记录", "找不到提交紀錄"),
                locale.tr(
                    "Try clearing the search query or switching to All Branches.",
                    "尝试清空搜索词或切换到全部分支查看。",
                    "嘗試清空搜尋詞或切換至全部分支檢視。",
                ),
                theme,
            )
            .into_element()
        }
    } else {
        let (lane_rows, lane_count) = compute_commit_lanes(&snap.git_history);
        let mut rows_col = view().w_full().flex_col().py(px(6.0));
        for (commit, lane_row) in snap.git_history.iter().zip(lane_rows.iter()) {
            let selected = snap.selected_commit_hash.as_deref() == Some(commit.hash.as_str());
            let hash_sel = commit.hash.clone();
            let b_sel = bridge.clone();
            let (badges, overflow) =
                project_commit_ref_badges(&commit.ref_decorations, &commit.refs, 4);

            // Compact multi-lane commit graph rail
            let mut graph_rail = view()
                .h(px(34.0))
                .w(px((lane_count as f32 * 12.0).max(16.0)))
                .flex_shrink_0()
                .flex_row()
                .items_center();
            for lane_idx in 0..lane_count {
                let color = lane_palette[lane_idx % lane_palette.len()];
                let is_node = lane_idx == lane_row.lane;
                let is_active = lane_row.active_lanes.contains(&lane_idx);
                let mut cell = view()
                    .w(px(12.0))
                    .h_full()
                    .relative()
                    .items_center()
                    .justify_center();
                if is_active || is_node {
                    cell = cell.child(
                        view()
                            .absolute()
                            .top(px(0.0))
                            .bottom(px(0.0))
                            .w(px(1.5))
                            .bg(with_alpha(color, if is_node { 0.85 } else { 0.50 })),
                    );
                }
                if is_node {
                    cell = cell.child(
                        view()
                            .size(px(if selected { 8.0 } else { 7.0 }))
                            .rounded_full()
                            .bg(color)
                            .border(px(1.5))
                            .border_color(theme.canvas_bg),
                    );
                }
                graph_rail = graph_rail.child(cell);
            }

            let mut subject_row = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(6.0));

            for badge in badges {
                let (bg, border, fg) = match badge.kind {
                    CommitRefBadgeKind::Head => (
                        with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 }),
                        with_alpha(theme.primary, if theme.dark { 0.48 } else { 0.36 }),
                        theme.primary,
                    ),
                    CommitRefBadgeKind::LocalBranch => (
                        with_alpha(theme.success, if theme.dark { 0.18 } else { 0.12 }),
                        with_alpha(theme.success, if theme.dark { 0.42 } else { 0.30 }),
                        theme.success,
                    ),
                    CommitRefBadgeKind::RemoteBranch => (
                        with_alpha(theme.info, if theme.dark { 0.16 } else { 0.11 }),
                        with_alpha(theme.info, if theme.dark { 0.40 } else { 0.28 }),
                        theme.info,
                    ),
                    CommitRefBadgeKind::Tag => (
                        with_alpha(theme.warning, if theme.dark { 0.18 } else { 0.12 }),
                        with_alpha(theme.warning, if theme.dark { 0.42 } else { 0.30 }),
                        theme.warning,
                    ),
                };
                let prefix = match badge.kind {
                    CommitRefBadgeKind::Head => "HEAD ",
                    CommitRefBadgeKind::Tag => "tag: ",
                    _ => "",
                };
                let label_text = if !badge.folded_remotes.is_empty() {
                    format!(
                        "{prefix}{} · {}",
                        badge.label,
                        badge.folded_remotes.join(",")
                    )
                } else {
                    format!("{prefix}{}", badge.label)
                };
                subject_row = subject_row.child(
                    view()
                        .h(px(20.0))
                        .px(px(6.5))
                        .max_w(px(180.0))
                        .rounded(px(5.0))
                        .flex_shrink_0()
                        .bg(bg)
                        .border(px(1.0))
                        .border_color(border)
                        .items_center()
                        .justify_center()
                        .child(
                            text(label_text)
                                .text_size(px(11.0))
                                .font_weight(if badge.is_head {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(fg)
                                .truncate(),
                        ),
                );
            }
            if overflow > 0 {
                subject_row = subject_row.child(muted_chip(format!("+{overflow}"), theme));
            }
            subject_row = subject_row.child(
                text(commit.subject.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(theme.fg)
                    .truncate(),
            );

            let rel_time = commit
                .authored_at_ms
                .map(|ts| format_relative_time(ts, snap.now_ms, locale))
                .unwrap_or_default();

            rows_col = rows_col.child(
                button()
                    .on_press(move || {
                        b_sel.send(ForgeHubCommand::SelectGitCommit(hash_sel.clone()))
                    })
                    .w_full()
                    .h(px(34.0))
                    .px(px(14.0))
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .bg(if selected {
                        theme.surface_active
                    } else {
                        rgba(0x00000000).into()
                    })
                    .hover(move |s| {
                        s.bg(if selected {
                            theme.surface_active
                        } else {
                            theme.surface_hover
                        })
                    })
                    .child(graph_rail)
                    .child(subject_row)
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .flex_shrink_0()
                            .child(
                                text(commit.author_name.clone())
                                    .max_w(px(130.0))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            )
                            .child(
                                text(rel_time)
                                    .w(px(58.0))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            )
                            .child(
                                text(commit.short_hash.clone())
                                    .w(px(62.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary),
                            ),
                    ),
            );
        }

        if snap.git_history_has_more {
            rows_col = rows_col.child(
                view()
                    .w_full()
                    .py(px(10.0))
                    .items_center()
                    .justify_center()
                    .child(secondary_btn(
                        if snap.loading_more {
                            locale.tr("Loading", "加载中", "載入中")
                        } else {
                            locale.tr("Load More Commits", "加载更多提交", "載入更多提交")
                        },
                        None,
                        snap.loading_more,
                        theme,
                        move || b_more.send(ForgeHubCommand::LoadMoreGitHistory),
                    )),
            );
        }

        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(rows_col)
            .into_element()
    };

    let mut right_col = view().size_full().flex_col().child(toolbar).child(
        view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex_col()
            .child(list_body),
    );

    if let Some(detail) = snap.selected_commit_detail.as_ref() {
        let sha_copy = detail.summary.hash.clone();
        let b_copy = bridge;
        let toast_copied = locale
            .tr("Commit SHA copied", "已复制提交哈希", "已複製提交雜湊")
            .to_string();

        let mut files_col = view().w_full().flex_col().gap(px(2.0));
        for file in &detail.files {
            let (kind_tag, kind_color) = match file.kind {
                GitChangeKind::Added => ("A", theme.success),
                GitChangeKind::Deleted => ("D", theme.danger),
                GitChangeKind::Renamed => ("R", theme.info),
                GitChangeKind::Copied => ("C", theme.info),
                GitChangeKind::Modified => ("M", theme.warning),
                _ => ("?", theme.fg_muted),
            };
            files_col = files_col.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(3.5))
                    .rounded(px(5.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                text(kind_tag)
                                    .w(px(14.0))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(kind_color),
                            )
                            .child(
                                text(file.path.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg)
                                    .truncate(),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(
                                text(format!("+{}", file.additions))
                                    .text_size(px(11.0))
                                    .text_color(theme.success),
                            )
                            .child(
                                text(format!("-{}", file.deletions))
                                    .text_size(px(11.0))
                                    .text_color(theme.danger),
                            ),
                    ),
            );
        }

        let mut detail_body = view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0));
        if let Some(body) = detail.body.as_deref().filter(|b| !b.trim().is_empty()) {
            detail_body = detail_body.child(
                text(body.trim().to_string())
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(theme.fg_secondary),
            );
        }
        detail_body = detail_body.child(files_col);

        right_col = right_col.child(
            view()
                .w_full()
                .h(px(220.0))
                .flex_shrink_0()
                .border_t(px(1.0))
                .border_color(theme.border)
                .bg(theme.sidebar_bg)
                .flex_col()
                .child(
                    view()
                        .w_full()
                        .px(px(16.0))
                        .py(px(8.0))
                        .border_b(px(1.0))
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(detail.summary.subject.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(format!(
                                        "{} <{}> · {} · {} files",
                                        detail.summary.author_name,
                                        detail.summary.author_email,
                                        detail.summary.short_hash,
                                        detail.files.len()
                                    ))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                                ),
                        )
                        .child(ghost_btn(
                            locale.tr("Copy SHA", "复制哈希", "複製雜湊"),
                            Some(icons::copy()),
                            false,
                            false,
                            theme,
                            move || {
                                b_copy.send(ForgeHubCommand::CopyText {
                                    text: sha_copy.clone(),
                                    toast: toast_copied.clone(),
                                });
                            },
                        )),
                )
                .child(scroll().flex_1().min_h(px(0.0)).w_full().child(detail_body)),
        );
    } else if snap.commit_detail_loading {
        right_col = right_col.child(
            view()
                .w_full()
                .h(px(120.0))
                .flex_shrink_0()
                .border_t(px(1.0))
                .border_color(theme.border)
                .bg(theme.sidebar_bg)
                .items_center()
                .justify_center()
                .child(
                    text(locale.tr(
                        "Loading commit details",
                        "正在加载提交详情",
                        "正在載入提交詳情",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    right_col
}
