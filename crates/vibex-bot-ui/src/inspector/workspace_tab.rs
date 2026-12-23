//! Classic `Computer` (`电脑`) tab rendered with warm `card_box` containers
//! (`Active Work`, `Managed Project Sessions`, `Live Device Stage`, `Host
//! Environment`, `Project Access`, `Vibex Bot SayGo`, `Remote Devices & Grants`,
//! `Hand Over Workspace`, and `Workspace Files`).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotManagedSessionOrigin, BotManagedSessionState, BotRemoteDelegationKind,
    BotRemoteDelegationStatus, BotRemoteGrantKind, BotStatusSnapshot,
    REMOTE_CAPABILITY_BOT_EVENTS_V1, REMOTE_CAPABILITY_PEER_FEDERATION_V1, WorkspaceMode,
};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    controls::{badge_pill, format_bytes, icon_btn, pill_button, section_header, toggle_switch},
    icons,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorSignals,
    host_cards::{
        render_bot_device_stage_card, render_bot_host_environment_card,
        render_bot_live_copilot_card,
    },
    primitives::{card_box, expand_list_toggle_btn, inspector_group_eyebrow, shorten_display_path},
};

pub(crate) fn render_bot_computer_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;

    let home_dir = snap
        .direct_memory
        .as_ref()
        .map(|m| m.home_dir.clone())
        .unwrap_or_default();
    let host_env_card =
        render_bot_host_environment_card(snap, status, home_dir, theme, bridge.clone(), sig);

    // Authorized real user projects (authorized first, collapsible overflow)
    let authorized_count = snap
        .projects
        .iter()
        .filter(|p| bot.allowed_project_ids.contains(&p.id))
        .count();
    let total_projects = snap.projects.len();
    let projects_expanded = sig.projects_expanded.get();
    let mut sorted_projects: Vec<_> = snap.projects.iter().collect();
    sorted_projects.sort_by_key(|p| {
        (
            !bot.allowed_project_ids.contains(&p.id),
            p.name.to_lowercase(),
        )
    });
    let visible_projects_limit = if projects_expanded {
        sorted_projects.len()
    } else {
        (authorized_count + 2).max(3).min(sorted_projects.len())
    };
    let hidden_projects_count = sorted_projects.len().saturating_sub(visible_projects_limit);

    let proj_count_label = if total_projects == 0 {
        "0".to_string()
    } else {
        locale.tr_fmt(
            "{a}/{t} allowed",
            "已授权 {a}/{t}",
            "已授權 {a}/{t}",
            &[
                ("a", authorized_count.to_string()),
                ("t", total_projects.to_string()),
            ],
        )
    };
    let mut proj_card = card_box(theme).child(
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
                    .child(
                        svg(icons::folder())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Project Access", "可访问的项目", "可存取的專案"),
                        theme,
                    )),
            )
            .child(badge_pill(
                proj_count_label,
                if authorized_count > 0 {
                    with_alpha(theme.success, 0.13)
                } else {
                    theme.surface_subtle
                },
                if authorized_count > 0 {
                    theme.success
                } else {
                    theme.fg_muted
                },
            )),
    );

    if sorted_projects.is_empty() {
        proj_card = proj_card.child(
            text(locale.tr(
                "No repositories added yet.",
                "尚未添加任何代码仓库。",
                "尚未新增任何程式碼儲存庫。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    } else {
        for proj in sorted_projects.iter().take(visible_projects_limit) {
            let granted = bot.allowed_project_ids.contains(&proj.id);
            let b_p = bridge.clone();
            let bid = bot.id.clone();
            let pid = proj.id.clone();
            proj_card = proj_card.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(if granted {
                        theme.surface_subtle
                    } else {
                        Hsla::transparent_black()
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(1.5))
                            .child(
                                text(proj.name.clone())
                                    .text_size(px(12.5))
                                    .font_weight(if granted {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(shorten_display_path(&proj.root_path))
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(toggle_switch(granted, theme.primary, theme, move || {
                        b_p.send(BotSpaceCommand::ToggleProjectAccess {
                            bot_id: bid.clone(),
                            project_id: pid.clone(),
                            grant: !granted,
                        })
                    })),
            );
        }
        if hidden_projects_count > 0
            || projects_expanded && total_projects > (authorized_count + 2).max(3)
        {
            let toggle_label = if projects_expanded {
                locale
                    .tr("Show fewer projects", "收起未授权项目", "收合未授權專案")
                    .to_string()
            } else {
                locale.tr_fmt(
                    "Manage {count} more projects",
                    "管理其余 {count} 个项目",
                    "管理其餘 {count} 個專案",
                    &[("count", hidden_projects_count.to_string())],
                )
            };
            proj_card = proj_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                sig.projects_expanded.set(!sig.projects_expanded.get())
            }));
        }
    }

    // Collapsible Home Workspace files browser
    let cur_dir = snap.workspace_dir.clone();
    let parent_dir = std::path::Path::new(&cur_dir)
        .parent()
        .map(|p| p.to_string_lossy().to_string());
    let home_root = snap
        .direct_memory
        .as_ref()
        .map(|m| m.home_dir.clone())
        .unwrap_or_default();
    let can_go_up = !cur_dir.is_empty()
        && cur_dir != home_root
        && parent_dir
            .as_deref()
            .is_some_and(|p| p.starts_with(&home_root));

    let b_up = bridge.clone();
    let bid_up = bot.id.clone();
    let files_expanded = sig.files_expanded.get();
    let file_count = snap.workspace_files.len();

    let mut files_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                button()
                    .on_press(move || sig.files_expanded.set(!sig.files_expanded.get()))
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .child(
                        svg(icons::file_text())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Home Workspace", "工作区文件", "工作區檔案"),
                        theme,
                    ))
                    .child(badge_pill(
                        file_count.to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(when(
                        move || files_expanded && can_go_up,
                        move || {
                            let b = b_up.clone();
                            let bid = bid_up.clone();
                            let up = parent_dir.clone().unwrap_or_default();
                            pill_button(
                                locale.tr("Up", "上级", "上層"),
                                Some(icons::chevron_left()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_secondary,
                                Some(theme.border_subtle),
                                move || {
                                    b.send(BotSpaceCommand::BrowseWorkspaceDir {
                                        bot_id: bid.clone(),
                                        path: up.clone(),
                                    })
                                },
                            )
                        },
                    ))
                    .child(icon_btn(
                        if files_expanded {
                            icons::chevron_up()
                        } else {
                            icons::chevron_down()
                        },
                        24.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || sig.files_expanded.set(!sig.files_expanded.get()),
                    )),
            ),
    );

    if files_expanded {
        if snap.workspace_files.is_empty() {
            files_card = files_card.child(
                text(locale.tr("Empty folder", "空目录", "空目錄"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        } else {
            for item in &snap.workspace_files {
                let b_f = bridge.clone();
                let bid = bot.id.clone();
                let path = item.path.clone();
                let is_dir = item.is_dir;

                files_card = files_card.child(
                    button()
                        .on_press(move || {
                            if is_dir {
                                b_f.send(BotSpaceCommand::BrowseWorkspaceDir {
                                    bot_id: bid.clone(),
                                    path: path.clone(),
                                });
                            } else {
                                b_f.send(BotSpaceCommand::PreviewWorkspaceFile {
                                    bot_id: bid.clone(),
                                    path: path.clone(),
                                });
                            }
                        })
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(9.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.985))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(if is_dir {
                                        icons::folder()
                                    } else {
                                        icons::file_text()
                                    })
                                    .size(px(13.5))
                                    .text_color(if is_dir {
                                        theme.fg_secondary
                                    } else {
                                        theme.fg_muted
                                    }),
                                )
                                .child(
                                    text(item.name.clone())
                                        .text_size(px(12.0))
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(if is_dir {
                                String::new()
                            } else {
                                format_bytes(item.size_bytes)
                            })
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                );
            }
        }
    }

    let mut container = view().w_full().p(px(14.0)).gap(px(10.0));

    let active_remote_workers: Vec<&vibex_core::BotRemoteDelegationRecord> = snap
        .remote_delegations
        .iter()
        .filter(|d| d.delegation_kind == BotRemoteDelegationKind::Worker && !d.status.is_terminal())
        .collect();
    let mut collab_traces: Vec<&vibex_core::BotRemoteDelegationRecord> = snap
        .remote_delegations
        .iter()
        .filter(|d| d.delegation_kind.is_peer_collaboration() || d.trace_id.is_some())
        .collect();
    collab_traces.sort_by_key(|d| std::cmp::Reverse(d.updated_at_ms));
    collab_traces.truncate(6);

    let has_active_work = !status.managed_sessions.is_empty()
        || !status.active_workers.is_empty()
        || !active_remote_workers.is_empty()
        || !collab_traces.is_empty();
    if has_active_work {
        container = container.child(inspector_group_eyebrow(
            locale.tr("Active Work", "协作任务", "協作任務"),
            theme,
        ));
    }

    if !status.managed_sessions.is_empty() {
        let pal = bot_palette(bot.avatar.tile_color, theme.dark);
        let managed_expanded = sig.managed_expanded.get();
        let mut sorted: Vec<_> = status.managed_sessions.iter().collect();
        sorted.sort_by_key(|m| {
            let rank = match m.custody_state {
                BotManagedSessionState::Controlled => 0_u8,
                BotManagedSessionState::PausedByHuman => 1_u8,
                BotManagedSessionState::Released => 2_u8,
            };
            (rank, std::cmp::Reverse(m.updated_at_ms))
        });
        let total_managed = sorted.len();
        let visible_managed = if managed_expanded { total_managed } else { 3 };

        let mut managed_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr(
                        "Managed Project Sessions",
                        "托管的项目会话",
                        "託管的專案會話",
                    ),
                    theme,
                ))
                .child(badge_pill(
                    &total_managed.to_string(),
                    pal.soft_tint,
                    pal.accent,
                )),
        );

        for managed in sorted.into_iter().take(visible_managed) {
            let sid_open = managed.session_id.clone();
            let b_open = bridge.clone();
            let is_running = managed.session_state == AgentSessionState::Running;
            let (state_label, state_bg, state_fg, dot_color) = match managed.custody_state {
                BotManagedSessionState::Controlled => (
                    locale.tr("Managed", "托管中", "託管中"),
                    pal.soft_tint,
                    pal.accent,
                    pal.accent,
                ),
                BotManagedSessionState::PausedByHuman => (
                    locale.tr("Paused by you", "已接管暂停", "已接管暫停"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                    theme.warning,
                ),
                BotManagedSessionState::Released => (
                    locale.tr("Released", "已释放", "已釋放"),
                    theme.surface_subtle,
                    theme.fg_muted,
                    theme.fg_muted,
                ),
            };
            let origin_label = match managed.origin {
                BotManagedSessionOrigin::Created => {
                    locale.tr("Created by Bot", "Bot 新建", "Bot 新建")
                }
                BotManagedSessionOrigin::HandedOver => locale.tr("Handed over", "已移交", "已移交"),
            };

            let mut dot = view().size(px(6.5)).rounded_full().bg(dot_color);
            if managed.custody_state == BotManagedSessionState::Controlled && is_running {
                dot = dot.animate_pulse();
            }

            let mut meta_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(managed.project_name.clone())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(badge_pill(
                    origin_label,
                    theme.surface_card,
                    theme.fg_secondary,
                ))
                .child(badge_pill(state_label, state_bg, state_fg));

            if managed.workspace_mode == WorkspaceMode::VibexWorktree {
                let branch_label = managed
                    .branch_name
                    .clone()
                    .unwrap_or_else(|| "worktree".to_string());
                meta_row = meta_row.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(6.0))
                        .bg(theme.surface_card)
                        .child(
                            svg(icons::git_branch())
                                .size(px(10.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(branch_label)
                                .text_size(px(10.5))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                );
            }

            let mut actions_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0));
            match managed.custody_state {
                BotManagedSessionState::Controlled => {
                    let b_rel = bridge.clone();
                    let bid_rel = bot.id.clone();
                    let sid_rel = managed.session_id.clone();
                    actions_row = actions_row.child(pill_button(
                        locale.tr("Release", "释放托管", "釋放託管"),
                        None,
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        Some(theme.border_subtle),
                        move || {
                            b_rel.send(BotSpaceCommand::ReleaseManagedSession {
                                bot_id: bid_rel.clone(),
                                session_id: sid_rel.clone(),
                            })
                        },
                    ));
                }
                BotManagedSessionState::PausedByHuman => {
                    let b_res = bridge.clone();
                    let bid_res = bot.id.clone();
                    let sid_res = managed.session_id.clone();
                    let b_rel = bridge.clone();
                    let bid_rel = bot.id.clone();
                    let sid_rel = managed.session_id.clone();
                    actions_row = actions_row
                        .child(pill_button(
                            locale.tr("Resume", "恢复托管", "恢復託管"),
                            Some(icons::play()),
                            pal.soft_tint,
                            theme.surface_hover,
                            pal.accent,
                            None,
                            move || {
                                b_res.send(BotSpaceCommand::ResumeManagedSession {
                                    bot_id: bid_res.clone(),
                                    session_id: sid_res.clone(),
                                })
                            },
                        ))
                        .child(pill_button(
                            locale.tr("End", "结束托管", "結束託管"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_muted,
                            Some(theme.border_subtle),
                            move || {
                                b_rel.send(BotSpaceCommand::ReleaseManagedSession {
                                    bot_id: bid_rel.clone(),
                                    session_id: sid_rel.clone(),
                                })
                            },
                        ));
                }
                BotManagedSessionState::Released => {}
            }

            managed_card = managed_card.child(
                view()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .gap(px(6.0))
                    .child(
                        button()
                            .on_press(move || {
                                b_open.send(BotSpaceCommand::OpenWorkerSession(sid_open.clone()))
                            })
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.84))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(dot)
                                    .child(
                                        text(managed.title.clone())
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(meta_row)
                    .child(actions_row),
            );
        }

        if total_managed > 3 {
            let toggle_label = if managed_expanded {
                locale.tr("Show less", "收起", "收合").to_string()
            } else {
                locale.tr_fmt(
                    "Show all ({count})",
                    "展开全部（{count}）",
                    "展開全部（{count}）",
                    &[("count", total_managed.to_string())],
                )
            };
            managed_card =
                managed_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                    sig.managed_expanded.set(!sig.managed_expanded.get())
                }));
        }

        container = container.child(managed_card);
    }

    if !status.active_workers.is_empty() {
        let mut workers_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Background Tasks", "进行中的后台任务", "進行中的後台任務"),
                    theme,
                ))
                .child(badge_pill(
                    &status.active_workers.len().to_string(),
                    with_alpha(theme.success, 0.13),
                    theme.success,
                )),
        );
        for worker in &status.active_workers {
            let child_sid = worker.child_session_id.clone();
            let b_w = bridge.clone();
            let row = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    view()
                        .size(px(6.5))
                        .rounded_full()
                        .bg(theme.success)
                        .animate_pulse(),
                )
                .child(
                    svg(icons::terminal())
                        .size(px(13.0))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(worker.title.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                );
            if let Some(sid) = child_sid {
                workers_card = workers_card.child(
                    button()
                        .on_press(move || b_w.send(BotSpaceCommand::OpenWorkerSession(sid.clone())))
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.985))
                        .child(row)
                        .child(
                            svg(icons::chevron_right())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            } else {
                workers_card = workers_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .child(row),
                );
            }
        }
        container = container.child(workers_card);
    }

    if !active_remote_workers.is_empty() {
        let mut remote_workers_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Remote Tasks", "远程后台任务", "遠端後台任務"),
                    theme,
                ))
                .child(badge_pill(
                    &active_remote_workers.len().to_string(),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )),
        );
        for deleg in active_remote_workers {
            let instance_label = deleg
                .instance_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&deleg.instance_id);
            let (status_label, status_bg, status_fg, dot_color, pulse) = match deleg.status {
                BotRemoteDelegationStatus::Dispatching => (
                    locale.tr("Dispatching", "派发中", "派發中"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                    theme.fg_muted,
                    true,
                ),
                BotRemoteDelegationStatus::Running => (
                    locale.tr("Running", "运行中", "執行中"),
                    with_alpha(theme.success, 0.14),
                    theme.success,
                    theme.success,
                    true,
                ),
                BotRemoteDelegationStatus::BlockedApproval => (
                    locale.tr("Needs approval", "待审批", "待審批"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                    theme.warning,
                    true,
                ),
                BotRemoteDelegationStatus::Disconnected => (
                    locale.tr("Disconnected", "已断连", "已斷線"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                    theme.warning,
                    false,
                ),
                BotRemoteDelegationStatus::Completed => (
                    locale.tr("Completed", "已完成", "已完成"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                    theme.success,
                    false,
                ),
                BotRemoteDelegationStatus::Failed => (
                    locale.tr("Failed", "失败", "失敗"),
                    with_alpha(theme.danger, 0.14),
                    theme.danger,
                    theme.danger,
                    false,
                ),
                BotRemoteDelegationStatus::Canceled => (
                    locale.tr("Canceled", "已取消", "已取消"),
                    theme.surface_subtle,
                    theme.fg_muted,
                    theme.fg_muted,
                    false,
                ),
            };
            let mut dot = view().size(px(6.5)).rounded_full().bg(dot_color);
            if pulse {
                dot = dot.animate_pulse();
            }
            let title_text = deleg
                .title
                .clone()
                .unwrap_or_else(|| locale.tr("Remote task", "远程任务", "遠端任務").to_string());
            let mut top_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(dot)
                .child(
                    text(title_text)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                );
            if deleg.remote_session_id.is_some() {
                top_row = top_row.child(
                    svg(icons::chevron_right())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                );
            }
            let badges_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(badge_pill(
                    &format!("@{instance_label}"),
                    theme.surface_card,
                    theme.fg_secondary,
                ))
                .child(badge_pill(status_label, status_bg, status_fg));
            if let Some(remote_sid) = deleg.remote_session_id.clone() {
                let b_open = bridge.clone();
                let iid_open = deleg.instance_id.clone();
                remote_workers_card = remote_workers_card.child(
                    button()
                        .on_press(move || {
                            b_open.send(BotSpaceCommand::OpenRemoteDelegation {
                                instance_id: iid_open.clone(),
                                remote_session_id: remote_sid.clone(),
                            })
                        })
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .gap(px(5.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(top_row)
                        .child(badges_row),
                );
            } else {
                remote_workers_card = remote_workers_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .gap(px(5.0))
                        .child(top_row)
                        .child(badges_row),
                );
            }
        }
        container = container.child(remote_workers_card);
    }

    if !collab_traces.is_empty() {
        let mut traces_card = card_box(theme).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Collaboration Traces", "跨设备协作记录", "跨裝置協作記錄"),
                    theme,
                ))
                .child(badge_pill(
                    &collab_traces.len().to_string(),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )),
        );
        for trace in collab_traces {
            let instance_label = trace
                .instance_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&trace.instance_id);
            let target_label = trace
                .target_bot_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| trace.target_bot_id.as_ref().map(|id| id.as_str()))
                .unwrap_or("Bot");
            let kind_label = match trace.delegation_kind {
                BotRemoteDelegationKind::PeerHandoff => locale.tr("Handoff", "移交", "移交"),
                BotRemoteDelegationKind::PeerConsult => locale.tr("Consult", "咨询", "諮詢"),
                BotRemoteDelegationKind::PeerStatus => locale.tr("Status", "同步", "同步"),
                BotRemoteDelegationKind::Worker => locale.tr("Task", "任务", "任務"),
            };
            let (status_label, status_bg, status_fg) = match trace.status {
                BotRemoteDelegationStatus::Dispatching => (
                    locale.tr("Dispatching", "派发中", "派發中"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                ),
                BotRemoteDelegationStatus::Running => (
                    locale.tr("Running", "进行中", "進行中"),
                    with_alpha(theme.success, 0.14),
                    theme.success,
                ),
                BotRemoteDelegationStatus::BlockedApproval => (
                    locale.tr("Needs approval", "待审批", "待審批"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                ),
                BotRemoteDelegationStatus::Disconnected => (
                    locale.tr("Reconciling", "待恢复", "待恢復"),
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                ),
                BotRemoteDelegationStatus::Completed => (
                    locale.tr("Completed", "已完成", "已完成"),
                    with_alpha(theme.success, 0.12),
                    theme.success,
                ),
                BotRemoteDelegationStatus::Failed => (
                    locale.tr("Failed", "失败", "失敗"),
                    with_alpha(theme.danger, 0.14),
                    theme.danger,
                ),
                BotRemoteDelegationStatus::Canceled => (
                    locale.tr("Canceled", "已取消", "已取消"),
                    theme.surface_subtle,
                    theme.fg_muted,
                ),
            };
            let elapsed_ms = (trace.updated_at_ms - trace.created_at_ms).max(0);
            let duration_label = if elapsed_ms < 1_000 {
                format!("{elapsed_ms}ms")
            } else if elapsed_ms < 60_000 {
                format!("{:.1}s", elapsed_ms as f64 / 1_000.0)
            } else {
                let total_s = elapsed_ms / 1_000;
                format!("{}m {}s", total_s / 60, total_s % 60)
            };
            let detail_text = trace
                .summary
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| trace.title.as_deref().filter(|s| !s.trim().is_empty()));
            let meta_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(badge_pill(
                    kind_label,
                    theme.surface_card,
                    theme.fg_secondary,
                ))
                .child(badge_pill(status_label, status_bg, status_fg))
                .child(badge_pill(
                    &duration_label,
                    theme.surface_card,
                    theme.fg_muted,
                ));
            let mut row_box = view()
                .w_full()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(10.0))
                .bg(theme.surface_subtle)
                .gap(px(4.5))
                .child(
                    text(format!("{} → {} @{instance_label}", bot.name, target_label))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(meta_row);
            if let Some(summary) = detail_text {
                row_box = row_box.child(
                    text(summary.to_string())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            }
            traces_card = traces_card.child(row_box);
        }
        container = container.child(traces_card);
    }

    let live_copilot_card = render_bot_live_copilot_card(snap, status, theme, bridge.clone(), sig);

    let device_stage_card = render_bot_device_stage_card(snap, bot, theme, bridge.clone());

    container = container
        .child(inspector_group_eyebrow(
            locale.tr(
                "Bot SayGo & Device",
                "Bot SayGo 与本机环境",
                "Bot SayGo 與本機環境",
            ),
            theme,
        ))
        .child(live_copilot_card);

    if let Some(device_card) = device_stage_card {
        container = container.child(device_card);
    }

    container = container
        .child(host_env_card)
        .child(inspector_group_eyebrow(
            locale.tr(
                "Projects & Remote Access",
                "项目与设备权限",
                "專案與裝置權限",
            ),
            theme,
        ))
        .child(proj_card);

    if !snap.peer_instances.is_empty() || !snap.remote_grants.is_empty() {
        let expanded_peers = sig.expanded_remote_peers.get();
        let mut remote_card = card_box(theme)
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                svg(icons::server())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(section_header(
                                locale.tr("Remote Devices", "远程设备权限", "遠端裝置權限"),
                                theme,
                            )),
                    )
                    .child(badge_pill(
                        snap.peer_instances.len().to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            )
            .child(
                text(locale.tr(
                    "Expand a connected device to grant project or Bot collaboration access.",
                    "点击下方远程设备展开配置，授权该 Bot 访问远程项目或跨设备协作。",
                    "點擊下方遠端裝置展開設定，授權該 Bot 存取遠端專案或跨裝置協作。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );

        for peer in &snap.peer_instances {
            let peer_expanded = expanded_peers.contains(&peer.instance_id);
            let peer_grant_count = snap
                .remote_grants
                .iter()
                .filter(|g| g.bot_id == bot.id && g.instance_id == peer.instance_id)
                .count();

            let worker_grant = snap.remote_grants.iter().find(|g| {
                g.bot_id == bot.id
                    && g.instance_id == peer.instance_id
                    && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                    && g.target_id.is_none()
            });
            let worker_granted = worker_grant.is_some();
            let worker_grant_id = worker_grant.map(|g| g.id.clone());
            let worker_allow_mutation = worker_grant.map(|g| g.allow_code_mutation).unwrap_or(true);

            let peer_bot_grant = snap.remote_grants.iter().find(|g| {
                g.bot_id == bot.id
                    && g.instance_id == peer.instance_id
                    && g.grant_kind == BotRemoteGrantKind::PeerBot
                    && g.target_id.is_none()
            });
            let peer_bot_granted = peer_bot_grant.is_some();
            let peer_bot_grant_id = peer_bot_grant.map(|g| g.id.clone());

            let caps_known = peer.online && !peer.capabilities.is_empty();
            let supports_federation = !caps_known
                || peer
                    .capabilities
                    .iter()
                    .any(|c| c == REMOTE_CAPABILITY_PEER_FEDERATION_V1);
            let supports_bot_events = !caps_known
                || peer
                    .capabilities
                    .iter()
                    .any(|c| c == REMOTE_CAPABILITY_BOT_EVENTS_V1);

            let status_dot = view().size(px(6.5)).rounded_full().bg(if peer.online {
                theme.success
            } else {
                theme.fg_muted
            });
            let status_label = if peer.online {
                locale.tr("Online", "在线", "在線")
            } else {
                locale.tr("Offline", "离线", "離線")
            };
            let peer_bot_count = snap
                .remote_peer_bots
                .get(&peer.instance_id)
                .map(|bots| bots.len())
                .unwrap_or(0);
            let meta_label = if peer_bot_count > 0 {
                format!(
                    "{} · {}",
                    status_label,
                    locale.tr_fmt(
                        "{count} bots",
                        "{count} 个 Bot",
                        "{count} 個 Bot",
                        &[("count", peer_bot_count.to_string())],
                    )
                )
            } else {
                status_label.to_string()
            };
            let grant_badge_label = if peer_grant_count > 0 {
                locale.tr_fmt(
                    "{count} allowed",
                    "已授权 {count}",
                    "已授權 {count}",
                    &[("count", peer_grant_count.to_string())],
                )
            } else {
                locale.tr("No access", "未授权", "未授權").to_string()
            };

            let toggle_peer_id = peer.instance_id.clone();
            let mut peer_box = view()
                .w_full()
                .p(px(9.0))
                .rounded(px(11.0))
                .bg(theme.surface_subtle)
                .gap(px(8.0))
                .child(
                    button()
                        .on_press(move || {
                            sig.expanded_remote_peers.update(|set| {
                                if !set.remove(&toggle_peer_id) {
                                    set.insert(toggle_peer_id.clone());
                                }
                            });
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(status_dot)
                                        .child(
                                            text(peer.display_name.clone())
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    text(meta_label)
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(badge_pill(
                                    grant_badge_label,
                                    if peer_grant_count > 0 {
                                        with_alpha(theme.success, 0.14)
                                    } else {
                                        theme.surface_card
                                    },
                                    if peer_grant_count > 0 {
                                        theme.success
                                    } else {
                                        theme.fg_muted
                                    },
                                ))
                                .child(
                                    svg(if peer_expanded {
                                        icons::chevron_up()
                                    } else {
                                        icons::chevron_down()
                                    })
                                    .size(px(12.0))
                                    .text_color(theme.fg_muted),
                                ),
                        ),
                );

            if peer_expanded {
                let b_worker = bridge.clone();
                let bid_worker = bot.id.clone();
                let iid_worker = peer.instance_id.clone();

                let b_worker_mut = bridge.clone();
                let bid_worker_mut = bot.id.clone();
                let iid_worker_mut = peer.instance_id.clone();
                let worker_grant_id_mut = worker_grant_id.clone();

                let b_peer_bot = bridge.clone();
                let bid_peer_bot = bot.id.clone();
                let iid_peer_bot = peer.instance_id.clone();

                let mut worker_controls = view().flex_row().items_center().gap(px(6.0));
                if worker_granted {
                    let mode_label = if worker_allow_mutation {
                        locale.tr("Code Write", "可写代码", "可寫程式碼")
                    } else {
                        locale.tr("Read-only", "仅只读", "僅唯讀")
                    };
                    worker_controls = worker_controls.child(
                        button()
                            .on_press(move || {
                                b_worker_mut.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                    bot_id: bid_worker_mut.clone(),
                                    instance_id: iid_worker_mut.clone(),
                                    grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                    target_id: None,
                                    grant_id: worker_grant_id_mut.clone(),
                                    allow_code_mutation: !worker_allow_mutation,
                                    grant: true,
                                })
                            })
                            .h(px(20.0))
                            .px(px(7.0))
                            .rounded_full()
                            .bg(if worker_allow_mutation {
                                with_alpha(theme.primary, 0.14)
                            } else {
                                theme.surface_card
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .items_center()
                            .justify_center()
                            .child(
                                text(mode_label)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if worker_allow_mutation {
                                        theme.primary
                                    } else {
                                        theme.fg_secondary
                                    }),
                            ),
                    );
                }
                worker_controls = worker_controls.child(toggle_switch(
                    worker_granted,
                    theme.primary,
                    theme,
                    move || {
                        b_worker.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                            bot_id: bid_worker.clone(),
                            instance_id: iid_worker.clone(),
                            grant_kind: BotRemoteGrantKind::WorkspaceProject,
                            target_id: None,
                            grant_id: worker_grant_id.clone(),
                            allow_code_mutation: worker_allow_mutation,
                            grant: !worker_granted,
                        })
                    },
                ));

                let mut controls_col = view()
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "All remote projects",
                                    "全部远程项目",
                                    "全部遠端專案",
                                ))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                            )
                            .child(worker_controls),
                    );

                if let Some(workspaces) = snap.remote_peer_workspaces.get(&peer.instance_id)
                    && !workspaces.is_empty()
                {
                    let mut seen_projects = std::collections::HashSet::new();
                    for ws in workspaces {
                        let proj_key = ws.project_id.as_str().to_string();
                        if !seen_projects.insert(proj_key.clone()) {
                            continue;
                        }
                        let proj_grant = snap.remote_grants.iter().find(|g| {
                            g.bot_id == bot.id
                                && g.instance_id == peer.instance_id
                                && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                                && g.target_id.as_deref() == Some(proj_key.as_str())
                        });
                        let proj_granted = proj_grant.is_some();
                        let proj_grant_id = proj_grant.map(|g| g.id.clone());
                        let proj_allow_mut =
                            proj_grant.map(|g| g.allow_code_mutation).unwrap_or(false);

                        let b_pg = bridge.clone();
                        let bid_pg = bot.id.clone();
                        let iid_pg = peer.instance_id.clone();
                        let tid_pg = proj_key.clone();

                        let b_pg_mut = bridge.clone();
                        let bid_pg_mut = bot.id.clone();
                        let iid_pg_mut = peer.instance_id.clone();
                        let tid_pg_mut = proj_key.clone();
                        let pg_id_mut = proj_grant_id.clone();

                        let mut proj_right = view().flex_row().items_center().gap(px(5.0));
                        if proj_granted {
                            let mode_label = if proj_allow_mut {
                                locale.tr("Write", "可写", "可寫")
                            } else {
                                locale.tr("Read-only", "只读", "唯讀")
                            };
                            proj_right = proj_right.child(
                                button()
                                    .on_press(move || {
                                        b_pg_mut.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                            bot_id: bid_pg_mut.clone(),
                                            instance_id: iid_pg_mut.clone(),
                                            grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                            target_id: Some(tid_pg_mut.clone()),
                                            grant_id: pg_id_mut.clone(),
                                            allow_code_mutation: !proj_allow_mut,
                                            grant: true,
                                        })
                                    })
                                    .h(px(19.0))
                                    .px(px(6.0))
                                    .rounded_full()
                                    .bg(if proj_allow_mut {
                                        with_alpha(theme.primary, 0.14)
                                    } else {
                                        theme.surface_card
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(mode_label)
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if proj_allow_mut {
                                                theme.primary
                                            } else {
                                                theme.fg_secondary
                                            }),
                                    ),
                            );
                        }
                        proj_right = proj_right.child(toggle_switch(
                            proj_granted,
                            theme.primary,
                            theme,
                            move || {
                                b_pg.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                    bot_id: bid_pg.clone(),
                                    instance_id: iid_pg.clone(),
                                    grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                    target_id: Some(tid_pg.clone()),
                                    grant_id: proj_grant_id.clone(),
                                    allow_code_mutation: proj_allow_mut,
                                    grant: !proj_granted,
                                })
                            },
                        ));

                        controls_col = controls_col.child(
                            view()
                                .w_full()
                                .pl(px(6.0))
                                .py(px(2.5))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(
                                            text(ws.project_name.clone())
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            text(shorten_display_path(&ws.root_path))
                                                .text_size(px(10.0))
                                                .text_color(theme.fg_muted)
                                                .truncate(),
                                        ),
                                )
                                .child(proj_right),
                        );
                    }
                }

                if supports_federation {
                    controls_col = controls_col.child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "Bot Collaboration",
                                    "跨设备 Bot 协作",
                                    "跨裝置 Bot 協作",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary),
                            )
                            .child(toggle_switch(
                                peer_bot_granted,
                                theme.primary,
                                theme,
                                move || {
                                    b_peer_bot.send(BotSpaceCommand::ToggleRemoteInstanceGrant {
                                        bot_id: bid_peer_bot.clone(),
                                        instance_id: iid_peer_bot.clone(),
                                        grant_kind: BotRemoteGrantKind::PeerBot,
                                        target_id: None,
                                        grant_id: peer_bot_grant_id.clone(),
                                        allow_code_mutation: false,
                                        grant: !peer_bot_granted,
                                    })
                                },
                            )),
                    );
                } else {
                    controls_col = controls_col
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    text(locale.tr(
                                        "Bot Collaboration",
                                        "跨设备 Bot 协作",
                                        "跨裝置 Bot 協作",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(with_alpha(theme.fg_muted, 0.55)),
                                )
                                .child(badge_pill(
                                    locale.tr("Upgrade peer", "需升级远端", "需升級遠端"),
                                    theme.surface_card,
                                    theme.fg_muted,
                                )),
                        )
                        .child(
                            text(locale.tr(
                                "Upgrade remote instance to enable cross-device Bot collaboration.",
                                "升级远端实例后即可启用跨设备 Bot 协作。",
                                "升級遠端實例後即可啟用跨裝置 Bot 協作。",
                            ))
                            .text_size(px(10.0))
                            .text_color(theme.fg_muted),
                        );
                }

                if !supports_bot_events {
                    controls_col = controls_col.child(
                        text(locale.tr(
                            "Polling fallback active — upgrade peer for live event streaming.",
                            "当前处于轮询降级模式 — 升级远端以启用实时事件流。",
                            "目前處於輪詢降級模式 — 升級遠端以啟用即時事件流。",
                        ))
                        .text_size(px(10.0))
                        .text_color(theme.warning),
                    );
                }

                peer_box = peer_box.child(controls_col);
            }

            remote_card = remote_card.child(peer_box);
        }
        container = container.child(remote_card);
    }

    if !snap.workspaces.is_empty() {
        let handover_expanded = sig.handover_expanded.get();
        let mut handover_card = card_box(theme).child(
            button()
                .on_press(move || sig.handover_expanded.set(!sig.handover_expanded.get()))
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_pointer()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::git_branch())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(section_header(
                            locale.tr("Hand Over Workspace", "移交工作区", "移交工作區"),
                            theme,
                        ))
                        .child(badge_pill(
                            &snap.workspaces.len().to_string(),
                            theme.surface_subtle,
                            theme.fg_muted,
                        )),
                )
                .child(
                    svg(if handover_expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
        if handover_expanded {
            handover_card = handover_card.child(
                text(locale.tr(
                    "Hand an active project worktree to this Bot so it can pick up the task.",
                    "将一个项目工作区移交给该 Bot 继续推进任务。",
                    "將一個專案工作區移交給該 Bot 繼續推進任務。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
            for ws in snap.workspaces.iter().take(8) {
                let b_ho = bridge.clone();
                let bid_ho = bot.id.clone();
                let wid_ho = ws.workspace_id.clone();
                let label = if ws.label.trim().is_empty() {
                    ws.project_name.clone()
                } else {
                    format!("{} · {}", ws.project_name, ws.label)
                };
                handover_card = handover_card.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    text(label)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(shorten_display_path(&ws.root_path))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(pill_button(
                            locale.tr("Hand to bot", "交给 Bot", "交給 Bot"),
                            None,
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                b_ho.send(BotSpaceCommand::HandOverWorkspace {
                                    bot_id: bid_ho.clone(),
                                    workspace_id: wid_ho.clone(),
                                    goal: None,
                                })
                            },
                        )),
                );
            }
        }
        container = container.child(handover_card);
    }

    container.child(files_card)
}
