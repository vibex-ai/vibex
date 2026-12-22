//! Work-mode `Access` tab (`Browser & Devices`, `Bot SayGo` quick launch,
//! `Project Access`, `Hand Over Workspace`, `Ask Peer Bot`, `Collaboration
//! Traces`, and `Remote Devices` summary) using flat borderless sections.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    BotLiveCoPilotConfig, BotLiveCoPilotMode, BotLiveCoPilotPhase, BotPeerMessageKind,
    BotRemoteDelegationKind, BotRemoteDelegationStatus, BotStatusSnapshot,
};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotStageModality},
    controls::{badge_pill, choice_pill, pill_button, toggle_switch},
    icons,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorRoute, BotInspectorSignals, BotSettingsPage,
    primitives::{
        expand_list_toggle_btn, flat_section_box, flat_section_header, flat_section_static_header,
        section_hairline, shorten_display_path,
    },
};

pub(crate) fn render_bot_access_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);

    let mut sections: Vec<AnyElement> = Vec::new();

    // 1. Active Browser & Devices live stage quick controls (conditional)
    if let Some(device_sec) = render_device_stage_section(snap, bot, theme, bridge.clone()) {
        sections.push(device_sec.into_element());
    }

    // 2. Bot SayGo compact operational launcher (deep config lives in Settings -> SayGoHost)
    sections.push(
        render_saygo_quick_section(snap, status, pal, theme, bridge.clone(), sig).into_element(),
    );

    // 3. Project Access toggles
    sections.push(
        render_project_access_section(snap, status, theme, bridge.clone(), sig).into_element(),
    );

    // 4. Remote Devices summary (drills into Settings -> RemoteAccess for per-project grants)
    if !snap.peer_instances.is_empty() || !snap.remote_grants.is_empty() {
        sections.push(render_remote_devices_summary_section(snap, bot, theme, sig).into_element());
    }

    // 5. Hand Over Workspace (conditional)
    if !snap.workspaces.is_empty() {
        sections
            .push(render_handover_section(snap, bot, theme, bridge.clone(), sig).into_element());
    }

    // 6. Ask Peer Bot (conditional when >= 2 active bots exist)
    if let Some(peer_sec) = render_peer_collab_section(snap, bot, theme, bridge.clone(), sig) {
        sections.push(peer_sec.into_element());
    }

    // 7. Collaboration Traces (conditional)
    let mut collab_traces: Vec<&vibex_core::BotRemoteDelegationRecord> = snap
        .remote_delegations
        .iter()
        .filter(|d| d.delegation_kind.is_peer_collaboration() || d.trace_id.is_some())
        .collect();
    collab_traces.sort_by_key(|d| std::cmp::Reverse(d.updated_at_ms));
    collab_traces.truncate(6);
    if !collab_traces.is_empty() {
        sections.push(
            render_collab_traces_section(snap, bot, &collab_traces, theme, sig).into_element(),
        );
    }

    let mut col = view().w_full().px(px(12.0)).py(px(12.0)).gap(px(12.0));
    for (idx, sec) in sections.into_iter().enumerate() {
        if idx > 0 {
            col = col.child(section_hairline(theme));
        }
        col = col.child(sec);
    }
    col
}

fn render_device_stage_section(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> Option<View> {
    let locale = snap.locale;
    let caps = &snap.device_stage_capabilities;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);

    let active_browser = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == BotStageModality::Browser);
    let active_computer = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == BotStageModality::Computer);
    let active_phone = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == BotStageModality::Phone);

    if !active_browser && !active_computer && !active_phone {
        return None;
    }

    let mut launch_row = view()
        .w_full()
        .px(px(4.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));

    if active_browser {
        let b = bridge.clone();
        let bid = bot.id.clone();
        launch_row = launch_row.child(pill_button(
            locale.tr("View browser", "查看浏览器", "查看瀏覽器"),
            Some(icons::globe()),
            pal.soft_tint,
            theme.surface_hover,
            pal.accent,
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: BotStageModality::Browser,
                    target_id: None,
                });
            },
        ));
    }

    if active_computer {
        let b = bridge.clone();
        let bid = bot.id.clone();
        launch_row = launch_row.child(pill_button(
            locale.tr("View desktop", "查看桌面", "查看桌面"),
            Some(icons::monitor()),
            pal.soft_tint,
            theme.surface_hover,
            pal.accent,
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: BotStageModality::Computer,
                    target_id: None,
                });
            },
        ));
    }

    if active_phone {
        for (device_id, display_name) in &caps.connected_phones {
            let b = bridge.clone();
            let bid = bot.id.clone();
            let did = device_id.clone();
            let label = locale.tr_fmt(
                "Phone · {name}",
                "手机 · {name}",
                "手機 · {name}",
                &[("name", display_name.clone())],
            );
            launch_row = launch_row.child(pill_button(
                &label,
                Some(icons::smartphone()),
                pal.soft_tint,
                theme.surface_hover,
                pal.accent,
                None,
                move || {
                    b.send(BotSpaceCommand::OpenBotStage {
                        bot_id: bid.clone(),
                        modality: BotStageModality::Phone,
                        target_id: Some(did.clone()),
                    });
                },
            ));
        }
    }

    let auto_open = caps.auto_open_stage_on_control;
    let b_toggle = bridge;

    Some(
        flat_section_box()
            .child(flat_section_static_header(
                locale.tr("Browser & Devices", "浏览器与设备", "瀏覽器與裝置"),
                Some(locale.tr("Active", "运行中", "執行中").to_string()),
                None,
                theme,
            ))
            .child(launch_row)
            .child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(1.0))
                            .child(
                                text(locale.tr(
                                    "Auto-open live view on device control",
                                    "控制设备时自动显示画面",
                                    "控制裝置時自動顯示畫面",
                                ))
                                .text_size(px(12.0))
                                .text_color(theme.fg),
                            )
                            .child(
                                text(locale.tr(
                                    "Off keeps routine runs quiet in the bottom bar; handoffs always prompt",
                                    "关闭时后台运行仅显示底部状态条，需人工接管时仍会提示",
                                    "關閉時後台執行僅顯示底部狀態列，需人工接管時仍會提示",
                                ))
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted),
                            ),
                    )
                    .child(toggle_switch(auto_open, pal.accent, theme, move || {
                        b_toggle.send(BotSpaceCommand::SetBotAutoOpenLiveStage(!auto_open));
                    })),
            ),
    )
}

fn render_saygo_quick_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    pal: crate::theme::BotPalette,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let cfg = snap
        .bot_live_configs
        .get(&bot.id)
        .cloned()
        .unwrap_or_else(|| BotLiveCoPilotConfig::default_for_autonomy(bot.autonomy_preset));

    let is_live = snap
        .active_live_copilot
        .as_ref()
        .is_some_and(|live| live.bot_id == bot.id && live.phase != BotLiveCoPilotPhase::Stopped);

    let b_launch = bridge.clone();
    let bid_launch = bot.id.clone();

    let modes = [
        (
            BotLiveCoPilotMode::Guide,
            locale.tr("Guide", "只指不点", "只指不點"),
        ),
        (
            BotLiveCoPilotMode::CoOp,
            locale.tr("Co-op", "协同操作", "協同操作"),
        ),
        (
            BotLiveCoPilotMode::Demonstrate,
            locale.tr("Demonstrate", "看我示范", "看我示範"),
        ),
    ];
    let mut mode_row = view()
        .w_full()
        .px(px(4.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
    for (mode_val, mode_label) in modes {
        let b_m = bridge.clone();
        let bid_m = bot.id.clone();
        let cfg_m = cfg.clone();
        mode_row = mode_row.child(choice_pill(
            mode_label,
            cfg.default_mode == mode_val,
            pal.accent,
            pal.soft_tint,
            theme,
            move || {
                let mut next = cfg_m.clone();
                next.default_mode = mode_val;
                b_m.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_m.clone(),
                    config: next,
                });
            },
        ));
    }

    flat_section_box()
        .child(flat_section_static_header(
            locale.tr("Bot SayGo", "Bot SayGo", "Bot SayGo"),
            is_live.then(|| locale.tr("Active", "运行中", "執行中").to_string()),
            Some(
                button()
                    .on_press(move || {
                        sig.route.set(BotInspectorRoute::SettingsSubpage(
                            BotSettingsPage::SayGoHost,
                        ));
                    })
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(locale.tr("Configure", "配置", "配置"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        svg(icons::chevron_right())
                            .size(px(11.0))
                            .text_color(theme.fg_muted),
                    )
                    .into_element(),
            ),
            theme,
        ))
        .child(
            view()
                .w_full()
                .px(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "Voice & pointer co-pilot on this desktop",
                        "语音与指点协同操作本机桌面",
                        "語音與指點協同操作本機桌面",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
                )
                .child(pill_button(
                    if is_live {
                        locale.tr("Focus pill", "聚焦浮条", "聚焦浮條")
                    } else {
                        locale.tr("Start SayGo", "启动 SayGo", "啟動 SayGo")
                    },
                    Some(icons::mic()),
                    pal.soft_tint,
                    theme.surface_hover,
                    pal.accent,
                    None,
                    move || {
                        b_launch.send(BotSpaceCommand::OpenLiveCoPilot {
                            bot_id: bid_launch.clone(),
                        });
                    },
                )),
        )
        .child(mode_row)
}

fn render_project_access_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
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
    let visible_limit = if projects_expanded {
        sorted_projects.len()
    } else {
        (authorized_count + 2).max(3).min(sorted_projects.len())
    };
    let hidden_count = sorted_projects.len().saturating_sub(visible_limit);

    let summary = if total_projects == 0 {
        None
    } else {
        Some(format!("{authorized_count}/{total_projects}"))
    };
    let collapsed = sig.section_collapsed.get().contains("access_projects");
    let open = !collapsed;

    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Project Access", "可访问的项目", "可存取的專案"),
        summary,
        open,
        move || sig.toggle_section_collapsed("access_projects"),
        None,
        theme,
    ));

    if !open {
        return section;
    }

    if sorted_projects.is_empty() {
        section = section.child(
            view().px(px(6.0)).py(px(3.0)).child(
                text(locale.tr(
                    "No repositories added yet.",
                    "尚未添加任何代码仓库。",
                    "尚未新增任何程式碼儲存庫。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for proj in sorted_projects.iter().take(visible_limit) {
            let granted = bot.allowed_project_ids.contains(&proj.id);
            let b_p = bridge.clone();
            let bid = bot.id.clone();
            let pid = proj.id.clone();
            section = section.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(5.5))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                svg(icons::folder())
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(if granted {
                                        theme.fg_secondary
                                    } else {
                                        theme.fg_muted
                                    }),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(1.0))
                                    .child(
                                        text(proj.name.clone())
                                            .text_size(px(12.0))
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

        if hidden_count > 0 || (projects_expanded && total_projects > (authorized_count + 2).max(3))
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
                    &[("count", hidden_count.to_string())],
                )
            };
            section = section.child(expand_list_toggle_btn(toggle_label, theme, move || {
                sig.projects_expanded.set(!sig.projects_expanded.get())
            }));
        }
    }

    section
}

fn render_remote_devices_summary_section(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let mut section = flat_section_box().child(flat_section_static_header(
        locale.tr("Remote Devices", "远程设备权限", "遠端裝置權限"),
        Some(snap.peer_instances.len().to_string()),
        Some(
            button()
                .on_press(move || {
                    sig.route.set(BotInspectorRoute::SettingsSubpage(
                        BotSettingsPage::RemoteAccess,
                    ));
                })
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(locale.tr("Manage", "管理", "管理"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(11.0))
                        .text_color(theme.fg_muted),
                )
                .into_element(),
        ),
        theme,
    ));

    for peer in &snap.peer_instances {
        let peer_grant_count = snap
            .remote_grants
            .iter()
            .filter(|g| g.bot_id == bot.id && g.instance_id == peer.instance_id)
            .count();
        let peer_id = peer.instance_id.clone();
        let grant_label = if peer_grant_count > 0 {
            locale.tr_fmt(
                "{count} allowed",
                "已授权 {count}",
                "已授權 {count}",
                &[("count", peer_grant_count.to_string())],
            )
        } else {
            locale.tr("No access", "未授权", "未授權").to_string()
        };

        section = section.child(
            button()
                .on_press(move || {
                    sig.expanded_remote_peers.update(|set| {
                        set.insert(peer_id.clone());
                    });
                    sig.route.set(BotInspectorRoute::SettingsSubpage(
                        BotSettingsPage::RemoteAccess,
                    ));
                })
                .w_full()
                .px(px(6.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(view().size(px(6.5)).flex_shrink_0().rounded_full().bg(
                            if peer.online {
                                theme.success
                            } else {
                                theme.fg_muted
                            },
                        ))
                        .child(
                            text(peer.display_name.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(text(grant_label).text_size(px(11.0)).text_color(
                            if peer_grant_count > 0 {
                                theme.success
                            } else {
                                theme.fg_muted
                            },
                        ))
                        .child(
                            svg(icons::chevron_right())
                                .size(px(12.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        );
    }

    section
}

fn render_handover_section(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let handover_expanded = sig.handover_expanded.get();
    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Hand Over Workspace", "移交工作区", "移交工作區"),
        Some(snap.workspaces.len().to_string()),
        handover_expanded,
        move || sig.handover_expanded.set(!sig.handover_expanded.get()),
        None,
        theme,
    ));

    if handover_expanded {
        section = section.child(
            view().px(px(6.0)).pb(px(2.0)).child(
                text(locale.tr(
                    "Hand an active project worktree to this Bot so it can pick up the task.",
                    "将一个项目工作区移交给该 Bot 继续推进任务。",
                    "將一個專案工作區移交給該 Bot 繼續推進任務。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            ),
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
            section = section.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(5.5))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(1.5))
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

    section
}

fn render_peer_collab_section(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> Option<View> {
    let locale = snap.locale;
    let peer_bots: Vec<_> = snap
        .statuses
        .iter()
        .filter(|s| s.bot.id != bot.id && s.bot.archived_at_ms.is_none())
        .map(|s| (s.bot.id.clone(), s.bot.name.clone()))
        .collect();
    if peer_bots.is_empty() {
        return None;
    }

    let collab_open = sig.collab_open.get();
    let peer_preview = peer_bots
        .iter()
        .take(2)
        .map(|(_, name)| name.as_str())
        .collect::<Vec<_>>()
        .join(" · ");

    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Ask Peer Bot", "协同其他 Bot", "協同其他 Bot"),
        (!collab_open).then_some(peer_preview),
        collab_open,
        move || sig.collab_open.set(!sig.collab_open.get()),
        None,
        theme,
    ));

    if collab_open {
        let selected_peer = sig
            .peer_target_bot
            .get()
            .filter(|id| peer_bots.iter().any(|(pid, _)| pid == id))
            .unwrap_or_else(|| peer_bots[0].0.clone());
        let current_kind = sig.peer_kind.get();
        let peer_msg_val = sig.peer_message.get();

        let mut peer_picker = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for (pid, pname) in &peer_bots {
            let active = *pid == selected_peer;
            let pid_click = pid.clone();
            peer_picker = peer_picker.child(choice_pill(
                pname.as_str(),
                active,
                theme.fg,
                theme.surface_active,
                theme,
                move || sig.peer_target_bot.set(Some(pid_click.clone())),
            ));
        }

        let b_collab = bridge;
        let from_id = bot.id.clone();
        let to_id = selected_peer;
        let msg_submit = peer_msg_val.clone();

        section = section
            .child(
                view()
                    .w_full()
                    .px(px(4.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(peer_picker)
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(choice_pill(
                                locale.tr("Consult", "咨询", "諮詢"),
                                current_kind == BotPeerMessageKind::Consult,
                                theme.primary,
                                with_alpha(theme.primary, 0.14),
                                theme,
                                move || sig.peer_kind.set(BotPeerMessageKind::Consult),
                            ))
                            .child(choice_pill(
                                locale.tr("Handoff", "转交", "轉交"),
                                current_kind == BotPeerMessageKind::Handoff,
                                theme.primary,
                                with_alpha(theme.primary, 0.14),
                                theme,
                                move || sig.peer_kind.set(BotPeerMessageKind::Handoff),
                            )),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .px(px(4.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(30.0))
                            .px(px(8.0))
                            .rounded(px(9.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .justify_center()
                            .child(
                                input()
                                    .w_full()
                                    .value(peer_msg_val)
                                    .placeholder(locale.tr(
                                        "Ask or hand off a task",
                                        "输入要请对方协助或转交的内容",
                                        "輸入要請對方協助或轉交的內容",
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.primary)
                                    .text_size(px(11.5))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| sig.peer_message.set(v.to_string())),
                            ),
                    )
                    .child(pill_button(
                        locale.tr("Send", "发送", "發送"),
                        Some(icons::arrow_up()),
                        theme.primary,
                        theme.primary_hover,
                        theme.primary_fg,
                        None,
                        move || {
                            let body = msg_submit.trim().to_string();
                            if !body.is_empty() {
                                b_collab.send(BotSpaceCommand::CollaborateWithBot {
                                    from_bot_id: from_id.clone(),
                                    to_bot_id: to_id.clone(),
                                    kind: current_kind,
                                    message: body,
                                });
                                sig.peer_message.set(String::new());
                            }
                        },
                    )),
            );
    }

    Some(section)
}

fn render_collab_traces_section(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    traces: &[&vibex_core::BotRemoteDelegationRecord],
    theme: SpaceTheme,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let collapsed = sig.section_collapsed.get().contains("access_traces");
    let open = !collapsed;
    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Collaboration Traces", "跨设备协作记录", "跨裝置協作記錄"),
        Some(traces.len().to_string()),
        open,
        move || sig.toggle_section_collapsed("access_traces"),
        None,
        theme,
    ));

    if !open {
        return section;
    }

    for trace in traces {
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

        let mut row_box = view()
            .w_full()
            .px(px(6.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .gap(px(4.0))
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                text(format!("{} → {} @{instance_label}", bot.name, target_label))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(badge_pill(
                        kind_label,
                        theme.surface_subtle,
                        theme.fg_secondary,
                    ))
                    .child(badge_pill(status_label, status_bg, status_fg))
                    .child(
                        text(duration_label)
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        if let Some(summary) = detail_text {
            row_box = row_box.child(
                text(summary.to_string())
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }
        section = section.child(row_box);
    }

    section
}
