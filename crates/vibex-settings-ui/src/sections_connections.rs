//! Connections, Operator Access, and IM Channels (Beta) section renderers.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::bridge::{
    ConnectionRowStatus, ConnectionTransport, ImChannelRow, ImReplyLanguage,
    OperatorApprovalDefault, OperatorListenerState, OperatorPrincipalRow, ProvisioningPhase,
    SettingsBridge, SettingsCommand, SettingsLocale, SettingsSnapshot,
};
use crate::controls::{
    SegmentItem, anchored_menu_overlay, callout_banner, card_block, danger_btn, ghost_btn,
    icon_btn, inline_confirm_strip, muted_pill, primary_btn, secondary_btn, segmented_control,
    settings_card, status_badge, text_field, toggle_switch,
};
use crate::icons;
use crate::state::{
    ActiveSettingsModal, OPERATOR_ROLE_ADMIN_SCOPES, OPERATOR_ROLE_APPROVER_SCOPES,
    OPERATOR_ROLE_OBSERVER_SCOPES, OPERATOR_ROLE_OPERATOR_SCOPES, OperatorListenerDraft,
    OperatorTokenConfirm, OperatorTokenConfirmKind, OperatorTokenDraft, SettingsUiSignals,
};
use crate::theme::{SettingsTheme, mix_hsla, with_alpha};

fn is_highlighted(title: &str, signals: SettingsUiSignals) -> bool {
    signals.highlighted_title.get().is_some_and(|h| h == title)
}

fn format_relative_ts(ts_ms: i64, now_ms: i64, locale: SettingsLocale) -> String {
    if ts_ms <= 0 || now_ms <= 0 {
        return "—".to_string();
    }
    let delta_secs = (now_ms - ts_ms) / 1000;
    if delta_secs < 0 {
        let ahead = (-delta_secs).max(1);
        if ahead < 60 {
            return locale.tr("in <1m", "<1 分钟后", "<1 分鐘後").to_string();
        }
        let mins = ahead / 60;
        if mins < 60 {
            return match locale {
                SettingsLocale::ZhCn => format!("{mins} 分钟后"),
                SettingsLocale::ZhTw => format!("{mins} 分鐘後"),
                _ => format!("in {mins}m"),
            };
        }
        let hours = mins / 60;
        if hours < 48 {
            return match locale {
                SettingsLocale::ZhCn => format!("{hours} 小时后"),
                SettingsLocale::ZhTw => format!("{hours} 小時後"),
                _ => format!("in {hours}h"),
            };
        }
        let days = hours / 24;
        return match locale {
            SettingsLocale::ZhCn => format!("{days} 天后"),
            SettingsLocale::ZhTw => format!("{days} 天後"),
            _ => format!("in {days}d"),
        };
    }
    if delta_secs < 60 {
        return locale.tr("just now", "刚刚", "剛剛").to_string();
    }
    let mins = delta_secs / 60;
    if mins < 60 {
        return match locale {
            SettingsLocale::ZhCn => format!("{mins} 分钟前"),
            SettingsLocale::ZhTw => format!("{mins} 分鐘前"),
            _ => format!("{mins}m ago"),
        };
    }
    let hours = mins / 60;
    if hours < 48 {
        return match locale {
            SettingsLocale::ZhCn => format!("{hours} 小时前"),
            SettingsLocale::ZhTw => format!("{hours} 小時前"),
            _ => format!("{hours}h ago"),
        };
    }
    let days = hours / 24;
    match locale {
        SettingsLocale::ZhCn => format!("{days} 天前"),
        SettingsLocale::ZhTw => format!("{days} 天前"),
        _ => format!("{days}d ago"),
    }
}

// ===========================================================================
// Connections
// ===========================================================================

pub fn render_connections_section(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let conn = &snap.connections;
    let mut stack = view().w_full().flex_col().gap(px(16.0));

    // Toolbar actions
    let mut toolbar_actions = view().flex_row().items_center().flex_wrap().gap(px(8.0));

    let b_boot = bridge.clone();
    toolbar_actions = toolbar_actions.child(secondary_btn(
        loc.tr("Bootstrap SSH", "初始化 SSH", "初始化 SSH"),
        Some(icons::square_terminal()),
        false,
        true,
        30.0,
        theme,
        move || {
            signals.close_popovers();
            signals.conn_bootstrap_user.set(String::new());
            b_boot.send(SettingsCommand::ConnectionsClearBootstrap);
            signals
                .active_modal
                .set(Some(ActiveSettingsModal::ConnectionsBootstrapSsh));
        },
    ));

    if conn.wsl_supported {
        let b_wsl = bridge.clone();
        toolbar_actions = toolbar_actions.child(secondary_btn(
            loc.tr("Add WSL", "添加 WSL", "新增 WSL"),
            Some(icons::plus()),
            false,
            true,
            30.0,
            theme,
            move || {
                signals.close_popovers();
                signals.conn_wsl_selected.set(None);
                signals.conn_wsl_port.set("8765".to_string());
                b_wsl.send(SettingsCommand::ConnectionsLoadWslDistros);
                signals
                    .active_modal
                    .set(Some(ActiveSettingsModal::ConnectionsAddWsl));
            },
        ));
    }

    let b_ssh = bridge.clone();
    toolbar_actions = toolbar_actions.child(primary_btn(
        loc.tr("Add SSH", "添加 SSH", "新增 SSH"),
        Some(icons::plus()),
        false,
        30.0,
        theme,
        move || {
            signals.close_popovers();
            signals.conn_manual_host.set(String::new());
            signals.conn_selected_host.set(None);
            b_ssh.send(SettingsCommand::ConnectionsRefreshDiscovery);
            signals
                .active_modal
                .set(Some(ActiveSettingsModal::ConnectionsAddSsh));
        },
    ));

    let b_pair = bridge.clone();
    toolbar_actions = toolbar_actions.child(secondary_btn(
        loc.tr("Pair link/code", "配对链接 / 配对码", "配對連結 / 配對碼"),
        Some(icons::link()),
        false,
        true,
        30.0,
        theme,
        move || {
            signals.close_popovers();
            signals.conn_pair_entry.set(String::new());
            signals.conn_pair_server.set(String::new());
            b_pair.send(SettingsCommand::ConnectionsClosePairingDialog);
            signals
                .active_modal
                .set(Some(ActiveSettingsModal::ConnectionsPairLink));
        },
    ));

    let mut top_body = view().w_full().flex_col().gap(px(12.0));
    top_body = top_body.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w(px(200.0))
                    .child(
                        text(loc.tr("Remote runtimes", "远程运行时", "遠端執行階段"))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(loc.tr(
                            "Connect over SSH, WSL, or a direct pairing link to run agents on remote machines.",
                            "通过 SSH、WSL 或直连配对链接连接到远程机器运行 Agent。",
                            "透過 SSH、WSL 或直連配對連結連線至遠端機器執行 Agent。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(toolbar_actions),
    );

    if let Some(ssh_prov) = &conn.active_ssh_provisioning {
        let accent = match ssh_prov.status {
            ProvisioningPhase::Failed => theme.danger,
            ProvisioningPhase::Ready => theme.success,
            ProvisioningPhase::Cancelled | ProvisioningPhase::Cancelling => theme.warning,
            ProvisioningPhase::Pending | ProvisioningPhase::Running => theme.primary,
        };
        let step_text = format!(
            "{} · {}/{} — {}",
            ssh_prov.profile_name,
            ssh_prov.step_index.min(ssh_prov.total_steps),
            ssh_prov.total_steps.max(1),
            ssh_prov.step_label
        );
        let b_open = bridge.clone();
        let pid = ssh_prov.profile_id.clone();
        top_body = top_body.child(callout_banner(
            icons::network(),
            step_text,
            accent,
            Some(secondary_btn(
                loc.tr("Open progress", "查看进度", "檢視進度"),
                None,
                false,
                true,
                26.0,
                theme,
                move || b_open.send(SettingsCommand::ConnectionsOpenSshProgress(pid.clone())),
            )),
            theme,
        ));
    }

    for pending in &conn.pending_ssh_setups {
        let b_resume = bridge.clone();
        let pid = pending.profile_id.clone();
        top_body = top_body.child(callout_banner(
            icons::alert_triangle(),
            format!("{} — {}", pending.display_name, pending.detail),
            theme.warning,
            Some(primary_btn(
                loc.tr("Resume setup", "继续部署", "繼續部署"),
                None,
                false,
                26.0,
                theme,
                move || {
                    b_resume.send(SettingsCommand::ConnectionsResumeSshProvisioning(
                        pid.clone(),
                    ));
                },
            )),
            theme,
        ));
    }

    if let Some(wsl_prov) = &conn.active_wsl_provisioning {
        let accent = match wsl_prov.status {
            ProvisioningPhase::Failed => theme.danger,
            ProvisioningPhase::Ready => theme.success,
            ProvisioningPhase::Cancelled | ProvisioningPhase::Cancelling => theme.warning,
            ProvisioningPhase::Pending | ProvisioningPhase::Running => theme.primary,
        };
        let msg = format!(
            "WSL {} (:{}) · {}/{} — {}",
            wsl_prov.distro,
            wsl_prov.port,
            wsl_prov.step_index.min(wsl_prov.total_steps),
            wsl_prov.total_steps.max(1),
            wsl_prov.step_label
        );
        let b_open = bridge.clone();
        top_body = top_body.child(callout_banner(
            icons::square_terminal(),
            msg,
            accent,
            Some(secondary_btn(
                loc.tr("Open progress", "查看进度", "檢視進度"),
                None,
                false,
                true,
                26.0,
                theme,
                move || b_open.send(SettingsCommand::ConnectionsOpenWslProgress),
            )),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        None,
        None,
        None,
        vec![card_block(
            top_body.into_element(),
            is_highlighted(
                loc.tr("Remote runtimes", "远程运行时", "遠端執行階段"),
                signals,
            ),
            theme,
        )],
        theme,
    ));

    // Connections list
    let open_menu_id = signals.conn_open_row_menu.get();
    let list_items: Vec<AnyElement> = if conn.rows.is_empty() {
        vec![card_block(
            view()
                .w_full()
                .py(px(16.0))
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::network())
                        .size(px(20.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(loc.tr(
                        "No remote runtimes yet",
                        "尚未配置远程运行时",
                        "尚未設定遠端執行階段",
                    ))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(
                    text(loc.tr(
                        "Add an SSH host, connect WSL, or enter a pairing code to get started.",
                        "添加 SSH 主机、连接 WSL 或输入配对码即可开始使用。",
                        "新增 SSH 主機、連線 WSL 或輸入配對碼即可開始使用。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
            false,
            theme,
        )]
    } else {
        conn.rows
            .iter()
            .map(|row| {
                let transport_label = match row.transport {
                    ConnectionTransport::Ssh => "SSH",
                    ConnectionTransport::Wsl => "WSL",
                    ConnectionTransport::Direct => loc.tr("Direct", "直连", "直連"),
                };
                let (status_label, status_color) = match row.status {
                    ConnectionRowStatus::Connected => {
                        (loc.tr("Connected", "已连接", "已連線"), theme.success)
                    }
                    ConnectionRowStatus::Connecting => {
                        (loc.tr("Connecting", "连接中", "連線中"), theme.primary)
                    }
                    ConnectionRowStatus::NeedsAttention => {
                        (loc.tr("Needs attention", "需处理", "需處理"), theme.warning)
                    }
                    ConnectionRowStatus::Offline => {
                        (loc.tr("Offline", "离线", "離線"), theme.fg_muted)
                    }
                };

                let endpoint_meta = match row.transport {
                    ConnectionTransport::Ssh => {
                        let target = if row.user.is_empty() {
                            format!("{}:{}", row.host, row.port)
                        } else {
                            format!("{}@{}:{}", row.user, row.host, row.port)
                        };
                        if let Some(ver) = &row.version {
                            format!("{target} · v{ver}")
                        } else {
                            target
                        }
                    }
                    ConnectionTransport::Wsl => {
                        let base = format!("WSL · 127.0.0.1:{}", row.port);
                        if let Some(ver) = &row.version {
                            format!("{base} · v{ver}")
                        } else {
                            base
                        }
                    }
                    ConnectionTransport::Direct => {
                        let base = format!("{}:{}", row.host, row.port);
                        if let Some(ver) = &row.version {
                            format!("{base} · v{ver}")
                        } else {
                            base
                        }
                    }
                };

                let primary_action = if row.wsl_provisioning {
                    let b = bridge.clone();
                    secondary_btn(
                        loc.tr("Progress", "查看进度", "檢視進度"),
                        None,
                        false,
                        true,
                        28.0,
                        theme,
                        move || b.send(SettingsCommand::ConnectionsOpenWslProgress),
                    )
                } else if row.ssh_operation.is_some() {
                    let b = bridge.clone();
                    let pid = row.id.clone();
                    secondary_btn(
                        loc.tr("Progress", "查看进度", "檢視進度"),
                        None,
                        false,
                        true,
                        28.0,
                        theme,
                        move || b.send(SettingsCommand::ConnectionsOpenSshProgress(pid.clone())),
                    )
                } else {
                    match row.status {
                        ConnectionRowStatus::Connected => {
                            let b = bridge.clone();
                            let id = row.id.clone();
                            let tr = row.transport;
                            secondary_btn(
                                loc.tr("Disconnect", "断开连接", "中斷連線"),
                                None,
                                row.ssh_maintenance_busy,
                                true,
                                28.0,
                                theme,
                                move || {
                                    b.send(SettingsCommand::ConnectionsDisconnect {
                                        id: id.clone(),
                                        transport: tr,
                                    });
                                },
                            )
                        }
                        ConnectionRowStatus::Connecting => {
                            let b = bridge.clone();
                            let id = row.id.clone();
                            let tr = row.transport;
                            secondary_btn(
                                loc.tr("Cancel", "取消", "取消"),
                                None,
                                false,
                                true,
                                28.0,
                                theme,
                                move || {
                                    b.send(SettingsCommand::ConnectionsDisconnect {
                                        id: id.clone(),
                                        transport: tr,
                                    });
                                },
                            )
                        }
                        ConnectionRowStatus::Offline | ConnectionRowStatus::NeedsAttention => {
                            let b = bridge.clone();
                            let id = row.id.clone();
                            let tr = row.transport;
                            primary_btn(
                                loc.tr("Connect", "连接", "連線"),
                                None,
                                row.ssh_maintenance_busy,
                                28.0,
                                theme,
                                move || {
                                    b.send(SettingsCommand::ConnectionsConnectOrReconnect {
                                        id: id.clone(),
                                        transport: tr,
                                    });
                                },
                            )
                        }
                    }
                };

                let is_menu_open = open_menu_id.as_deref() == Some(row.id.as_str());
                let row_id_toggle = row.id.clone();
                let menu_anchor = element_ref();
                let menu_trigger =
                    view()
                        .element_ref(&menu_anchor)
                        .flex_shrink_0()
                        .child(icon_btn(
                            icons::more_horizontal(),
                            28.0,
                            14.0,
                            theme.fg_secondary,
                            false,
                            theme,
                            move || {
                                let cur = signals.conn_open_row_menu.get();
                                if cur.as_deref() == Some(row_id_toggle.as_str()) {
                                    signals.conn_open_row_menu.set(None);
                                } else {
                                    signals.close_popovers();
                                    signals.conn_open_row_menu.set(Some(row_id_toggle.clone()));
                                }
                            },
                        ));

                let mut menu_box = view().flex_shrink_0().child(menu_trigger);
                if is_menu_open {
                    let mut menu_items = view().w_full().flex_col().gap(px(2.0));

                    if row.transport == ConnectionTransport::Ssh {
                        let b = bridge.clone();
                        let pid = row.id.clone();
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr("Edit SSH profile", "编辑 SSH 配置", "編輯 SSH 設定"),
                            icons::pencil(),
                            false,
                            row.ssh_maintenance_busy,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                b.send(SettingsCommand::ConnectionsOpenEditSsh(pid.clone()));
                            },
                        ));
                    }

                    {
                        let b = bridge.clone();
                        let id = row.id.clone();
                        let tr = row.transport;
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr("Reconnect", "重新连接", "重新連線"),
                            icons::refresh(),
                            false,
                            row.ssh_maintenance_busy,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                b.send(SettingsCommand::ConnectionsConnectOrReconnect {
                                    id: id.clone(),
                                    transport: tr,
                                });
                            },
                        ));
                    }

                    if row.transport == ConnectionTransport::Ssh {
                        let b_upd = bridge.clone();
                        let pid_upd = row.id.clone();
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr("Update runtime", "更新远程运行时", "更新遠端執行階段"),
                            icons::download(),
                            false,
                            row.ssh_maintenance_busy,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                b_upd.send(SettingsCommand::ConnectionsUpdateSshRuntime(
                                    pid_upd.clone(),
                                ));
                            },
                        ));

                        let b_log = bridge.clone();
                        let pid_log = row.id.clone();
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr("View server log", "查看服务端日志", "檢視伺服器日誌"),
                            icons::square_terminal(),
                            false,
                            false,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                b_log.send(SettingsCommand::ConnectionsRequestSshLog(
                                    pid_log.clone(),
                                ));
                            },
                        ));

                        let pid_un = row.id.clone();
                        let name_un = row.name.clone();
                        let adopted = row.uses_adopted_home;
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr(
                                "Uninstall runtime",
                                "卸载远程运行时",
                                "解除安裝遠端執行階段",
                            ),
                            icons::trash(),
                            true,
                            row.ssh_maintenance_busy,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                signals.conn_uninstall_remove_home.set(false);
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ConnectionsConfirmUninstall {
                                        profile_id: pid_un.clone(),
                                        name: name_un.clone(),
                                        uses_adopted_home: adopted,
                                    },
                                ));
                            },
                        ));
                    }

                    {
                        let id_rm = row.id.clone();
                        let name_rm = row.name.clone();
                        let tr_rm = row.transport;
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr("Remove", "移除", "移除"),
                            icons::x_mark(),
                            true,
                            false,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ConnectionsConfirmRemove {
                                        id: id_rm.clone(),
                                        name: name_rm.clone(),
                                        transport: tr_rm,
                                    },
                                ));
                            },
                        ));
                    }

                    menu_box = menu_box.child(anchored_menu_overlay(
                        &menu_anchor,
                        184.0,
                        theme,
                        move || signals.conn_open_row_menu.set(None),
                        menu_items.into_element(),
                    ));
                }

                let mut info_col = view()
                    .flex_col()
                    .gap(px(3.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                text(row.name.clone())
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(muted_pill(transport_label, true, theme))
                            .child(status_badge(status_label, status_color)),
                    )
                    .child(
                        text(endpoint_meta)
                            .text_size(px(11.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    );

                if let Some(op) = &row.ssh_operation {
                    info_col = info_col.child(
                        text(op.clone())
                            .text_size(px(11.0))
                            .text_color(theme.primary)
                            .truncate(),
                    );
                }

                card_block(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(info_col)
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(primary_action)
                                .child(menu_box),
                        )
                        .into_element(),
                    false,
                    theme,
                )
            })
            .collect()
    };

    stack = stack.child(settings_card(
        Some(loc.tr("Configured connections", "已配置的连接", "已設定的連線")),
        None,
        None,
        list_items,
        theme,
    ));

    if let Some(log) = &conn.ssh_log
        && !conn.ssh_progress_dialog_open
    {
        let b_close = bridge.clone();
        let b_copy = bridge.clone();
        let copy_text = log.text.clone();
        let log_block = view()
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
                        text(loc.tr("Remote server log", "远程服务端日志", "遠端伺服器日誌"))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(secondary_btn(
                                loc.tr("Copy", "复制", "複製"),
                                Some(icons::copy()),
                                copy_text.is_empty(),
                                true,
                                26.0,
                                theme,
                                move || {
                                    b_copy.send(SettingsCommand::CopyToClipboard {
                                        text: copy_text.clone(),
                                        notice: None,
                                    });
                                },
                            ))
                            .child(icon_btn(
                                icons::x_mark(),
                                26.0,
                                12.0,
                                theme.fg_muted,
                                false,
                                theme,
                                move || b_close.send(SettingsCommand::ConnectionsCloseSshLog),
                            )),
                    ),
            )
            .child(if log.loading {
                text(loc.tr(
                    "Loading server.log…",
                    "正在加载 server.log…",
                    "正在載入 server.log…",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .into_element()
            } else if let Some(err) = &log.error {
                callout_banner(
                    icons::alert_triangle(),
                    err.clone(),
                    theme.danger,
                    None,
                    theme,
                )
            } else {
                scroll()
                    .w_full()
                    .max_h(px(220.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.field_bg(false))
                    .child(
                        text(if log.text.is_empty() {
                            loc.tr("(empty log)", "（日志为空）", "（日誌為空）")
                                .to_string()
                        } else {
                            log.text.clone()
                        })
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary),
                    )
                    .into_element()
            });

        stack = stack.child(settings_card(
            None,
            None,
            None,
            vec![card_block(log_block.into_element(), false, theme)],
            theme,
        ));
    }

    stack.into_element()
}

// ===========================================================================
// Operator Access
// ===========================================================================

struct ScopeSpec {
    id: &'static str,
    label_en: &'static str,
    label_zh_cn: &'static str,
    label_zh_tw: &'static str,
    high_risk: bool,
}

struct ScopeGroupSpec {
    title_en: &'static str,
    title_zh_cn: &'static str,
    title_zh_tw: &'static str,
    scopes: &'static [ScopeSpec],
}

const OPERATOR_SCOPE_GROUPS: &[ScopeGroupSpec] = &[
    ScopeGroupSpec {
        title_en: "Sessions & turns",
        title_zh_cn: "会话与对话轮次",
        title_zh_tw: "工作階段與對話輪次",
        scopes: &[
            ScopeSpec {
                id: "sessions.read",
                label_en: "Read sessions",
                label_zh_cn: "读取会话",
                label_zh_tw: "讀取工作階段",
                high_risk: false,
            },
            ScopeSpec {
                id: "sessions.write",
                label_en: "Create sessions",
                label_zh_cn: "创建会话",
                label_zh_tw: "建立工作階段",
                high_risk: false,
            },
            ScopeSpec {
                id: "sessions.manage",
                label_en: "Manage sessions",
                label_zh_cn: "管理会话",
                label_zh_tw: "管理工作階段",
                high_risk: false,
            },
            ScopeSpec {
                id: "sessions.prompt",
                label_en: "Send prompts",
                label_zh_cn: "发送消息",
                label_zh_tw: "傳送訊息",
                high_risk: false,
            },
            ScopeSpec {
                id: "sessions.interrupt",
                label_en: "Interrupt turns",
                label_zh_cn: "中断生成",
                label_zh_tw: "中斷生成",
                high_risk: false,
            },
            ScopeSpec {
                id: "runtime.select",
                label_en: "Select runtime",
                label_zh_cn: "选择运行时",
                label_zh_tw: "選擇執行階段",
                high_risk: false,
            },
            ScopeSpec {
                id: "sessions.delete",
                label_en: "Delete sessions",
                label_zh_cn: "删除会话",
                label_zh_tw: "刪除工作階段",
                high_risk: true,
            },
        ],
    },
    ScopeGroupSpec {
        title_en: "Approvals & team collaboration",
        title_zh_cn: "审批与团队协作",
        title_zh_tw: "核准與團隊協作",
        scopes: &[
            ScopeSpec {
                id: "approvals.read",
                label_en: "Read approvals",
                label_zh_cn: "查看审批",
                label_zh_tw: "檢視核准",
                high_risk: false,
            },
            ScopeSpec {
                id: "approvals.resolve",
                label_en: "Resolve approvals",
                label_zh_cn: "处理审批",
                label_zh_tw: "處理核准",
                high_risk: false,
            },
            ScopeSpec {
                id: "team.read",
                label_en: "Read team state",
                label_zh_cn: "读取团队状态",
                label_zh_tw: "讀取團隊狀態",
                high_risk: false,
            },
            ScopeSpec {
                id: "delegation.manage",
                label_en: "Manage delegations",
                label_zh_cn: "管理委派任务",
                label_zh_tw: "管理委派任務",
                high_risk: false,
            },
        ],
    },
    ScopeGroupSpec {
        title_en: "Workspaces, files & Git",
        title_zh_cn: "工作区、文件与 Git",
        title_zh_tw: "工作區、檔案與 Git",
        scopes: &[
            ScopeSpec {
                id: "workbench.read",
                label_en: "Read workbench",
                label_zh_cn: "读取工作区",
                label_zh_tw: "讀取工作區",
                high_risk: false,
            },
            ScopeSpec {
                id: "files.write",
                label_en: "Write files",
                label_zh_cn: "修改文件",
                label_zh_tw: "修改檔案",
                high_risk: true,
            },
            ScopeSpec {
                id: "git.write",
                label_en: "Git write operations",
                label_zh_cn: "Git 写入操作",
                label_zh_tw: "Git 寫入操作",
                high_risk: true,
            },
        ],
    },
    ScopeGroupSpec {
        title_en: "Automation & scheduled tasks",
        title_zh_cn: "自动化与定时任务",
        title_zh_tw: "自動化與排程任務",
        scopes: &[
            ScopeSpec {
                id: "scheduled.manage",
                label_en: "Manage scheduled tasks",
                label_zh_cn: "管理定时任务",
                label_zh_tw: "管理排程任務",
                high_risk: false,
            },
            ScopeSpec {
                id: "automation.manage",
                label_en: "Manage automation",
                label_zh_cn: "管理自动化",
                label_zh_tw: "管理自動化",
                high_risk: false,
            },
        ],
    },
    ScopeGroupSpec {
        title_en: "Providers & Agents",
        title_zh_cn: "模型源与 Agent 管理",
        title_zh_tw: "模型來源與 Agent 管理",
        scopes: &[
            ScopeSpec {
                id: "providers.manage",
                label_en: "Manage providers",
                label_zh_cn: "管理模型源",
                label_zh_tw: "管理模型來源",
                high_risk: true,
            },
            ScopeSpec {
                id: "agents.manage",
                label_en: "Manage agents",
                label_zh_cn: "管理 Agent",
                label_zh_tw: "管理 Agent",
                high_risk: true,
            },
            ScopeSpec {
                id: "operator.admin",
                label_en: "Operator admin",
                label_zh_cn: "接入管理员",
                label_zh_tw: "接入管理員",
                high_risk: true,
            },
            ScopeSpec {
                id: "remote.manage",
                label_en: "Manage remote runtimes",
                label_zh_cn: "管理远程运行时",
                label_zh_tw: "管理遠端執行階段",
                high_risk: true,
            },
            ScopeSpec {
                id: "terminals.manage",
                label_en: "Manage terminals",
                label_zh_cn: "管理终端",
                label_zh_tw: "管理終端機",
                high_risk: true,
            },
            ScopeSpec {
                id: "im.manage",
                label_en: "Manage IM channels",
                label_zh_cn: "管理消息渠道",
                label_zh_tw: "管理訊息管道",
                high_risk: true,
            },
            ScopeSpec {
                id: "projects.manage",
                label_en: "Manage projects",
                label_zh_cn: "管理项目",
                label_zh_tw: "管理專案",
                high_risk: true,
            },
            ScopeSpec {
                id: "resources.manage",
                label_en: "Manage resources",
                label_zh_cn: "管理资源",
                label_zh_tw: "管理資源",
                high_risk: true,
            },
            ScopeSpec {
                id: "system.manage",
                label_en: "Manage system",
                label_zh_cn: "管理系统",
                label_zh_tw: "管理系統",
                high_risk: true,
            },
        ],
    },
    ScopeGroupSpec {
        title_en: "Events & usage",
        title_zh_cn: "事件与用量",
        title_zh_tw: "事件與用量",
        scopes: &[
            ScopeSpec {
                id: "events.read",
                label_en: "Read event stream",
                label_zh_cn: "读取事件流",
                label_zh_tw: "讀取事件串流",
                high_risk: false,
            },
            ScopeSpec {
                id: "usage.read",
                label_en: "Read usage metrics",
                label_zh_cn: "读取用量统计",
                label_zh_tw: "讀取用量統計",
                high_risk: false,
            },
        ],
    },
];

fn mcp_config_snippet(mcp_endpoint: &str, token: &str) -> String {
    format!(
        "{{\n  \"mcpServers\": {{\n    \"vibex\": {{\n      \"type\": \"streamable-http\",\n      \"url\": \"{mcp_endpoint}\",\n      \"headers\": {{\n        \"Authorization\": \"Bearer {token}\"\n      }}\n    }}\n  }}\n}}"
    )
}

pub fn render_operator_access_section(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let op = &snap.operator_access;

    if !op.has_backend {
        return settings_card(
            None,
            None,
            None,
            vec![card_block(
                callout_banner(
                    icons::key_round(),
                    loc.tr(
                        "Connect a Vibex runtime to configure External control tokens and MCP/HTTP endpoints.",
                        "连接 Vibex 运行时后即可配置外部控制令牌和 MCP/HTTP 接口。",
                        "連線 Vibex 執行階段後即可設定外部控制權杖與 MCP/HTTP 端點。",
                    ),
                    theme.primary,
                    None,
                    theme,
                ),
                false,
                theme,
            )],
            theme,
        )
        .into_element();
    }

    let mut stack = view().w_full().flex_col().gap(px(16.0));

    let (state_label, state_color) = match op.listener_state {
        OperatorListenerState::Running => (loc.tr("Running", "运行中", "執行中"), theme.success),
        OperatorListenerState::Error => (loc.tr("Error", "异常", "錯誤"), theme.danger),
        OperatorListenerState::Stopped => (loc.tr("Stopped", "已停止", "已停止"), theme.fg_muted),
    };

    let b_ref = bridge.clone();
    stack = stack.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(status_badge(state_label, state_color))
                    .child(
                        text(if op.endpoint_url.is_empty() {
                            format!("http://{}:{}", op.bind_address, op.port)
                        } else {
                            op.endpoint_url.clone()
                        })
                        .text_size(px(12.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(secondary_btn(
                loc.tr("Refresh", "刷新", "重新整理"),
                Some(icons::refresh()),
                op.loading,
                false,
                28.0,
                theme,
                move || b_ref.send(SettingsCommand::OperatorRefresh),
            )),
    );

    if let Some(err) = op.error.as_ref().or(op.listener_error.as_ref()) {
        stack = stack.child(callout_banner(
            icons::alert_triangle(),
            err.clone(),
            theme.danger,
            None,
            theme,
        ));
    }

    if let Some(banner) = &op.issued_banner {
        let b_copy_tok = bridge.clone();
        let tok_copy = banner.secret.clone();
        let b_copy_mcp = bridge.clone();
        let mcp_json = mcp_config_snippet(&banner.mcp_endpoint, &banner.secret);
        let b_dismiss = bridge.clone();
        let heading = if banner.is_rotation {
            format!(
                "{} · {}",
                loc.tr("Rotated token", "已轮换令牌", "已輪換權杖"),
                banner.principal_name
            )
        } else {
            format!(
                "{} · {}",
                loc.tr("New token issued", "新令牌已签发", "已簽發新權杖"),
                banner.principal_name
            )
        };
        let notice_tok = loc
            .tr("Token copied", "已复制令牌", "已複製權杖")
            .to_string();
        let notice_mcp = loc
            .tr("MCP JSON copied", "已复制 MCP 配置", "已複製 MCP 設定")
            .to_string();

        let banner_card = view()
            .w_full()
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(theme.tinted_surface(theme.success))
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
                        text(heading)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(icon_btn(
                        icons::x_mark(),
                        26.0,
                        12.0,
                        theme.fg_muted,
                        false,
                        theme,
                        move || b_dismiss.send(SettingsCommand::OperatorDismissIssuedBanner),
                    )),
            )
            .child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.field_bg(false))
                    .child(
                        text(banner.secret.clone())
                            .text_size(px(11.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(primary_btn(
                        loc.tr("Copy token", "复制令牌", "複製權杖"),
                        Some(icons::copy()),
                        false,
                        28.0,
                        theme,
                        move || {
                            b_copy_tok.send(SettingsCommand::CopyToClipboard {
                                text: tok_copy.clone(),
                                notice: Some(notice_tok.clone()),
                            });
                        },
                    ))
                    .child(secondary_btn(
                        loc.tr("Copy MCP JSON", "复制 MCP JSON", "複製 MCP JSON"),
                        Some(icons::copy()),
                        false,
                        true,
                        28.0,
                        theme,
                        move || {
                            b_copy_mcp.send(SettingsCommand::CopyToClipboard {
                                text: mcp_json.clone(),
                                notice: Some(notice_mcp.clone()),
                            });
                        },
                    )),
            );

        stack = stack.child(banner_card);
    }

    // 1. Access Tokens card
    let create_open = signals.op_create_open.get();
    let header_action = if create_open {
        ghost_btn(
            loc.tr("Cancel", "取消", "取消"),
            None,
            false,
            false,
            26.0,
            theme,
            move || signals.op_create_open.set(false),
        )
    } else {
        primary_btn(
            loc.tr("New token", "新建令牌", "新增權杖"),
            Some(icons::plus()),
            false,
            26.0,
            theme,
            move || {
                signals.close_popovers();
                signals.op_draft.set(OperatorTokenDraft::default());
                signals.op_create_open.set(true);
            },
        )
    };

    let mut token_rows: Vec<AnyElement> = Vec::new();
    if create_open {
        token_rows.push(card_block(
            render_operator_token_form(snap, signals, bridge, theme),
            false,
            theme,
        ));
    }

    let open_row_menu = signals.op_open_row_menu.get();
    let confirm_state = signals.op_confirm.get();

    if op.principals.is_empty() && !create_open {
        token_rows.push(card_block(
            text(loc.tr(
                "No access tokens created yet. Issue a scoped token to connect MCP clients or automation scripts.",
                "尚未创建访问令牌。签发限定权限的令牌即可接入 MCP 客户端或自动化脚本。",
                "尚未建立存取權杖。簽發限定權限的權杖即可接入 MCP 用戶端或自動化腳本。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
            false,
            theme,
        ));
    } else {
        for principal in &op.principals {
            token_rows.push(card_block(
                render_operator_principal_row(
                    principal,
                    snap.now_ms,
                    loc,
                    open_row_menu.as_deref(),
                    confirm_state.as_ref(),
                    op.busy_principal_id.as_deref(),
                    signals,
                    bridge,
                    theme,
                ),
                false,
                theme,
            ));
        }
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Access tokens", "访问令牌", "存取權杖")),
        Some(loc.tr(
            "Issue least-privilege bearer tokens for MCP clients and HTTP operators.",
            "为 MCP 客户端和 HTTP 调用方签发最小权限 Bearer 令牌。",
            "為 MCP 用戶端與 HTTP 呼叫端簽發最小權限 Bearer 權杖。",
        )),
        Some(header_action),
        token_rows,
        theme,
    ));

    // 2. Listener configuration card
    stack = stack.child(render_operator_listener_card(snap, signals, bridge, theme));

    // 3. Recent activity card (up to 50 audit rows)
    let audit_items: Vec<AnyElement> = if op.audit.is_empty() {
        vec![card_block(
            text(loc.tr(
                "No recent operator activity recorded.",
                "暂无近期外部接入记录。",
                "暫無近期外部接入記錄。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
            false,
            theme,
        )]
    } else {
        op.audit
            .iter()
            .take(50)
            .map(|entry| {
                let outcome_color = match entry.outcome.as_str() {
                    "ok" | "allowed" | "success" => theme.success,
                    "denied" | "error" | "failed" | "rate_limited" => theme.danger,
                    _ => theme.fg_muted,
                };
                let mut left = view()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                text(entry.principal_name.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(muted_pill(entry.action.clone(), true, theme))
                            .child(status_badge(entry.outcome.clone(), outcome_color)),
                    );
                if let Some(detail) = &entry.detail
                    && !detail.trim().is_empty()
                {
                    left = left.child(
                        text(detail.clone())
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    );
                }

                card_block(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(left)
                        .child(
                            text(format_relative_ts(entry.timestamp_ms, snap.now_ms, loc))
                                .text_size(px(11.0))
                                .tabular_nums()
                                .text_color(theme.fg_muted)
                                .flex_shrink_0(),
                        )
                        .into_element(),
                    false,
                    theme,
                )
            })
            .collect()
    };

    stack = stack.child(settings_card(
        Some(loc.tr("Recent activity", "近期活动", "近期活動")),
        None,
        None,
        audit_items,
        theme,
    ));

    stack.into_element()
}

fn render_operator_token_form(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let draft = signals.op_draft.get();
    let is_editing = draft.editing_principal_id.is_some();

    let mut form = view().w_full().flex_col().gap(px(12.0));

    form = form.child(
        text(if is_editing {
            loc.tr("Edit access token", "编辑访问令牌", "編輯存取權杖")
        } else {
            loc.tr("Issue new access token", "签发新访问令牌", "簽發新存取權杖")
        })
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg),
    );

    let mut name_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .min_w(px(200.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(loc.tr("Token name", "令牌名称", "權杖名稱"))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                )
                .child(text_field(
                    draft.name.clone(),
                    loc.tr(
                        "e.g. Claude Desktop MCP",
                        "例如 Claude Desktop MCP",
                        "例如 Claude Desktop MCP",
                    ),
                    false,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        let mut d = signals.op_draft.get();
                        d.name = v;
                        signals.op_draft.set(d);
                    },
                )),
        );

    if !is_editing {
        name_row = name_row.child(
            view()
                .w(px(160.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(loc.tr(
                        "TTL (hours, empty = never)",
                        "有效期（小时，留空永久）",
                        "有效期（小時，留空永久）",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                )
                .child(text_field(
                    draft.ttl_hours_str.clone(),
                    "720",
                    true,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        let mut d = signals.op_draft.get();
                        d.ttl_hours_str = v;
                        signals.op_draft.set(d);
                    },
                )),
        );
    }
    form = form.child(name_row);

    let presets: [(&str, &[&str]); 4] = [
        (
            loc.tr("Observer", "只读观察者", "唯讀觀察者"),
            OPERATOR_ROLE_OBSERVER_SCOPES,
        ),
        (
            loc.tr("Operator", "标准操作员", "標準操作員"),
            OPERATOR_ROLE_OPERATOR_SCOPES,
        ),
        (
            loc.tr("Approver", "审批员", "核准員"),
            OPERATOR_ROLE_APPROVER_SCOPES,
        ),
        (
            loc.tr("Admin", "管理员", "管理員"),
            OPERATOR_ROLE_ADMIN_SCOPES,
        ),
    ];
    let mut preset_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            text(loc.tr("Role preset:", "权限预设：", "權限預設："))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    for (label, scopes) in presets {
        let is_exact =
            draft.scopes.len() == scopes.len() && scopes.iter().all(|s| draft.scopes.contains(*s));
        preset_row = preset_row.child(ghost_btn(
            label,
            None,
            is_exact,
            false,
            26.0,
            theme,
            move || {
                let mut d = signals.op_draft.get();
                d.scopes = scopes.iter().map(|s| (*s).to_string()).collect();
                signals.op_draft.set(d);
            },
        ));
    }
    form = form.child(preset_row);

    let scopes_expanded = draft.scopes_expanded;
    let scope_count = draft.scopes.len();
    let scopes_label = loc.tr_fmt(
        "Permissions ({count}/27)",
        "细粒度权限（{count}/27）",
        "細粒度權限（{count}/27）",
        &[("count", scope_count.to_string())],
    );
    form = form.child(ghost_btn(
        scopes_label,
        Some(if scopes_expanded {
            icons::chevron_up()
        } else {
            icons::chevron_down()
        }),
        scopes_expanded,
        false,
        28.0,
        theme,
        move || {
            let mut d = signals.op_draft.get();
            d.scopes_expanded = !d.scopes_expanded;
            signals.op_draft.set(d);
        },
    ));

    if scopes_expanded {
        let mut matrix = view()
            .w_full()
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(theme.nested_tile_bg())
            .flex_col()
            .gap(px(10.0));

        for group in OPERATOR_SCOPE_GROUPS {
            let mut chips = view()
                .w_full()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0));
            for spec in group.scopes {
                let active = draft.scopes.contains(spec.id);
                let sid = spec.id.to_string();
                let chip_bg = if active {
                    if spec.high_risk {
                        theme.tinted_surface(theme.danger)
                    } else {
                        theme.tinted_surface(theme.primary)
                    }
                } else {
                    theme.surface_card
                };
                let chip_fg = if active {
                    if spec.high_risk {
                        theme.danger
                    } else {
                        theme.primary
                    }
                } else {
                    theme.fg_secondary
                };
                let hover_bg = mix_hsla(chip_bg, theme.fg, 0.06);

                let mut chip = button()
                    .on_press(move || {
                        let mut d = signals.op_draft.get();
                        if d.scopes.contains(&sid) {
                            d.scopes.remove(&sid);
                        } else {
                            d.scopes.insert(sid.clone());
                        }
                        signals.op_draft.set(d);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .bg(chip_bg)
                    .hover(move |s| s.bg(hover_bg))
                    .child(
                        text(loc.tr(spec.label_en, spec.label_zh_cn, spec.label_zh_tw))
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(chip_fg),
                    );
                if spec.high_risk {
                    chip = chip.child(status_badge(
                        loc.tr("High risk", "高风险", "高風險"),
                        theme.danger,
                    ));
                }
                chips = chips.child(chip);
            }

            matrix = matrix.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        text(loc.tr(group.title_en, group.title_zh_cn, group.title_zh_tw))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_muted),
                    )
                    .child(chips),
            );
        }
        form = form.child(matrix);
    }

    let policy_idx = match draft.default_approval_policy {
        None => 0,
        Some(OperatorApprovalDefault::Allow) => 1,
        Some(OperatorApprovalDefault::Ask) => 2,
        Some(OperatorApprovalDefault::Deny) => 3,
    };
    form = form.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.0))
            .child(
                text(loc.tr("Default approval policy", "默认审批策略", "預設核准策略"))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
            )
            .child(segmented_control(
                vec![
                    SegmentItem::text(loc.tr("Inherit", "继承默认", "繼承預設")),
                    SegmentItem::text(loc.tr("Allow", "允许", "允許")),
                    SegmentItem::text(loc.tr("Ask", "询问", "詢問")),
                    SegmentItem::text(loc.tr("Deny", "拒绝", "拒絕")),
                ],
                policy_idx,
                true,
                28.0,
                false,
                theme,
                move |idx| {
                    let mut d = signals.op_draft.get();
                    d.default_approval_policy = match idx {
                        1 => Some(OperatorApprovalDefault::Allow),
                        2 => Some(OperatorApprovalDefault::Ask),
                        3 => Some(OperatorApprovalDefault::Deny),
                        _ => None,
                    };
                    signals.op_draft.set(d);
                },
            )),
    );

    form = form.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(180.0))
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(loc.tr(
                            "Allowed workspaces (CSV)",
                            "允许的工作区（逗号分隔）",
                            "允許的工作區（逗號分隔）",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                    )
                    .child(text_field(
                        draft.allowed_workspaces_csv.clone(),
                        loc.tr("All workspaces", "全部工作区", "全部工作區"),
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            let mut d = signals.op_draft.get();
                            d.allowed_workspaces_csv = v;
                            signals.op_draft.set(d);
                        },
                    )),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(loc.tr(
                            "Allowed agents (CSV)",
                            "允许的 Agent（逗号分隔）",
                            "允許的 Agent（逗號分隔）",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                    )
                    .child(text_field(
                        draft.allowed_agents_csv.clone(),
                        loc.tr("All agents", "全部 Agent", "全部 Agent"),
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            let mut d = signals.op_draft.get();
                            d.allowed_agents_csv = v;
                            signals.op_draft.set(d);
                        },
                    )),
            )
            .child(
                view()
                    .w(px(130.0))
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(loc.tr("Rate limit / min", "速率限制 / 分钟", "速率限制 / 分鐘"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                    )
                    .child(text_field(
                        draft.rate_limit_str.clone(),
                        loc.tr("Default", "默认", "預設"),
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            let mut d = signals.op_draft.get();
                            d.rate_limit_str = v;
                            signals.op_draft.set(d);
                        },
                    )),
            ),
    );

    let can_submit = !draft.name.trim().is_empty()
        && !draft.scopes.is_empty()
        && !snap.operator_access.issuing_token;
    let b_submit = bridge.clone();
    form = form.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                false,
                true,
                28.0,
                theme,
                move || signals.op_create_open.set(false),
            ))
            .child(primary_btn(
                if is_editing {
                    loc.tr("Save changes", "保存修改", "儲存變更")
                } else {
                    loc.tr("Issue token", "签发令牌", "簽發權杖")
                },
                None,
                !can_submit,
                28.0,
                theme,
                move || {
                    let d = signals.op_draft.get();
                    let scopes: Vec<String> = d.scopes.into_iter().collect();
                    let rate_limit = d.rate_limit_str.trim().parse::<u32>().ok();
                    if let Some(pid) = d.editing_principal_id {
                        b_submit.send(SettingsCommand::OperatorUpdatePrincipal {
                            principal_id: pid,
                            name: d.name.trim().to_string(),
                            scopes,
                            default_approval_policy: d.default_approval_policy,
                            allowed_workspaces_csv: d.allowed_workspaces_csv,
                            allowed_agents_csv: d.allowed_agents_csv,
                            rate_limit_per_minute: rate_limit,
                        });
                    } else {
                        let ttl_hours = d.ttl_hours_str.trim().parse::<u64>().ok();
                        b_submit.send(SettingsCommand::OperatorIssueToken {
                            name: d.name.trim().to_string(),
                            scopes,
                            ttl_hours,
                            default_approval_policy: d.default_approval_policy,
                            allowed_workspaces_csv: d.allowed_workspaces_csv,
                            allowed_agents_csv: d.allowed_agents_csv,
                            rate_limit_per_minute: rate_limit,
                        });
                    }
                    signals.op_create_open.set(false);
                },
            )),
    );

    form.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_operator_principal_row(
    p: &OperatorPrincipalRow,
    now_ms: i64,
    loc: SettingsLocale,
    open_menu_id: Option<&str>,
    confirm_state: Option<&OperatorTokenConfirm>,
    busy_id: Option<&str>,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let busy = busy_id == Some(p.id.as_str());
    let is_menu_open = open_menu_id == Some(p.id.as_str());

    let mut wrapper = view().w_full().flex_col().gap(px(8.0));

    let mut meta_parts = vec![
        format!("{}…", p.token_prefix),
        loc.tr_fmt(
            "{count} scopes",
            "{count} 项权限",
            "{count} 項權限",
            &[("count", p.scopes.len().to_string())],
        ),
    ];
    if let Some(last) = p.last_used_at_ms {
        meta_parts.push(format!(
            "{} {}",
            loc.tr("used", "上次使用", "上次使用"),
            format_relative_ts(last, now_ms, loc)
        ));
    }
    if let Some(exp) = p.expires_at_ms {
        meta_parts.push(format!(
            "{} {}",
            loc.tr("expires", "过期", "到期"),
            format_relative_ts(exp, now_ms, loc)
        ));
    }

    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();
    if let Some(secret) = &p.revealed_secret {
        let b_copy = bridge.clone();
        let sec_copy = secret.clone();
        let notice = loc
            .tr("Token copied", "已复制令牌", "已複製權杖")
            .to_string();
        actions = actions.child(secondary_btn(
            loc.tr("Copy", "复制", "複製"),
            Some(icons::copy()),
            false,
            true,
            26.0,
            theme,
            move || {
                b_copy.send(SettingsCommand::CopyToClipboard {
                    text: sec_copy.clone(),
                    notice: Some(notice.clone()),
                });
            },
        ));
        let b_hide = bridge.clone();
        let pid = p.id.clone();
        actions = actions.child(ghost_btn(
            loc.tr("Hide", "隐藏", "隱藏"),
            Some(icons::eye_off()),
            false,
            false,
            26.0,
            theme,
            move || b_hide.send(SettingsCommand::OperatorHideSecret(pid.clone())),
        ));
    } else if !p.revoked {
        let b_rev = bridge.clone();
        let pid = p.id.clone();
        actions = actions.child(ghost_btn(
            if p.revealing {
                loc.tr("Loading", "加载中", "載入中")
            } else {
                loc.tr("Show", "显示", "顯示")
            },
            Some(icons::eye()),
            false,
            p.revealing || busy,
            26.0,
            theme,
            move || b_rev.send(SettingsCommand::OperatorRevealSecret(pid.clone())),
        ));
    }

    let pid_toggle = p.id.clone();
    let op_menu_anchor = element_ref();
    let op_menu_trigger = view()
        .element_ref(&op_menu_anchor)
        .flex_shrink_0()
        .child(icon_btn(
            icons::more_horizontal(),
            26.0,
            14.0,
            theme.fg_secondary,
            busy,
            theme,
            move || {
                let cur = signals.op_open_row_menu.get();
                if cur.as_deref() == Some(pid_toggle.as_str()) {
                    signals.op_open_row_menu.set(None);
                } else {
                    signals.close_popovers();
                    signals.op_open_row_menu.set(Some(pid_toggle.clone()));
                }
            },
        ));
    let mut menu_box = view().flex_shrink_0().child(op_menu_trigger);

    if is_menu_open {
        let mut menu_items = view().w_full().flex_col().gap(px(2.0));

        if !p.revoked {
            let draft_edit = OperatorTokenDraft {
                editing_principal_id: Some(p.id.clone()),
                name: p.name.clone(),
                ttl_hours_str: String::new(),
                scopes: p.scopes.iter().cloned().collect(),
                default_approval_policy: p.default_approval_policy,
                allowed_workspaces_csv: p.allowed_workspaces.join(", "),
                allowed_agents_csv: p.allowed_agents.join(", "),
                rate_limit_str: p
                    .rate_limit_per_minute
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
                scopes_expanded: true,
            };
            menu_items = menu_items.child(menu_action_item(
                loc.tr("Edit", "编辑", "編輯"),
                icons::pencil(),
                false,
                false,
                theme,
                move || {
                    signals.op_open_row_menu.set(None);
                    signals.op_draft.set(draft_edit.clone());
                    signals.op_create_open.set(true);
                },
            ));

            let pid_rot = p.id.clone();
            let pname_rot = p.name.clone();
            menu_items = menu_items.child(menu_action_item(
                loc.tr("Rotate token", "轮换令牌", "輪換權杖"),
                icons::refresh(),
                false,
                false,
                theme,
                move || {
                    signals.op_open_row_menu.set(None);
                    signals.op_confirm.set(Some(OperatorTokenConfirm {
                        principal_id: pid_rot.clone(),
                        principal_name: pname_rot.clone(),
                        kind: OperatorTokenConfirmKind::Rotate,
                    }));
                },
            ));

            let pid_rev = p.id.clone();
            let pname_rev = p.name.clone();
            menu_items = menu_items.child(menu_action_item(
                loc.tr("Revoke", "吊销", "撤銷"),
                icons::shield_alert(),
                true,
                false,
                theme,
                move || {
                    signals.op_open_row_menu.set(None);
                    signals.op_confirm.set(Some(OperatorTokenConfirm {
                        principal_id: pid_rev.clone(),
                        principal_name: pname_rev.clone(),
                        kind: OperatorTokenConfirmKind::Revoke,
                    }));
                },
            ));
        }

        let pid_del = p.id.clone();
        let pname_del = p.name.clone();
        menu_items = menu_items.child(menu_action_item(
            loc.tr("Delete", "删除", "刪除"),
            icons::trash(),
            true,
            false,
            theme,
            move || {
                signals.op_open_row_menu.set(None);
                signals.op_confirm.set(Some(OperatorTokenConfirm {
                    principal_id: pid_del.clone(),
                    principal_name: pname_del.clone(),
                    kind: OperatorTokenConfirmKind::Delete,
                }));
            },
        ));

        menu_box = menu_box.child(anchored_menu_overlay(
            &op_menu_anchor,
            164.0,
            theme,
            move || signals.op_open_row_menu.set(None),
            menu_items.into_element(),
        ));
    }

    actions = actions.child(menu_box);

    wrapper = wrapper.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(3.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                text(p.name.clone())
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(if p.revoked {
                                status_badge(loc.tr("Revoked", "已吊销", "已撤銷"), theme.danger)
                            } else {
                                status_badge(loc.tr("Active", "有效", "有效"), theme.success)
                            }),
                    )
                    .child(
                        text(meta_parts.join(" · "))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            )
            .child(actions),
    );

    if let Some(secret) = &p.revealed_secret {
        wrapper = wrapper.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(theme.field_bg(false))
                .child(
                    text(secret.clone())
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg),
                ),
        );
    }

    if p.default_approval_policy == Some(OperatorApprovalDefault::Deny) && !p.revoked {
        wrapper = wrapper.child(callout_banner(
            icons::alert_triangle(),
            loc.tr(
                "Default approval policy is Deny — tool calls requiring approval will be blocked.",
                "默认审批策略为「拒绝」，需要审批的工具调用将被直接阻止。",
                "預設核准策略為「拒絕」，需要核准的工具呼叫將被直接阻擋。",
            ),
            theme.warning,
            None,
            theme,
        ));
    }

    if let Some(c) = confirm_state
        && c.principal_id == p.id
    {
        let (msg, confirm_label, danger) = match c.kind {
            OperatorTokenConfirmKind::Rotate => (
                loc.tr_fmt(
                    "Rotate secret for \"{name}\"? Existing clients must update their token.",
                    "确定轮换「{name}」的密钥？旧令牌将立即失效。",
                    "確定輪換「{name}」的金鑰？舊權杖將立即失效。",
                    &[("name", c.principal_name.clone())],
                ),
                loc.tr("Rotate", "轮换", "輪換"),
                false,
            ),
            OperatorTokenConfirmKind::Revoke => (
                loc.tr_fmt(
                    "Revoke \"{name}\"? Clients using this token will lose access immediately.",
                    "确定吊销「{name}」？使用该令牌的客户端将立即断开。",
                    "確定撤銷「{name}」？使用此權杖的用戶端將立即中斷。",
                    &[("name", c.principal_name.clone())],
                ),
                loc.tr("Revoke", "吊销", "撤銷"),
                true,
            ),
            OperatorTokenConfirmKind::Delete => (
                loc.tr_fmt(
                    "Permanently delete \"{name}\"? This cannot be undone.",
                    "确定永久删除「{name}」？此操作不可撤销。",
                    "確定永久刪除「{name}」？此操作無法復原。",
                    &[("name", c.principal_name.clone())],
                ),
                loc.tr("Delete", "删除", "刪除"),
                true,
            ),
        };
        let b_yes = bridge.clone();
        let pid = c.principal_id.clone();
        let kind = c.kind;
        wrapper = wrapper.child(inline_confirm_strip(
            msg,
            confirm_label,
            loc.tr("Cancel", "取消", "取消"),
            danger,
            theme,
            move || {
                signals.op_confirm.set(None);
                match kind {
                    OperatorTokenConfirmKind::Rotate => {
                        b_yes.send(SettingsCommand::OperatorRotateToken(pid.clone()));
                    }
                    OperatorTokenConfirmKind::Revoke => {
                        b_yes.send(SettingsCommand::OperatorRevokePrincipal(pid.clone()));
                    }
                    OperatorTokenConfirmKind::Delete => {
                        b_yes.send(SettingsCommand::OperatorDeletePrincipal(pid.clone()));
                    }
                }
            },
            move || signals.op_confirm.set(None),
        ));
    }

    wrapper.into_element()
}

fn render_operator_listener_card(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let op = &snap.operator_access;
    let d = signals.op_listener_draft.get();
    let draft = if d.initialized {
        d
    } else {
        OperatorListenerDraft {
            initialized: true,
            enabled: op.enabled,
            bind_address: op.bind_address.clone(),
            port_str: op.port.to_string(),
            public_mode: op.public_mode,
            allowed_hosts_csv: op.allowed_hosts_csv.clone(),
            allowed_origins_csv: op.allowed_origins_csv.clone(),
            default_rate_limit_str: op.default_rate_limit_per_minute.to_string(),
            advanced_expanded: false,
        }
    };

    let dirty = draft.enabled != op.enabled
        || draft.bind_address.trim() != op.bind_address
        || draft.port_str.trim() != op.port.to_string()
        || draft.public_mode != op.public_mode
        || draft.allowed_hosts_csv.trim() != op.allowed_hosts_csv
        || draft.allowed_origins_csv.trim() != op.allowed_origins_csv
        || draft.default_rate_limit_str.trim() != op.default_rate_limit_per_minute.to_string();

    let mut rows: Vec<AnyElement> = Vec::new();

    let draft_for_toggle = draft.clone();
    rows.push(card_block(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .child(
                        text(loc.tr(
                            "Allow external clients",
                            "允许外部客户端接入",
                            "允許外部用戶端接入",
                        ))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                    )
                    .child(
                        text(loc.tr(
                            "Listen on HTTP/MCP so scoped tokens can drive sessions and tools.",
                            "开启本地 HTTP/MCP 监听，供持有令牌的外部客户端调用。",
                            "開啟本機 HTTP/MCP 監聽，供持有權杖的外部用戶端呼叫。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(toggle_switch(draft.enabled, false, theme, move || {
                let mut next = draft_for_toggle.clone();
                next.initialized = true;
                next.enabled = !next.enabled;
                signals.op_listener_draft.set(next);
            }))
            .into_element(),
        is_highlighted(
            loc.tr(
                "Allow external clients",
                "允许外部客户端接入",
                "允許外部用戶端接入",
            ),
            signals,
        ),
        theme,
    ));

    let draft_bind = draft.clone();
    let draft_port = draft.clone();
    let endpoint_preview = format!(
        "http://{}:{}/operator/mcp",
        if draft.bind_address.trim().is_empty() {
            "127.0.0.1"
        } else {
            draft.bind_address.trim()
        },
        draft.port_str.trim()
    );
    let b_copy_ep = bridge.clone();
    let ep_copy = endpoint_preview.clone();
    let ep_notice = loc
        .tr("Endpoint copied", "已复制地址", "已複製端點")
        .to_string();

    rows.push(card_block(
        view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(180.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr("Bind address", "监听地址", "監聽位址"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                draft.bind_address.clone(),
                                "127.0.0.1",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = draft_bind.clone();
                                    next.initialized = true;
                                    next.bind_address = v;
                                    signals.op_listener_draft.set(next);
                                },
                            )),
                    )
                    .child(
                        view()
                            .w(px(120.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr("Port", "端口", "連接埠"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                draft.port_str.clone(),
                                "7842",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = draft_port.clone();
                                    next.initialized = true;
                                    next.port_str = v;
                                    signals.op_listener_draft.set(next);
                                },
                            )),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(theme.nested_tile_bg())
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(endpoint_preview)
                            .text_size(px(11.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    )
                    .child(ghost_btn(
                        loc.tr("Copy MCP URL", "复制 MCP 地址", "複製 MCP 位址"),
                        Some(icons::copy()),
                        false,
                        false,
                        24.0,
                        theme,
                        move || {
                            b_copy_ep.send(SettingsCommand::CopyToClipboard {
                                text: ep_copy.clone(),
                                notice: Some(ep_notice.clone()),
                            });
                        },
                    )),
            )
            .into_element(),
        false,
        theme,
    ));

    let draft_adv_toggle = draft.clone();
    let mut adv_block = view().w_full().flex_col().gap(px(10.0)).child(ghost_btn(
        loc.tr(
            "Advanced security & rate limits",
            "高级安全与速率限制",
            "進階安全性與速率限制",
        ),
        Some(if draft.advanced_expanded {
            icons::chevron_up()
        } else {
            icons::chevron_down()
        }),
        draft.advanced_expanded,
        false,
        28.0,
        theme,
        move || {
            let mut next = draft_adv_toggle.clone();
            next.initialized = true;
            next.advanced_expanded = !next.advanced_expanded;
            signals.op_listener_draft.set(next);
        },
    ));

    if draft.advanced_expanded {
        let draft_pub = draft.clone();
        let draft_hosts = draft.clone();
        let draft_origins = draft.clone();
        let draft_rl = draft.clone();
        adv_block = adv_block
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .child(
                                text(loc.tr("Public network mode", "公开网络模式", "公開網路模式"))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(
                                text(loc.tr(
                                    "Allow non-loopback bind addresses and proxy-forwarded Host headers.",
                                    "允许绑定非回环地址并接受代理转发的 Host 头。",
                                    "允許繫結非迴路位址並接受代理轉發的 Host 標頭。",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted),
                            ),
                    )
                    .child(toggle_switch(draft.public_mode, false, theme, move || {
                        let mut next = draft_pub.clone();
                        next.initialized = true;
                        next.public_mode = !next.public_mode;
                        signals.op_listener_draft.set(next);
                    })),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(180.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr("Allowed hosts (CSV)", "允许的 Host（逗号分隔）", "允許的 Host（逗號分隔）"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                draft.allowed_hosts_csv.clone(),
                                "127.0.0.1, localhost",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = draft_hosts.clone();
                                    next.initialized = true;
                                    next.allowed_hosts_csv = v;
                                    signals.op_listener_draft.set(next);
                                },
                            )),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(180.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr("Allowed CORS origins (CSV)", "允许的 Origin（逗号分隔）", "允許的 Origin（逗號分隔）"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                draft.allowed_origins_csv.clone(),
                                loc.tr("None (same-origin only)", "无（仅同源）", "無（僅同源）"),
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = draft_origins.clone();
                                    next.initialized = true;
                                    next.allowed_origins_csv = v;
                                    signals.op_listener_draft.set(next);
                                },
                            )),
                    )
                    .child(
                        view()
                            .w(px(140.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr("Default rate limit / min", "默认速率 / 分钟", "預設速率 / 分鐘"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                draft.default_rate_limit_str.clone(),
                                "120",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = draft_rl.clone();
                                    next.initialized = true;
                                    next.default_rate_limit_str = v;
                                    signals.op_listener_draft.set(next);
                                },
                            )),
                    ),
            );
    }

    if dirty {
        let b_save = bridge.clone();
        let draft_save = draft.clone();
        let reset_op = OperatorListenerDraft {
            initialized: true,
            enabled: op.enabled,
            bind_address: op.bind_address.clone(),
            port_str: op.port.to_string(),
            public_mode: op.public_mode,
            allowed_hosts_csv: op.allowed_hosts_csv.clone(),
            allowed_origins_csv: op.allowed_origins_csv.clone(),
            default_rate_limit_str: op.default_rate_limit_per_minute.to_string(),
            advanced_expanded: draft.advanced_expanded,
        };
        adv_block = adv_block.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    loc.tr("Discard", "放弃更改", "捨棄變更"),
                    None,
                    op.saving_config,
                    true,
                    28.0,
                    theme,
                    move || signals.op_listener_draft.set(reset_op.clone()),
                ))
                .child(primary_btn(
                    if op.saving_config {
                        loc.tr("Saving", "保存中", "儲存中")
                    } else {
                        loc.tr("Save listener", "保存监听配置", "儲存監聽設定")
                    },
                    None,
                    op.saving_config,
                    28.0,
                    theme,
                    move || {
                        let port = draft_save.port_str.trim().parse::<u16>().unwrap_or(7842);
                        let rl = draft_save
                            .default_rate_limit_str
                            .trim()
                            .parse::<u32>()
                            .unwrap_or(120);
                        b_save.send(SettingsCommand::OperatorSaveConfig {
                            enabled: draft_save.enabled,
                            bind_address: draft_save.bind_address.trim().to_string(),
                            port,
                            public_mode: draft_save.public_mode,
                            allowed_hosts_csv: draft_save.allowed_hosts_csv.trim().to_string(),
                            allowed_origins_csv: draft_save.allowed_origins_csv.trim().to_string(),
                            default_rate_limit_per_minute: rl,
                        });
                    },
                )),
        );
    }

    rows.push(card_block(adv_block.into_element(), false, theme));

    settings_card(
        Some(loc.tr("Listener configuration", "监听服务配置", "監聽服務設定")),
        None,
        None,
        rows,
        theme,
    )
    .into_element()
}

// ===========================================================================
// IM Channels (Beta) — Master-Detail Split Layout
// ===========================================================================

pub fn render_channels_section(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
    wide_split: bool,
) -> AnyElement {
    let loc = snap.locale;
    let im = &snap.im_channels;

    if !im.has_backend {
        return view()
            .w_full()
            .p(px(20.0))
            .child(settings_card(
                None,
                None,
                None,
                vec![card_block(
                    callout_banner(
                        icons::message_circle(),
                        loc.tr(
                            "Connect a Vibex runtime to configure IM channels.",
                            "连接 Vibex 运行时后即可配置消息渠道。",
                            "連線 Vibex 執行階段後即可設定訊息管道。",
                        ),
                        theme.primary,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                )],
                theme,
            ))
            .into_element();
    }

    let create_open = signals.im_create_open.get();
    let selected_id = signals
        .im_selected_channel_id
        .get()
        .filter(|id| im.channels.iter().any(|c| &c.id == id))
        .or_else(|| im.channels.first().map(|c| c.id.clone()));

    let b_ref = bridge.clone();
    let header_bar = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(loc.tr("IM Channels", "消息渠道", "訊息管道"))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(status_badge("Beta", theme.primary)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(secondary_btn(
                    loc.tr("Refresh", "刷新", "重新整理"),
                    Some(icons::refresh()),
                    im.loading,
                    false,
                    28.0,
                    theme,
                    move || b_ref.send(SettingsCommand::ImChannelsRefresh),
                ))
                .child(if create_open {
                    secondary_btn(
                        loc.tr("Close form", "收起表单", "收起表單"),
                        None,
                        false,
                        false,
                        28.0,
                        theme,
                        move || signals.im_create_open.set(false),
                    )
                } else {
                    primary_btn(
                        loc.tr("Add Telegram", "添加 Telegram", "新增 Telegram"),
                        Some(icons::plus()),
                        false,
                        28.0,
                        theme,
                        move || {
                            signals.im_name_draft.set(String::new());
                            signals.im_token_draft.set(String::new());
                            signals.im_chat_id_draft.set(String::new());
                            signals.im_topic_mode_draft.set(false);
                            signals.im_create_open.set(true);
                        },
                    )
                }),
        );

    let mut top_section = view().w_full().flex_col().gap(px(12.0)).child(header_bar);
    if let Some(err) = &im.error {
        top_section = top_section.child(callout_banner(
            icons::alert_triangle(),
            err.clone(),
            theme.danger,
            None,
            theme,
        ));
    }
    if create_open {
        top_section = top_section.child(render_im_create_form(snap, signals, bridge, theme));
    }

    if im.channels.is_empty() {
        return scroll()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .child(
                view()
                    .w_full()
                    .max_w(px(820.0))
                    .p(px(24.0))
                    .flex_col()
                    .gap(px(16.0))
                    .child(top_section)
                    .child(settings_card(
                        None,
                        None,
                        None,
                        vec![card_block(
                            view()
                                .w_full()
                                .py(px(16.0))
                                .flex_col()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(icons::message_circle())
                                        .size(px(20.0))
                                        .flex_shrink_0()
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(loc.tr(
                                        "No IM channels configured",
                                        "尚未配置消息渠道",
                                        "尚未設定訊息管道",
                                    ))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    text(loc.tr(
                                        "Add a Telegram bot to chat with Vibex sessions remotely.",
                                        "添加 Telegram 机器人即可在聊天软件中远程对话与审批。",
                                        "新增 Telegram 機器人即可在通訊軟體中遠端對話與核准。",
                                    ))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_muted),
                                )
                                .into_element(),
                            false,
                            theme,
                        )],
                        theme,
                    )),
            )
            .into_element();
    }

    let mut lane = view().w_full().flex_col().gap(px(6.0));
    for ch in &im.channels {
        let is_selected = selected_id.as_deref() == Some(ch.id.as_str());
        let cid = ch.id.clone();
        let bg = if is_selected {
            theme.surface_active
        } else {
            theme.surface_card
        };
        let hover = if is_selected {
            theme.surface_active
        } else {
            theme.surface_hover
        };
        let dot_color = if !ch.enabled {
            theme.fg_muted
        } else if ch.connected {
            theme.success
        } else {
            theme.warning
        };

        lane = lane.child(
            button()
                .on_press(move || signals.im_selected_channel_id.set(Some(cid.clone())))
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .bg(bg)
                .hover(move |s| s.bg(hover))
                .flex_col()
                .items_start()
                .gap(px(3.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(ch.name.clone())
                                .text_size(px(12.5))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            view()
                                .size(px(7.0))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(dot_color),
                        ),
                )
                .child(
                    text(format!("{} · {}", ch.kind_label, ch.chat_id))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );
    }

    let detail_el = selected_id
        .as_deref()
        .and_then(|id| im.channels.iter().find(|c| c.id == id))
        .map(|ch| render_im_channel_detail(ch, snap, signals, bridge, theme))
        .unwrap_or_else(|| view().into_element());

    if wide_split {
        view()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(top_section)
            .child(
                view()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_row()
                    .gap(px(14.0))
                    .child(scroll().w(px(224.0)).flex_shrink_0().h_full().child(lane))
                    .child(scroll().flex_1().min_w(px(0.0)).h_full().child(detail_el)),
            )
            .into_element()
    } else {
        scroll()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .child(
                view()
                    .w_full()
                    .p(px(18.0))
                    .flex_col()
                    .gap(px(14.0))
                    .child(top_section)
                    .child(lane)
                    .child(detail_el),
            )
            .into_element()
    }
}

fn render_im_create_form(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let name = signals.im_name_draft.get();
    let token = signals.im_token_draft.get();
    let chat_id = signals.im_chat_id_draft.get();
    let topic_mode = signals.im_topic_mode_draft.get();
    let can_create =
        !name.trim().is_empty() && !token.trim().is_empty() && !snap.im_channels.creating;

    let b_create = bridge.clone();
    settings_card(
        Some(loc.tr(
            "New Telegram channel",
            "新建 Telegram 渠道",
            "新增 Telegram 管道",
        )),
        None,
        None,
        vec![card_block(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(180.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(loc.tr("Channel name", "渠道名称", "管道名稱"))
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_secondary),
                                )
                                .child(text_field(
                                    name,
                                    loc.tr(
                                        "My Telegram Bot",
                                        "我的 Telegram 机器人",
                                        "我的 Telegram 機器人",
                                    ),
                                    false,
                                    false,
                                    false,
                                    None,
                                    theme,
                                    move |v| signals.im_name_draft.set(v),
                                )),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(200.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(loc.tr(
                                        "Bot token",
                                        "机器人令牌 (Bot Token)",
                                        "機器人權杖 (Bot Token)",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                                )
                                .child(text_field(
                                    token,
                                    "123456:ABC-DEF...",
                                    true,
                                    true,
                                    false,
                                    None,
                                    theme,
                                    move |v| signals.im_token_draft.set(v),
                                )),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(180.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(loc.tr(
                                        "Chat ID (optional)",
                                        "Chat ID（可选）",
                                        "Chat ID（選填）",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                                )
                                .child(text_field(
                                    chat_id,
                                    "-1001234567890",
                                    true,
                                    false,
                                    false,
                                    None,
                                    theme,
                                    move |v| signals.im_chat_id_draft.set(v),
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(loc.tr(
                                        "Forum topic mode",
                                        "话题分组模式",
                                        "主題分組模式",
                                    ))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_secondary),
                                )
                                .child(toggle_switch(topic_mode, false, theme, move || {
                                    signals.im_topic_mode_draft.set(!topic_mode);
                                })),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            loc.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            true,
                            28.0,
                            theme,
                            move || signals.im_create_open.set(false),
                        ))
                        .child(primary_btn(
                            if snap.im_channels.creating {
                                loc.tr("Creating", "创建中", "建立中")
                            } else {
                                loc.tr("Create channel", "创建渠道", "建立管道")
                            },
                            None,
                            !can_create,
                            28.0,
                            theme,
                            move || {
                                b_create.send(SettingsCommand::ImChannelsCreateTelegram {
                                    name: signals.im_name_draft.get().trim().to_string(),
                                    bot_token: signals.im_token_draft.get().trim().to_string(),
                                    chat_id: signals.im_chat_id_draft.get().trim().to_string(),
                                    topic_mode: signals.im_topic_mode_draft.get(),
                                });
                                signals.im_create_open.set(false);
                            },
                        )),
                )
                .into_element(),
            false,
            theme,
        )],
        theme,
    )
    .into_element()
}

fn render_im_channel_detail(
    ch: &ImChannelRow,
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let busy = snap.im_channels.busy_channel_id.as_deref() == Some(ch.id.as_str());
    let mut stack = view().w_full().flex_col().gap(px(14.0));

    let b_enable = bridge.clone();
    let cid_en = ch.id.clone();
    let enabled_cur = ch.enabled;
    let b_test = bridge.clone();
    let cid_test = ch.id.clone();
    let cid_del = ch.id.clone();
    let cname_del = ch.name.clone();

    let mut overview_body = view().w_full().flex_col().gap(px(10.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(ch.name.clone())
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                            )
                            .child(muted_pill(ch.kind_label.clone(), false, theme))
                            .child(status_badge(
                                if !ch.enabled {
                                    loc.tr("Disabled", "已停用", "已停用")
                                } else if ch.connected {
                                    loc.tr("Connected", "已连接", "已連線")
                                } else {
                                    loc.tr("Disconnected", "未连接", "未連線")
                                },
                                if !ch.enabled {
                                    theme.fg_muted
                                } else if ch.connected {
                                    theme.success
                                } else {
                                    theme.warning
                                },
                            )),
                    )
                    .child(
                        text(format!(
                            "Token: {} · Chat: {}{}",
                            ch.bot_token_masked,
                            if ch.chat_id.is_empty() {
                                "—"
                            } else {
                                &ch.chat_id
                            },
                            if ch.telegram_topic_mode {
                                " · Topics"
                            } else {
                                ""
                            }
                        ))
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(toggle_switch(enabled_cur, busy, theme, move || {
                        b_enable.send(SettingsCommand::ImChannelsSetEnabled {
                            channel_id: cid_en.clone(),
                            enabled: !enabled_cur,
                        });
                    }))
                    .child(secondary_btn(
                        loc.tr("Test", "测试连接", "測試連線"),
                        None,
                        busy,
                        true,
                        28.0,
                        theme,
                        move || b_test.send(SettingsCommand::ImChannelsTest(cid_test.clone())),
                    ))
                    .child(danger_btn(
                        loc.tr("Delete", "删除", "刪除"),
                        Some(icons::trash()),
                        false,
                        busy,
                        28.0,
                        theme,
                        move || {
                            signals.active_modal.set(Some(
                                ActiveSettingsModal::ImChannelConfirmDelete {
                                    channel_id: cid_del.clone(),
                                    name: cname_del.clone(),
                                },
                            ));
                        },
                    )),
            ),
    );

    if let Some(detail) = &ch.status_detail {
        overview_body = overview_body.child(
            text(detail.clone())
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    if let Some((ok, msg)) = &ch.test_result {
        overview_body = overview_body.child(callout_banner(
            if *ok {
                icons::check_circle()
            } else {
                icons::x_circle()
            },
            msg.clone(),
            if *ok { theme.success } else { theme.danger },
            None,
            theme,
        ));
    }

    stack = stack.child(settings_card(
        None,
        None,
        None,
        vec![card_block(overview_body.into_element(), false, theme)],
        theme,
    ));

    let b_gen = bridge.clone();
    let cid_gen = ch.id.clone();
    let mut pair_rows: Vec<AnyElement> = Vec::new();

    let mut pair_code_bar = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(10.0))
        .child(
            view()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .child(
                    text(loc.tr(
                        "Pairing code (10 min)",
                        "配对码（10 分钟有效）",
                        "配對碼（10 分鐘有效）",
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(
                    text(loc.tr(
                        "Send /pair <code> in Telegram to authorize your account.",
                        "在 Telegram 中发送 /pair <配对码> 完成账号授权。",
                        "在 Telegram 中傳送 /pair <配對碼> 完成帳號授權。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(primary_btn(
            loc.tr("Generate code", "生成配对码", "產生配對碼"),
            None,
            busy,
            28.0,
            theme,
            move || {
                b_gen.send(SettingsCommand::ImChannelsGeneratePairingCode(
                    cid_gen.clone(),
                ))
            },
        ));

    if let Some(code) = &ch.pairing_code {
        let cmd_str = format!("/pair {code}");
        let b_copy = bridge.clone();
        let copy_str = cmd_str.clone();
        let notice = loc
            .tr("Pairing command copied", "已复制配对命令", "已複製配對指令")
            .to_string();
        pair_code_bar = view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(pair_code_bar)
            .child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.tinted_surface(theme.primary))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(cmd_str)
                            .text_size(px(12.5))
                            .font_family(SharedString::from("monospace"))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(secondary_btn(
                        loc.tr("Copy", "复制", "複製"),
                        Some(icons::copy()),
                        false,
                        true,
                        26.0,
                        theme,
                        move || {
                            b_copy.send(SettingsCommand::CopyToClipboard {
                                text: copy_str.clone(),
                                notice: Some(notice.clone()),
                            });
                        },
                    )),
            );
    }
    pair_rows.push(card_block(pair_code_bar.into_element(), false, theme));

    for ident in &ch.paired_identities {
        let b_rev = bridge.clone();
        let cid = ch.id.clone();
        let iid = ident.id.clone();
        let subtitle = match &ident.handle {
            Some(h) if !h.is_empty() => format!(
                "@{h} · {}",
                format_relative_ts(ident.paired_at_ms, snap.now_ms, loc)
            ),
            _ => format_relative_ts(ident.paired_at_ms, snap.now_ms, loc),
        };
        pair_rows.push(card_block(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(ident.display_name.clone())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(danger_btn(
                    loc.tr("Revoke", "吊销", "撤銷"),
                    None,
                    false,
                    busy,
                    26.0,
                    theme,
                    move || {
                        b_rev.send(SettingsCommand::ImChannelsRevokeIdentity {
                            channel_id: cid.clone(),
                            identity_id: iid.clone(),
                        });
                    },
                ))
                .into_element(),
            false,
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr(
            "Pairing & authorized users",
            "配对与已授权用户",
            "配對與已授權使用者",
        )),
        None,
        None,
        pair_rows,
        theme,
    ));

    let mut routing_rows: Vec<AnyElement> = Vec::new();

    let lang_idx = match ch.reply_language {
        ImReplyLanguage::Host => 0,
        ImReplyLanguage::En => 1,
        ImReplyLanguage::Zh => 2,
    };
    let b_lang = bridge.clone();
    let cid_lang = ch.id.clone();
    routing_rows.push(card_block(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                text(loc.tr("Reply language", "回复语言", "回覆語言"))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(segmented_control(
                vec![
                    SegmentItem::text(loc.tr("Host", "跟随主机", "跟隨主機")),
                    SegmentItem::text("English"),
                    SegmentItem::text("中文"),
                ],
                lang_idx,
                true,
                28.0,
                busy,
                theme,
                move |idx| {
                    let language = match idx {
                        1 => ImReplyLanguage::En,
                        2 => ImReplyLanguage::Zh,
                        _ => ImReplyLanguage::Host,
                    };
                    b_lang.send(SettingsCommand::ImChannelsSetReplyLanguage {
                        channel_id: cid_lang.clone(),
                        language,
                    });
                },
            ))
            .into_element(),
        false,
        theme,
    ));

    let mut default_picker = view().w_full().flex_col().gap(px(8.0)).child(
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
                        text(loc.tr("Default target session", "默认路由会话", "預設路由工作階段"))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(ch.default_session_title.clone().unwrap_or_else(|| {
                            loc.tr(
                                "None (create or select per chat)",
                                "未指定（按对话创建或绑定）",
                                "未指定（依對話建立或綁定）",
                            )
                            .to_string()
                        }))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(if ch.default_session_id.is_some() {
                let b_clr = bridge.clone();
                let cid_clr = ch.id.clone();
                ghost_btn(
                    loc.tr("Clear", "清除", "清除"),
                    None,
                    false,
                    busy,
                    26.0,
                    theme,
                    move || {
                        b_clr.send(SettingsCommand::ImChannelsSetDefaultSession {
                            channel_id: cid_clr.clone(),
                            session_id: None,
                        });
                    },
                )
            } else {
                view().into_element()
            }),
    );

    if !snap.im_channels.recent_sessions.is_empty() {
        let mut pills = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0));
        for opt in snap.im_channels.recent_sessions.iter().take(5) {
            let active = ch.default_session_id.as_deref() == Some(opt.session_id.as_str());
            let b_set = bridge.clone();
            let cid_set = ch.id.clone();
            let sid_set = opt.session_id.clone();
            let label = match &opt.project_name {
                Some(p) if !p.is_empty() => format!("{} ({p})", opt.title),
                _ => opt.title.clone(),
            };
            pills = pills.child(ghost_btn(
                label,
                None,
                active,
                busy,
                26.0,
                theme,
                move || {
                    b_set.send(SettingsCommand::ImChannelsSetDefaultSession {
                        channel_id: cid_set.clone(),
                        session_id: Some(sid_set.clone()),
                    });
                },
            ));
        }
        default_picker = default_picker.child(pills);
    }
    routing_rows.push(card_block(default_picker.into_element(), false, theme));

    for bind in &ch.bindings {
        let b_un = bridge.clone();
        let cid_un = ch.id.clone();
        let bid_un = bind.binding_id.clone();
        routing_rows.push(card_block(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(bind.session_title.clone())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(bind.conversation_label.clone())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(secondary_btn(
                    loc.tr("Unbind", "解除绑定", "解除綁定"),
                    None,
                    busy,
                    true,
                    26.0,
                    theme,
                    move || {
                        b_un.send(SettingsCommand::ImChannelsUnbindSession {
                            channel_id: cid_un.clone(),
                            binding_id: bid_un.clone(),
                        });
                    },
                ))
                .into_element(),
            false,
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr(
            "Routing & session bindings",
            "路由与会话绑定",
            "路由與工作階段綁定",
        )),
        None,
        None,
        routing_rows,
        theme,
    ));

    stack.into_element()
}

fn menu_action_item(
    label: impl Into<String>,
    icon: ImageSrc,
    danger: bool,
    disabled: bool,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let fg = if danger { theme.danger } else { theme.fg };
    let hover = if danger {
        with_alpha(theme.danger, 0.14)
    } else {
        theme.surface_hover
    };
    button()
        .disabled(disabled)
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .opacity(if disabled { 0.45 } else { 1.0 })
        .hover(move |s| s.bg(hover))
        .child(svg(icon).size(px(14.0)).flex_shrink_0().text_color(fg))
        .child(
            text(label.into())
                .text_size(px(12.0))
                .text_color(fg)
                .truncate(),
        )
        .into_element()
}
