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
    SegmentItem, anchored_menu_overlay, begin_page_render, callout_banner, card_block, danger_btn,
    ghost_btn, icon_btn, inline_confirm_strip, muted_pill, primary_btn, secondary_btn,
    segmented_control, settings_card, status_badge, text_field, toggle_switch,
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
            return locale.tr_fmt(
                "in {n}m",
                "{n} 分钟后",
                "{n} 分鐘後",
                &[("n", mins.to_string())],
            );
        }
        let hours = mins / 60;
        if hours < 48 {
            return locale.tr_fmt(
                "in {n}h",
                "{n} 小时后",
                "{n} 小時後",
                &[("n", hours.to_string())],
            );
        }
        let days = hours / 24;
        return locale.tr_fmt(
            "in {n}d",
            "{n} 天后",
            "{n} 天後",
            &[("n", days.to_string())],
        );
    }
    if delta_secs < 60 {
        return locale.tr("just now", "刚刚", "剛剛").to_string();
    }
    let mins = delta_secs / 60;
    if mins < 60 {
        return locale.tr_fmt(
            "{n}m ago",
            "{n} 分钟前",
            "{n} 分鐘前",
            &[("n", mins.to_string())],
        );
    }
    let hours = mins / 60;
    if hours < 48 {
        return locale.tr_fmt(
            "{n}h ago",
            "{n} 小时前",
            "{n} 小時前",
            &[("n", hours.to_string())],
        );
    }
    let days = hours / 24;
    locale.tr_fmt(
        "{n}d ago",
        "{n} 天前",
        "{n} 天前",
        &[("n", days.to_string())],
    )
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

    if let Some(ssh_prov) = conn
        .active_ssh_provisioning
        .as_ref()
        .filter(|prov| prov.status.shows_page_banner())
    {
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

    if let Some(wsl_prov) = conn
        .active_wsl_provisioning
        .as_ref()
        .filter(|prov| prov.status.shows_page_banner())
    {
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
            is_highlighted(loc.tr("Remote instances", "远端实例", "遠端實例"), signals)
                || is_highlighted(
                    loc.tr("Remote runtimes", "远程运行时", "遠端執行階段"),
                    signals,
                ),
            theme,
        )],
        theme,
    ));

    // Connections list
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

                let row_connecting = matches!(row.status, ConnectionRowStatus::Connecting);
                let direct_or_wsl_in_flight = matches!(
                    row.transport,
                    ConnectionTransport::Direct | ConnectionTransport::Wsl
                ) && (row_connecting || row.wsl_provisioning);
                let ssh_has_runtime = row.registered_runtime_id.is_some();
                let ssh_row_busy = row.ssh_operation.is_some() || row.ssh_maintenance_busy;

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
                                let cur = signals.conn_open_row_menu.get_untracked();
                                if cur.as_deref() == Some(row_id_toggle.as_str()) {
                                    signals.conn_open_row_menu.set(None);
                                } else {
                                    signals.close_popovers();
                                    signals.conn_open_row_menu.set(Some(row_id_toggle.clone()));
                                }
                            },
                        ));

                let menu_box = if direct_or_wsl_in_flight {
                    view().flex_shrink_0()
                } else {
                    let row_id = row.id.clone();
                    let row_name = row.name.clone();
                    let transport = row.transport;
                    let uses_adopted_home = row.uses_adopted_home;
                    let ssh_op_none = row.ssh_operation.is_none();
                    let b_menu = bridge.clone();

                    let menu_overlay = dynamic(move || {
                        if signals.conn_open_row_menu.get().as_deref() != Some(row_id.as_str()) {
                            return view().size(px(0.0)).into_element();
                        }

                        let mut menu_items = view().w_full().flex_col().gap(px(2.0));

                        if transport == ConnectionTransport::Ssh {
                            let b = b_menu.clone();
                            let pid = row_id.clone();
                            menu_items = menu_items.child(menu_action_item(
                                loc.tr("Edit SSH profile", "编辑 SSH 配置", "編輯 SSH 設定"),
                                icons::pencil(),
                                false,
                                ssh_row_busy || row_connecting,
                                theme,
                                move || {
                                    signals.conn_open_row_menu.set(None);
                                    b.send(SettingsCommand::ConnectionsOpenEditSsh(pid.clone()));
                                },
                            ));
                        }

                        let show_reconnect = match transport {
                            ConnectionTransport::Ssh => !row_connecting && ssh_op_none,
                            ConnectionTransport::Direct | ConnectionTransport::Wsl => true,
                        };
                        if show_reconnect {
                            let b = b_menu.clone();
                            let id = row_id.clone();
                            menu_items = menu_items.child(menu_action_item(
                                loc.tr("Reconnect", "重新连接", "重新連線"),
                                icons::refresh(),
                                false,
                                transport == ConnectionTransport::Ssh && ssh_row_busy,
                                theme,
                                move || {
                                    signals.conn_open_row_menu.set(None);
                                    b.send(SettingsCommand::ConnectionsConnectOrReconnect {
                                        id: id.clone(),
                                        transport,
                                    });
                                },
                            ));
                        }

                        if transport == ConnectionTransport::Ssh {
                            if ssh_has_runtime && !row_connecting {
                                let b_upd = b_menu.clone();
                                let pid_upd = row_id.clone();
                                menu_items = menu_items.child(menu_action_item(
                                    loc.tr("Update runtime", "更新远程运行时", "更新遠端執行階段"),
                                    icons::download(),
                                    false,
                                    ssh_row_busy,
                                    theme,
                                    move || {
                                        signals.conn_open_row_menu.set(None);
                                        b_upd.send(SettingsCommand::ConnectionsUpdateSshRuntime(
                                            pid_upd.clone(),
                                        ));
                                    },
                                ));
                            }

                            let b_log = b_menu.clone();
                            let pid_log = row_id.clone();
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

                            if ssh_has_runtime && !row_connecting {
                                let pid_un = row_id.clone();
                                let name_un = row_name.clone();
                                menu_items = menu_items.child(menu_action_item(
                                    loc.tr(
                                        "Uninstall runtime",
                                        "卸载远程运行时",
                                        "解除安裝遠端執行階段",
                                    ),
                                    icons::trash(),
                                    true,
                                    ssh_row_busy,
                                    theme,
                                    move || {
                                        signals.conn_open_row_menu.set(None);
                                        signals.conn_uninstall_remove_home.set(false);
                                        signals.active_modal.set(Some(
                                            ActiveSettingsModal::ConnectionsConfirmUninstall {
                                                profile_id: pid_un.clone(),
                                                name: name_un.clone(),
                                                uses_adopted_home,
                                            },
                                        ));
                                    },
                                ));
                            }
                        }

                        let id_rm = row_id.clone();
                        let name_rm = row_name.clone();
                        let remove_disabled = transport == ConnectionTransport::Ssh
                            && (ssh_row_busy || row_connecting);
                        menu_items = menu_items.child(menu_action_item(
                            loc.tr("Remove", "移除", "移除"),
                            icons::x_mark(),
                            true,
                            remove_disabled,
                            theme,
                            move || {
                                signals.conn_open_row_menu.set(None);
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ConnectionsConfirmRemove {
                                        id: id_rm.clone(),
                                        name: name_rm.clone(),
                                        transport,
                                    },
                                ));
                            },
                        ));

                        anchored_menu_overlay(
                            &menu_anchor,
                            184.0,
                            theme,
                            move || signals.conn_open_row_menu.set(None),
                            menu_items.into_element(),
                        )
                    });

                    view()
                        .flex_shrink_0()
                        .child(menu_trigger)
                        .child(menu_overlay)
                };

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

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h.is_empty()
        || h == "localhost"
        || h == "127.0.0.1"
        || h == "::1"
        || h == "[::1]"
        || h.starts_with("127.")
}

pub fn render_operator_access_section(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
    last_consumed_reveal_seq: Signal<u64>,
) -> AnyElement {
    let has_backend_sig = computed(move || snap_sig.get().operator_access.has_backend);
    let b_root = bridge.clone();

    dynamic(move || {
        if !has_backend_sig.get() {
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

        // Top status bar, errors, and issued secret banner (reactive to snap_sig).
        let b_top = b_root.clone();
        let top_block = dynamic(move || {
            let snap = snap_sig.get();
            let op = &snap.operator_access;
            let mut top = view().w_full().flex_col().gap(px(12.0));

            let (state_label, state_color) = match op.listener_state {
                OperatorListenerState::Running => {
                    (loc.tr("Running", "运行中", "執行中"), theme.success)
                }
                OperatorListenerState::SavedNotRunning => (
                    loc.tr("Saved, not running", "已保存，未运行", "已儲存，未執行"),
                    theme.warning,
                ),
                OperatorListenerState::Error => (loc.tr("Error", "异常", "錯誤"), theme.danger),
                OperatorListenerState::Stopped => {
                    (loc.tr("Stopped", "已停止", "已停止"), theme.fg_muted)
                }
            };

            let b_ref = b_top.clone();
            top = top.child(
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
                top = top.child(callout_banner(
                    icons::alert_triangle(),
                    err.clone(),
                    theme.danger,
                    None,
                    theme,
                ));
            }

            if let Some(banner) = &op.issued_banner {
                let b_copy_tok = b_top.clone();
                let tok_copy = banner.secret.clone();
                let b_copy_mcp = b_top.clone();
                let mcp_json = mcp_config_snippet(&banner.mcp_endpoint, &banner.secret);
                let b_dismiss = b_top.clone();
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
                                move || {
                                    b_dismiss.send(SettingsCommand::OperatorDismissIssuedBanner)
                                },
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

                top = top.child(banner_card);
            }

            top.into_element()
        });

        // 1. Access Tokens card (form mounted stably so typing never drops focus).
        let header_action = dynamic(move || {
            if signals.op_create_open.get() {
                ghost_btn(
                    loc.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || {
                        signals.op_create_open.set(false);
                        signals.op_form_error.set(None);
                    },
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
                        signals.op_form_error.set(None);
                        signals.op_draft.set(OperatorTokenDraft::default());
                        signals.op_create_open.set(true);
                    },
                )
            }
        });

        // Key the form slot only on (open, is_editing) so text_fields stay mounted across keystrokes.
        let form_mode_sig = computed(move || {
            if signals.op_create_open.get() {
                Some(signals.op_draft.get().editing_principal_id.is_some())
            } else {
                None
            }
        });
        let b_form = b_root.clone();
        let token_form_slot = dynamic(move || {
            if let Some(is_editing) = form_mode_sig.get() {
                card_block(
                    render_operator_token_form(
                        is_editing,
                        snap_sig,
                        loc,
                        signals,
                        &b_form,
                        theme,
                    ),
                    false,
                    theme,
                )
            } else {
                view().into_element()
            }
        });

        let b_list = b_root.clone();
        let principals_list = dynamic(move || {
            let snap = snap_sig.get();
            let op = &snap.operator_access;
            let create_open = signals.op_create_open.get();
            let confirm_state = signals.op_confirm.get();

            let mut list = view().w_full().flex_col().gap(px(2.0));
            if op.principals.is_empty() && !create_open {
                list = list.child(card_block(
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
                    list = list.child(card_block(
                        render_operator_principal_row(
                            principal,
                            snap.now_ms,
                            loc,
                            confirm_state.as_ref(),
                            op.busy_principal_id.as_deref(),
                            signals,
                            &b_list,
                            theme,
                        ),
                        false,
                        theme,
                    ));
                }
            }
            list.into_element()
        });

        let tokens_card = settings_card(
            Some(loc.tr("Access tokens", "访问令牌", "存取權杖")),
            Some(loc.tr(
                "Issue least-privilege bearer tokens for MCP clients and HTTP operators.",
                "为 MCP 客户端和 HTTP 调用方签发最小权限 Bearer 令牌。",
                "為 MCP 用戶端與 HTTP 呼叫端簽發最小權限 Bearer 權杖。",
            )),
            Some(header_action.into_element()),
            vec![token_form_slot.into_element(), principals_list.into_element()],
            theme,
        );

        // 2. Listener configuration card (focus-stable inputs).
        let listener_card = render_operator_listener_card(
            snap_sig,
            loc,
            signals,
            &b_root,
            theme,
            last_consumed_reveal_seq,
        );

        // 3. Recent activity card (up to 50 audit rows, reactive).
        let audit_card = dynamic(move || {
            let snap = snap_sig.get();
            let op = &snap.operator_access;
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
                        let outcome_label = match entry.outcome.as_str() {
                            "ok" => loc.tr("OK", "成功", "成功").to_string(),
                            "allowed" => loc.tr("Allowed", "已允许", "已允許").to_string(),
                            "success" => loc.tr("Success", "成功", "成功").to_string(),
                            "denied" => loc.tr("Denied", "已拒绝", "已拒絕").to_string(),
                            "error" => loc.tr("Error", "错误", "錯誤").to_string(),
                            "failed" => loc.tr("Failed", "失败", "失敗").to_string(),
                            "rate_limited" => {
                                loc.tr("Rate limited", "已限流", "已限流").to_string()
                            }
                            other => other.to_string(),
                        };
                        let principal_display = if entry.principal_name == "system" {
                            loc.tr("System", "系统", "系統").to_string()
                        } else {
                            entry.principal_name.clone()
                        };
                        let mut badge_row = view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                text(principal_display)
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(muted_pill(entry.action.clone(), true, theme))
                            .child(status_badge(outcome_label, outcome_color));
                        if entry.duration_ms > 0 {
                            badge_row =
                                badge_row.child(muted_pill(format!("{}ms", entry.duration_ms), true, theme));
                        }

                        let mut left = view()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(badge_row);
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

            settings_card(
                Some(loc.tr("Recent activity", "近期活动", "近期活動")),
                None,
                None,
                audit_items,
                theme,
            )
            .into_element()
        });

        view()
            .w_full()
            .flex_col()
            .gap(px(16.0))
            .child(top_block)
            .child(tokens_card)
            .child(listener_card)
            .child(audit_card)
            .into_element()
    })
    .into_element()
}

fn render_operator_token_form(
    is_editing: bool,
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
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
                    move || signals.op_draft.get().name,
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
                        let mut d = signals.op_draft.get_untracked();
                        d.name = v;
                        signals.op_draft.set(d);
                        signals.op_form_error.set(None);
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
                    text(loc.tr("Expires in (days)", "有效期（天）", "有效期（天）"))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                )
                .child(text_field(
                    move || signals.op_draft.get().ttl_days_str,
                    "90",
                    true,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        let mut d = signals.op_draft.get_untracked();
                        d.ttl_days_str = v;
                        signals.op_draft.set(d);
                        signals.op_form_error.set(None);
                    },
                )),
        );
    }
    form = form.child(name_row);

    // Role presets, permissions matrix, and default approval policy (no text inputs inside).
    let permissions_block = dynamic(move || {
        let draft = signals.op_draft.get();
        let mut col = view().w_full().flex_col().gap(px(12.0));

        let presets: [(&str, &[&str], OperatorApprovalDefault); 4] = [
            (
                loc.tr("Observer", "只读观察者", "唯讀觀察者"),
                OPERATOR_ROLE_OBSERVER_SCOPES,
                OperatorApprovalDefault::Ask,
            ),
            (
                loc.tr("Operator", "标准操作员", "標準操作員"),
                OPERATOR_ROLE_OPERATOR_SCOPES,
                OperatorApprovalDefault::Ask,
            ),
            (
                loc.tr("Approver", "审批员", "核准員"),
                OPERATOR_ROLE_APPROVER_SCOPES,
                OperatorApprovalDefault::Allow,
            ),
            (
                loc.tr("Admin", "管理员", "管理員"),
                OPERATOR_ROLE_ADMIN_SCOPES,
                OperatorApprovalDefault::Allow,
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
        for (label, scopes, preset_policy) in presets {
            let is_exact = draft.scopes.len() == scopes.len()
                && scopes.iter().all(|s| draft.scopes.contains(*s));
            preset_row = preset_row.child(ghost_btn(
                label,
                None,
                is_exact,
                false,
                26.0,
                theme,
                move || {
                    let mut d = signals.op_draft.get_untracked();
                    d.scopes = scopes.iter().map(|s| (*s).to_string()).collect();
                    d.default_approval_policy = Some(preset_policy);
                    signals.op_draft.set(d);
                    signals.op_form_error.set(None);
                },
            ));
        }
        col = col.child(preset_row);

        let scopes_expanded = draft.scopes_expanded;
        let scope_count = draft.scopes.len();
        let scopes_label = loc.tr_fmt(
            "Permissions ({count}/27)",
            "细粒度权限（{count}/27）",
            "細粒度權限（{count}/27）",
            &[("count", scope_count.to_string())],
        );
        col = col.child(ghost_btn(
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
                let mut d = signals.op_draft.get_untracked();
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
                            let mut d = signals.op_draft.get_untracked();
                            if d.scopes.contains(&sid) {
                                d.scopes.remove(&sid);
                            } else {
                                d.scopes.insert(sid.clone());
                            }
                            signals.op_draft.set(d);
                            signals.op_form_error.set(None);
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
            col = col.child(matrix);
        }

        let policy_idx = match draft.default_approval_policy {
            None => 0,
            Some(OperatorApprovalDefault::Allow) => 1,
            Some(OperatorApprovalDefault::Ask) => 2,
            Some(OperatorApprovalDefault::Deny) => 3,
        };
        col = col.child(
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
                        let mut d = signals.op_draft.get_untracked();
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

        col.into_element()
    });
    form = form.child(permissions_block);

    // Scope allowlists & rate limit inputs (mounted stably outside dynamic).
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
                        move || signals.op_draft.get().allowed_workspaces_csv,
                        loc.tr("All workspaces", "全部工作区", "全部工作區"),
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            let mut d = signals.op_draft.get_untracked();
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
                        move || signals.op_draft.get().allowed_agents_csv,
                        loc.tr("All agents", "全部 Agent", "全部 Agent"),
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            let mut d = signals.op_draft.get_untracked();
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
                        move || signals.op_draft.get().rate_limit_str,
                        loc.tr("Default", "默认", "預設"),
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            let mut d = signals.op_draft.get_untracked();
                            d.rate_limit_str = v;
                            signals.op_draft.set(d);
                            signals.op_form_error.set(None);
                        },
                    )),
            ),
    );

    let b_footer = bridge.clone();
    form = form.child(dynamic(move || {
        let snap = snap_sig.get();
        let op = &snap.operator_access;
        let busy = op.issuing_token || (is_editing && op.busy_principal_id.is_some());
        let form_err = signals.op_form_error.get();
        let b_submit = b_footer.clone();

        let mut footer_col = view().w_full().flex_col().gap(px(8.0));
        if let Some(err) = form_err {
            footer_col = footer_col.child(callout_banner(
                icons::alert_triangle(),
                err,
                theme.danger,
                None,
                theme,
            ));
        }

        footer_col = footer_col.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    loc.tr("Cancel", "取消", "取消"),
                    None,
                    busy,
                    true,
                    28.0,
                    theme,
                    move || {
                        signals.op_create_open.set(false);
                        signals.op_form_error.set(None);
                    },
                ))
                .child(primary_btn(
                    if busy {
                        if is_editing {
                            loc.tr("Saving", "保存中", "儲存中")
                        } else {
                            loc.tr("Issuing", "签发中", "簽發中")
                        }
                    } else if is_editing {
                        loc.tr("Save changes", "保存修改", "儲存變更")
                    } else {
                        loc.tr("Issue token", "签发令牌", "簽發權杖")
                    },
                    None,
                    busy,
                    28.0,
                    theme,
                    move || {
                        let d = signals.op_draft.get_untracked();
                        let name = d.name.trim().to_string();
                        if name.is_empty() {
                            signals.op_form_error.set(Some(
                                loc.tr(
                                    "Enter a display name for the access token.",
                                    "请为访问令牌输入显示名称。",
                                    "請為存取權杖輸入顯示名稱。",
                                )
                                .to_string(),
                            ));
                            return;
                        }
                        if d.scopes.is_empty() {
                            signals.op_form_error.set(Some(
                                loc.tr(
                                    "Select at least one permission scope.",
                                    "请至少勾选一项权限。",
                                    "請至少勾選一項權限。",
                                )
                                .to_string(),
                            ));
                            return;
                        }
                        let rate_limit = if d.rate_limit_str.trim().is_empty() {
                            None
                        } else {
                            match d.rate_limit_str.trim().parse::<u32>() {
                                Ok(v) if v > 0 => Some(v),
                                _ => {
                                    signals.op_form_error.set(Some(
                                        loc.tr(
                                            "Rate limit must be a positive integer.",
                                            "速率限制必须为正整数。",
                                            "速率限制必須為正整數。",
                                        )
                                        .to_string(),
                                    ));
                                    return;
                                }
                            }
                        };
                        let scopes: Vec<String> = d.scopes.into_iter().collect();
                        if let Some(pid) = d.editing_principal_id {
                            signals.op_form_error.set(None);
                            b_submit.send(SettingsCommand::OperatorUpdatePrincipal {
                                principal_id: pid,
                                name,
                                scopes,
                                default_approval_policy: d.default_approval_policy,
                                allowed_workspaces_csv: d.allowed_workspaces_csv,
                                allowed_agents_csv: d.allowed_agents_csv,
                                rate_limit_per_minute: rate_limit,
                            });
                        } else {
                            let ttl_days = match d.ttl_days_str.trim().parse::<u32>() {
                                Ok(v) if v > 0 => v,
                                _ => {
                                    signals.op_form_error.set(Some(
                                        loc.tr(
                                            "Expiration must be a positive number of days (e.g. 90).",
                                            "有效期必须为正整数天（例如 90）。",
                                            "有效期必須為正整數天（例如 90）。",
                                        )
                                        .to_string(),
                                    ));
                                    return;
                                }
                            };
                            signals.op_form_error.set(None);
                            b_submit.send(SettingsCommand::OperatorIssueToken {
                                name,
                                scopes,
                                ttl_days,
                                default_approval_policy: d.default_approval_policy,
                                allowed_workspaces_csv: d.allowed_workspaces_csv,
                                allowed_agents_csv: d.allowed_agents_csv,
                                rate_limit_per_minute: rate_limit,
                            });
                        }
                    },
                )),
        );

        footer_col.into_element()
    }));

    form.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_operator_principal_row(
    p: &OperatorPrincipalRow,
    now_ms: i64,
    loc: SettingsLocale,
    confirm_state: Option<&OperatorTokenConfirm>,
    busy_id: Option<&str>,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let busy = busy_id == Some(p.id.as_str());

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
        let b_copy = bridge.clone();
        let pid_copy = p.id.clone();
        actions = actions.child(secondary_btn(
            loc.tr("Copy", "复制", "複製"),
            Some(icons::copy()),
            p.revealing || busy,
            true,
            26.0,
            theme,
            move || b_copy.send(SettingsCommand::OperatorCopySecret(pid_copy.clone())),
        ));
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
                let cur = signals.op_open_row_menu.get_untracked();
                if cur.as_deref() == Some(pid_toggle.as_str()) {
                    signals.op_open_row_menu.set(None);
                } else {
                    signals.close_popovers();
                    signals.op_open_row_menu.set(Some(pid_toggle.clone()));
                }
            },
        ));
    let pid_menu = p.id.clone();
    let pname_menu = p.name.clone();
    let revoked = p.revoked;
    let draft_edit = (!revoked).then(|| OperatorTokenDraft {
        editing_principal_id: Some(p.id.clone()),
        name: p.name.clone(),
        ttl_days_str: String::new(),
        scopes: p.scopes.iter().cloned().collect(),
        default_approval_policy: p.default_approval_policy,
        allowed_workspaces_csv: p.allowed_workspaces.join(", "),
        allowed_agents_csv: p.allowed_agents.join(", "),
        rate_limit_str: p
            .rate_limit_per_minute
            .map(|n| n.to_string())
            .unwrap_or_default(),
        scopes_expanded: true,
    });
    let op_menu_overlay = dynamic(move || {
        if signals.op_open_row_menu.get().as_deref() != Some(pid_menu.as_str()) {
            return view().size(px(0.0)).into_element();
        }

        let mut menu_items = view().w_full().flex_col().gap(px(2.0));

        if let Some(draft_edit) = draft_edit.clone() {
            menu_items = menu_items.child(menu_action_item(
                loc.tr("Edit", "编辑", "編輯"),
                icons::pencil(),
                false,
                false,
                theme,
                move || {
                    signals.op_open_row_menu.set(None);
                    signals.op_form_error.set(None);
                    signals.op_draft.set(draft_edit.clone());
                    signals.op_create_open.set(true);
                },
            ));

            let pid_rot = pid_menu.clone();
            let pname_rot = pname_menu.clone();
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

            let pid_rev = pid_menu.clone();
            let pname_rev = pname_menu.clone();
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

        // Backend requires tokens to be revoked before permanent deletion.
        let pid_del = pid_menu.clone();
        let pname_del = pname_menu.clone();
        menu_items = menu_items.child(menu_action_item(
            loc.tr("Delete", "删除", "刪除"),
            icons::trash(),
            true,
            !revoked,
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

        anchored_menu_overlay(
            &op_menu_anchor,
            164.0,
            theme,
            move || signals.op_open_row_menu.set(None),
            menu_items.into_element(),
        )
    });

    let menu_box = view()
        .flex_shrink_0()
        .child(op_menu_trigger)
        .child(op_menu_overlay);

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

    if !p.revoked {
        if p.default_approval_policy == Some(OperatorApprovalDefault::Deny) {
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
        } else if p.scopes.iter().any(|s| s == "approvals.resolve")
            && p.default_approval_policy != Some(OperatorApprovalDefault::Allow)
        {
            wrapper = wrapper.child(callout_banner(
                icons::alert_triangle(),
                loc.tr(
                    "This token can resolve approvals, but its default approval policy is not Allow — delegated calls may still wait for manual confirmation.",
                    "此令牌拥有处理审批权限，但默认审批策略未设为「允许」，调用仍可能等待人工确认。",
                    "此權杖擁有處理核准權限，但預設核准策略未設為「允許」，呼叫仍可能等待人工確認。",
                ),
                theme.warning,
                None,
                theme,
            ));
        }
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

fn validate_and_submit_listener(
    draft: &OperatorListenerDraft,
    force_enable: bool,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
) {
    let bind_address = draft.bind_address.trim().to_string();
    if bind_address.is_empty() {
        signals.op_listener_error.set(Some(
            loc.tr(
                "Bind address must not be empty.",
                "监听地址不能为空。",
                "監聽位址不能為空。",
            )
            .to_string(),
        ));
        return;
    }
    let port = match draft.port_str.trim().parse::<u16>() {
        Ok(p) if p > 0 => p,
        _ => {
            signals.op_listener_error.set(Some(
                loc.tr(
                    "Port must be a number between 1 and 65535.",
                    "端口必须是 1 到 65535 之间的整数。",
                    "連接埠必須是 1 到 65535 之間的整數。",
                )
                .to_string(),
            ));
            return;
        }
    };
    let rate_limit = match draft.default_rate_limit_str.trim().parse::<u32>() {
        Ok(r) if r > 0 => r,
        _ => {
            signals.op_listener_error.set(Some(
                loc.tr(
                    "Default rate limit must be a positive integer.",
                    "默认速率限制必须为正整数。",
                    "預設速率限制必須為正整數。",
                )
                .to_string(),
            ));
            return;
        }
    };
    if !is_loopback_host(&bind_address) && !draft.public_mode {
        signals.op_listener_error.set(Some(
            loc.tr(
                "Enable Public network mode before binding to a non-loopback address.",
                "绑定非回环地址前，请先开启「公开网络模式」。",
                "繫結非迴路位址前，請先開啟「公開網路模式」。",
            )
            .to_string(),
        ));
        return;
    }
    signals.op_listener_error.set(None);
    bridge.send(SettingsCommand::OperatorSaveConfig {
        enabled: if force_enable { true } else { draft.enabled },
        bind_address,
        port,
        public_mode: draft.public_mode,
        allowed_hosts_csv: draft.allowed_hosts_csv.trim().to_string(),
        allowed_origins_csv: draft.allowed_origins_csv.trim().to_string(),
        default_rate_limit_per_minute: rate_limit,
    });
}

fn render_operator_listener_card(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
    last_consumed_reveal_seq: Signal<u64>,
) -> AnyElement {
    // Row 1: Allow external clients toggle (reactive highlight + reveal).
    let enable_row = dynamic(move || {
        let reveal_seq = signals.highlight_reveal_seq.get();
        let should_reveal = reveal_seq != last_consumed_reveal_seq.get_untracked();
        if should_reveal {
            last_consumed_reveal_seq.set(reveal_seq);
        }
        begin_page_render(12, should_reveal);

        let enabled = signals.op_listener_draft.get().enabled;
        card_block(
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
                .child(toggle_switch(enabled, false, theme, move || {
                    let mut next = signals.op_listener_draft.get_untracked();
                    next.initialized = true;
                    next.enabled = !next.enabled;
                    signals.op_listener_draft.set(next);
                    signals.op_listener_error.set(None);
                }))
                .into_element(),
            is_highlighted(loc.tr("External control", "外部控制", "外部控制"), signals)
                || is_highlighted(
                    loc.tr(
                        "Allow external clients",
                        "允许外部客户端接入",
                        "允許外部用戶端接入",
                    ),
                    signals,
                ),
            theme,
        )
    });

    // Row 2: Bind address & Port inputs (stably mounted!) + dynamic preview & security callout.
    let b_copy_ep = bridge.clone();
    let endpoint_and_security = dynamic(move || {
        let draft = signals.op_listener_draft.get();
        let host = if draft.bind_address.trim().is_empty() {
            "127.0.0.1"
        } else {
            draft.bind_address.trim()
        };
        let endpoint_preview = format!("http://{host}:{}/operator/mcp", draft.port_str.trim());
        let ep_copy = endpoint_preview.clone();
        let ep_notice = loc
            .tr("Endpoint copied", "已复制地址", "已複製端點")
            .to_string();
        let b_ep = b_copy_ep.clone();

        let security_el: AnyElement = if !is_loopback_host(&draft.bind_address)
            && !draft.public_mode
        {
            callout_banner(
                icons::alert_triangle(),
                loc.tr(
                    "Non-loopback bind address requires Public network mode to be enabled before saving.",
                    "绑定非回环地址前，必须先开启「公开网络模式」。",
                    "繫結非迴路位址前，必須先開啟「公開網路模式」。",
                ),
                theme.warning,
                None,
                theme,
            )
        } else if draft.public_mode && draft.allowed_hosts_csv.trim().is_empty() {
            callout_banner(
                icons::alert_triangle(),
                loc.tr(
                    "Public network mode is enabled with no Allowed hosts restriction — add trusted hostnames or place behind a reverse proxy.",
                    "已开启公开网络模式且未限制允许的 Host，请配置可信域名或配合反向代理使用。",
                    "已開啟公開網路模式且未限制允許的 Host，請設定可信網域或搭配反向代理使用。",
                ),
                theme.warning,
                None,
                theme,
            )
        } else if draft.public_mode {
            callout_banner(
                icons::shield_alert(),
                loc.tr(
                    "Public network mode exposes this endpoint beyond localhost. Keep bearer tokens least-privileged and rotate regularly.",
                    "公开网络模式会将接口暴露到本机之外，请遵循最小权限原则并定期轮换令牌。",
                    "公開網路模式會將端點暴露於本機之外，請遵循最小權限原則並定期輪換權杖。",
                ),
                theme.warning,
                None,
                theme,
            )
        } else {
            text(loc.tr(
                "Loopback only (accessible from this machine).",
                "仅限本机回环访问。",
                "僅限本機迴路存取。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted)
            .into_element()
        };

        view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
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
                            b_ep.send(SettingsCommand::CopyToClipboard {
                                text: ep_copy.clone(),
                                notice: Some(ep_notice.clone()),
                            });
                        },
                    )),
            )
            .child(security_el)
            .into_element()
    });

    let bind_row = card_block(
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
                                move || signals.op_listener_draft.get().bind_address,
                                "127.0.0.1",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = signals.op_listener_draft.get_untracked();
                                    next.initialized = true;
                                    next.bind_address = v;
                                    signals.op_listener_draft.set(next);
                                    signals.op_listener_error.set(None);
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
                                move || signals.op_listener_draft.get().port_str,
                                "7842",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = signals.op_listener_draft.get_untracked();
                                    next.initialized = true;
                                    next.port_str = v;
                                    signals.op_listener_draft.set(next);
                                    signals.op_listener_error.set(None);
                                },
                            )),
                    ),
            )
            .child(endpoint_and_security)
            .into_element(),
        false,
        theme,
    );

    // Row 3: Advanced security & rate limits + footer buttons (focus-stable inputs).
    let adv_expanded_sig = computed(move || signals.op_listener_draft.get().advanced_expanded);
    let adv_toggle = dynamic(move || {
        let expanded = adv_expanded_sig.get();
        ghost_btn(
            loc.tr(
                "Advanced security & rate limits",
                "高级安全与速率限制",
                "進階安全性與速率限制",
            ),
            Some(if expanded {
                icons::chevron_up()
            } else {
                icons::chevron_down()
            }),
            expanded,
            false,
            28.0,
            theme,
            move || {
                let mut next = signals.op_listener_draft.get_untracked();
                next.initialized = true;
                next.advanced_expanded = !next.advanced_expanded;
                signals.op_listener_draft.set(next);
            },
        )
    });

    let adv_fields = dynamic(move || {
        if !adv_expanded_sig.get() {
            return view().into_element();
        }
        let public_toggle = dynamic(move || {
            let public_mode = signals.op_listener_draft.get().public_mode;
            toggle_switch(public_mode, false, theme, move || {
                let mut next = signals.op_listener_draft.get_untracked();
                next.initialized = true;
                next.public_mode = !next.public_mode;
                signals.op_listener_draft.set(next);
                signals.op_listener_error.set(None);
            })
        });

        view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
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
                    .child(public_toggle),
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
                                text(loc.tr(
                                    "Allowed hosts (CSV)",
                                    "允许的 Host（逗号分隔）",
                                    "允許的 Host（逗號分隔）",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                move || signals.op_listener_draft.get().allowed_hosts_csv,
                                "127.0.0.1, localhost",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = signals.op_listener_draft.get_untracked();
                                    next.initialized = true;
                                    next.allowed_hosts_csv = v;
                                    signals.op_listener_draft.set(next);
                                    signals.op_listener_error.set(None);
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
                                text(loc.tr(
                                    "Allowed CORS origins (CSV)",
                                    "允许的 Origin（逗号分隔）",
                                    "允許的 Origin（逗號分隔）",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                move || signals.op_listener_draft.get().allowed_origins_csv,
                                loc.tr("None (same-origin only)", "无（仅同源）", "無（僅同源）"),
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = signals.op_listener_draft.get_untracked();
                                    next.initialized = true;
                                    next.allowed_origins_csv = v;
                                    signals.op_listener_draft.set(next);
                                    signals.op_listener_error.set(None);
                                },
                            )),
                    )
                    .child(
                        view()
                            .w(px(140.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr(
                                    "Default rate limit / min",
                                    "默认速率 / 分钟",
                                    "預設速率 / 分鐘",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary),
                            )
                            .child(text_field(
                                move || signals.op_listener_draft.get().default_rate_limit_str,
                                "120",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    let mut next = signals.op_listener_draft.get_untracked();
                                    next.initialized = true;
                                    next.default_rate_limit_str = v;
                                    signals.op_listener_draft.set(next);
                                    signals.op_listener_error.set(None);
                                },
                            )),
                    ),
            )
            .into_element()
    });

    let b_footer = bridge.clone();
    let listener_footer = dynamic(move || {
        let snap = snap_sig.get();
        let op = &snap.operator_access;
        let draft = signals.op_listener_draft.get();
        let err = signals.op_listener_error.get();

        let dirty = draft.initialized
            && (draft.enabled != op.enabled
                || draft.bind_address.trim() != op.bind_address
                || draft.port_str.trim() != op.port.to_string()
                || draft.public_mode != op.public_mode
                || draft.allowed_hosts_csv.trim() != op.allowed_hosts_csv
                || draft.allowed_origins_csv.trim() != op.allowed_origins_csv
                || draft.default_rate_limit_str.trim()
                    != op.default_rate_limit_per_minute.to_string());
        let saved_not_running = op.listener_state == OperatorListenerState::SavedNotRunning;

        if !dirty && !saved_not_running && err.is_none() {
            return view().into_element();
        }

        let mut col = view().w_full().flex_col().gap(px(8.0));
        if let Some(msg) = err {
            col = col.child(callout_banner(
                icons::alert_triangle(),
                msg,
                theme.danger,
                None,
                theme,
            ));
        }

        if dirty {
            let b_save = b_footer.clone();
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
            col = col.child(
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
                        move || {
                            signals.op_listener_draft.set(reset_op.clone());
                            signals.op_listener_error.set(None);
                        },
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
                            let cur = signals.op_listener_draft.get_untracked();
                            validate_and_submit_listener(&cur, false, loc, signals, &b_save);
                        },
                    )),
            );
        } else if saved_not_running {
            let b_start = b_footer.clone();
            col = col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        text(loc.tr(
                            "Configuration is saved and enabled, but the listener is not currently running.",
                            "配置已保存并启用，但监听服务当前未运行。",
                            "設定已儲存並啟用，但監聽服務目前未執行。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.warning),
                    )
                    .child(primary_btn(
                        if op.saving_config {
                            loc.tr("Starting", "启动中", "啟動中")
                        } else {
                            loc.tr("Start listener", "启动监听", "啟動監聽")
                        },
                        None,
                        op.saving_config,
                        28.0,
                        theme,
                        move || {
                            let cur = signals.op_listener_draft.get_untracked();
                            validate_and_submit_listener(&cur, true, loc, signals, &b_start);
                        },
                    )),
            );
        }

        col.into_element()
    });

    let adv_row = card_block(
        view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
            .child(adv_toggle)
            .child(adv_fields)
            .child(listener_footer)
            .into_element(),
        false,
        theme,
    );

    settings_card(
        Some(loc.tr("Listener configuration", "监听服务配置", "監聽服務設定")),
        None,
        None,
        vec![enable_row.into_element(), bind_row, adv_row],
        theme,
    )
    .into_element()
}

// ===========================================================================
// IM Channels (Beta) — Master-Detail Split Layout
// ===========================================================================

pub fn render_channels_section(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
    wide_split_sig: Memo<bool>,
) -> AnyElement {
    let has_backend_sig = computed(move || snap_sig.get().im_channels.has_backend);
    let unavailable_sig = computed(move || snap_sig.get().im_channels.unavailable);
    let has_channels_sig = computed(move || !snap_sig.get().im_channels.channels.is_empty());
    let b_root = bridge.clone();

    dynamic(move || {
        if !has_backend_sig.get() {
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
                        is_highlighted(loc.tr("IM channels", "IM 渠道", "IM 頻道"), signals),
                        theme,
                    )],
                    theme,
                ))
                .into_element();
        }

        if unavailable_sig.get() {
            return view()
                .w_full()
                .max_w(px(820.0))
                .p(px(24.0))
                .flex_col()
                .gap(px(16.0))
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
                .child(settings_card(
                    None,
                    None,
                    None,
                    vec![card_block(
                        callout_banner(
                            icons::info(),
                            loc.tr(
                                "IM channel management is not supported by this runtime version. Update the remote runtime or switch to Local.",
                                "当前远程运行时版本暂不支持通过客户端管理 IM 渠道。请升级远程运行时或切换回本机。",
                                "目前遠端執行階段版本暫不支援透過用戶端管理 IM 頻道。請升級遠端執行階段或切換回本機。",
                            ),
                            theme.info,
                            None,
                            theme,
                        ),
                        is_highlighted(loc.tr("IM channels", "IM 渠道", "IM 頻道"), signals),
                        theme,
                    )],
                    theme,
                ))
                .into_element();
        }

        let b_hdr = b_root.clone();
        let make_top_section = move || {
            let b_ref_outer = b_hdr.clone();
            let header_actions = dynamic(move || {
                let loading = snap_sig.get().im_channels.loading;
                let create_open = signals.im_create_open.get();
                let b_ref = b_ref_outer.clone();

                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(secondary_btn(
                        loc.tr("Refresh", "刷新", "重新整理"),
                        Some(icons::refresh()),
                        loading,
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
                            move || {
                                signals.im_create_open.set(false);
                                signals.im_create_error.set(None);
                            },
                        )
                    } else {
                        primary_btn(
                            loc.tr("Add channel", "添加渠道", "新增管道"),
                            Some(icons::plus()),
                            false,
                            28.0,
                            theme,
                            move || {
                                signals.im_create_kind.set("telegram".to_string());
                                signals.im_name_draft.set(String::new());
                                signals.im_token_draft.set(String::new());
                                signals.im_chat_id_draft.set(String::new());
                                signals.im_topic_mode_draft.set(false);
                                signals.im_plugin_choice.set(None);
                                signals.im_plugin_require_mention.set(true);
                                signals.im_create_error.set(None);
                                signals.im_create_open.set(true);
                            },
                        )
                    })
                    .into_element()
            });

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
                .child(header_actions);

            let top_err = dynamic(move || {
                if let Some(err) = snap_sig.get().im_channels.error.as_ref() {
                    callout_banner(
                        icons::alert_triangle(),
                        err.clone(),
                        theme.danger,
                        None,
                        theme,
                    )
                } else {
                    view().into_element()
                }
            });

            let b_form = b_hdr.clone();
            let create_form = dynamic(move || {
                if signals.im_create_open.get() {
                    render_im_create_form(snap_sig, loc, signals, &b_form, theme)
                } else {
                    view().into_element()
                }
            });

            view()
                .w_full()
                .flex_col()
                .gap(px(12.0))
                .child(header_bar)
                .child(top_err)
                .child(create_form)
        };

        let make_lane = move || {
            dynamic(move || {
                let snap = snap_sig.get();
                let im = &snap.im_channels;
                let selected_id = signals
                    .im_selected_channel_id
                    .get()
                    .filter(|id| im.channels.iter().any(|c| &c.id == id))
                    .or_else(|| im.channels.first().map(|c| c.id.clone()));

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
                    let secret_label = if ch.secret_configured {
                        loc.tr("Secret configured", "密钥已配置", "金鑰已設定")
                    } else {
                        loc.tr("Secret missing", "未配置密钥", "未設定金鑰")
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
                                text(format!("{} · {}", ch.kind_label, secret_label))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    );
                }
                lane.into_element()
            })
        };

        let b_det = b_root.clone();
        let make_detail = move || {
            let b_det = b_det.clone();
            dynamic(move || {
                let snap = snap_sig.get();
                let im = &snap.im_channels;
                let selected_id = signals
                    .im_selected_channel_id
                    .get()
                    .filter(|id| im.channels.iter().any(|c| &c.id == id))
                    .or_else(|| im.channels.first().map(|c| c.id.clone()));

                selected_id
                    .as_deref()
                    .and_then(|id| im.channels.iter().find(|c| c.id == id))
                    .map(|ch| render_im_channel_detail(ch, &snap, signals, &b_det, theme))
                    .unwrap_or_else(|| view().into_element())
            })
        };

        // Key scroll containers ONLY on (has_channels, wide_split) so scroll never resets on updates.
        let layout_mode_sig = computed(move || (has_channels_sig.get(), wide_split_sig.get()));
        let make_top = make_top_section;
        dynamic(move || {
            let (has_channels, wide_split) = layout_mode_sig.get();
            if !has_channels {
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
                            .child(make_top())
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
                                                "Add a Telegram bot or a plugin IM connector to chat with Vibex sessions remotely.",
                                                "添加 Telegram 机器人或插件消息连接器，即可在聊天软件中远程对话与审批。",
                                                "新增 Telegram 機器人或外掛訊息連接器，即可在通訊軟體中遠端對話與核准。",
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

            if wide_split {
                view()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_col()
                    .gap(px(12.0))
                    .p(px(20.0))
                    .child(make_top())
                    .child(
                        view()
                            .w_full()
                            .flex_1()
                            .min_h(px(0.0))
                            .flex_row()
                            .gap(px(14.0))
                            .child(
                                scroll()
                                    .w(px(224.0))
                                    .flex_shrink_0()
                                    .h_full()
                                    .child(make_lane()),
                            )
                            .child(scroll().flex_1().min_w(px(0.0)).h_full().child(make_detail())),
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
                            .child(make_top())
                            .child(make_lane())
                            .child(make_detail()),
                    )
                    .into_element()
            }
        })
        .into_element()
    })
    .into_element()
}

fn render_im_create_form(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_outer = bridge.clone();
    dynamic(move || {
        let snap = snap_sig.get();
        let creating = snap.im_channels.creating;
        let plugin_options = &snap.im_channels.available_plugin_channels;
        let kind = signals.im_create_kind.get();
        let is_plugin = kind == "plugin";

        let kind_switcher = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(if !is_plugin {
                primary_btn("Telegram", None, false, 26.0, theme, || {})
            } else {
                secondary_btn("Telegram", None, false, false, 26.0, theme, move || {
                    signals.im_create_kind.set("telegram".to_string());
                    signals.im_create_error.set(None);
                })
            })
            .child(if is_plugin {
                primary_btn(
                    loc.tr("Plugin connector", "插件连接器", "外掛連接器"),
                    None,
                    false,
                    26.0,
                    theme,
                    || {},
                )
            } else {
                let first_opt = plugin_options
                    .first()
                    .map(|o| (o.plugin_id.clone(), o.channel_id.clone()));
                secondary_btn(
                    loc.tr("Plugin connector", "插件连接器", "外掛連接器"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || {
                        signals.im_create_kind.set("plugin".to_string());
                        if signals.im_plugin_choice.get_untracked().is_none() {
                            signals.im_plugin_choice.set(first_opt.clone());
                        }
                        signals.im_create_error.set(None);
                    },
                )
            });

        let err = signals.im_create_error.get();
        let b_sub = b_outer.clone();

        let body_fields = if is_plugin {
            if plugin_options.is_empty() {
                callout_banner(
                    icons::info(),
                    loc.tr(
                        "No enabled plugin declares an IM channel connector (contributes.imChannels). Install and enable a Slack, Discord, WeCom, or DingTalk connector plugin in Config Center -> Plugins first.",
                        "当前没有已启用的插件声明消息渠道连接器（contributes.imChannels）。请先在“配置中心 → 插件”中安装并启用 Slack / Discord / 企微 / 钉钉等连接器插件。",
                        "目前沒有已啟用的外掛聲明訊息管道連接器（contributes.imChannels）。請先在「設定中心 → 外掛」中安裝並啟用 Slack / Discord / 企微 / 釘釘等連接器外掛。",
                    ),
                    theme.fg_muted,
                    None,
                    theme,
                )
            } else {
                let selected_pair = signals.im_plugin_choice.get().or_else(|| {
                    plugin_options
                        .first()
                        .map(|o| (o.plugin_id.clone(), o.channel_id.clone()))
                });
                let mut opt_row = view().w_full().flex_row().flex_wrap().gap(px(6.0));
                for opt in plugin_options {
                    let pair = (opt.plugin_id.clone(), opt.channel_id.clone());
                    let active = selected_pair.as_ref() == Some(&pair);
                    let label = format!("{} · {}", opt.plugin_name, opt.display_name);
                    opt_row = opt_row.child(if active {
                        primary_btn(label, None, false, 26.0, theme, || {})
                    } else {
                        let pair_set = pair.clone();
                        secondary_btn(label, None, false, false, 26.0, theme, move || {
                            signals.im_plugin_choice.set(Some(pair_set.clone()));
                            signals.im_create_error.set(None);
                        })
                    });
                }
                let mention_on = signals.im_plugin_require_mention.get();
                let mention_toggle = toggle_switch(mention_on, false, theme, move || {
                    signals
                        .im_plugin_require_mention
                        .set(!signals.im_plugin_require_mention.get_untracked());
                });
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                text(loc.tr(
                                    "Connector provider",
                                    "选择插件连接器",
                                    "選擇外掛連接器",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg_secondary),
                            )
                            .child(opt_row),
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
                                        text(loc.tr("Channel name", "渠道名称", "管道名稱"))
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_secondary),
                                    )
                                    .child(text_field(
                                        move || signals.im_name_draft.get(),
                                        loc.tr(
                                            "Engineering Slack",
                                            "研发群 Slack",
                                            "研發群 Slack",
                                        ),
                                        false,
                                        false,
                                        false,
                                        None,
                                        theme,
                                        move |v| {
                                            signals.im_name_draft.set(v);
                                            signals.im_create_error.set(None);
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
                                        text(loc.tr(
                                            "Default Chat / Channel ID (optional)",
                                            "默认会话 / 频道 ID（可选）",
                                            "預設對話 / 頻道 ID（選填）",
                                        ))
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_secondary),
                                    )
                                    .child(text_field(
                                        move || signals.im_chat_id_draft.get(),
                                        "C0123456789",
                                        true,
                                        false,
                                        false,
                                        None,
                                        theme,
                                        move |v| {
                                            signals.im_chat_id_draft.set(v);
                                            signals.im_create_error.set(None);
                                        },
                                    )),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                text(loc.tr(
                                    "Require @mention or slash command in group chats",
                                    "群聊中仅响应 @提及 或斜杠命令",
                                    "群組中僅回應 @提及 或斜線指令",
                                ))
                                .text_size(px(12.0))
                                .text_color(theme.fg_secondary),
                            )
                            .child(mention_toggle),
                    )
                    .into_element()
            }
        } else {
            let topic_mode = signals.im_topic_mode_draft.get();
            let topic_toggle = toggle_switch(topic_mode, false, theme, move || {
                signals
                    .im_topic_mode_draft
                    .set(!signals.im_topic_mode_draft.get_untracked());
            });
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
                                    move || signals.im_name_draft.get(),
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
                                    move |v| {
                                        signals.im_name_draft.set(v);
                                        signals.im_create_error.set(None);
                                    },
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
                                    move || signals.im_token_draft.get(),
                                    "123456:ABC-DEF...",
                                    true,
                                    true,
                                    false,
                                    None,
                                    theme,
                                    move |v| {
                                        signals.im_token_draft.set(v);
                                        signals.im_create_error.set(None);
                                    },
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
                                    text(loc.tr("Chat ID", "Chat ID", "Chat ID"))
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_secondary),
                                )
                                .child(text_field(
                                    move || signals.im_chat_id_draft.get(),
                                    "-1001234567890",
                                    true,
                                    false,
                                    false,
                                    None,
                                    theme,
                                    move |v| {
                                        signals.im_chat_id_draft.set(v);
                                        signals.im_create_error.set(None);
                                    },
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            text(loc.tr(
                                                "Forum topic mode",
                                                "话题分组模式",
                                                "主題分組模式",
                                            ))
                                            .text_size(px(12.0))
                                            .text_color(theme.fg_secondary),
                                        )
                                        .child(
                                            text(loc.tr(
                                                "Requires bot admin permission to manage topics in a forum supergroup.",
                                                "需在开启话题的超级群组中授予机器人管理话题的管理员权限。",
                                                "需在開啟主題的超級群組中授予機器人管理主題的管理員權限。",
                                            ))
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted),
                                        ),
                                )
                                .child(topic_toggle),
                        ),
                )
                .into_element()
        };

        let first_plugin_fallback = plugin_options
            .first()
            .map(|o| (o.plugin_id.clone(), o.channel_id.clone()));
        let submit_disabled = creating || (is_plugin && plugin_options.is_empty());

        let mut footer_col = view().w_full().flex_col().gap(px(8.0));
        if let Some(msg) = err {
            footer_col = footer_col.child(callout_banner(
                icons::alert_triangle(),
                msg,
                theme.danger,
                None,
                theme,
            ));
        }
        footer_col = footer_col.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    loc.tr("Cancel", "取消", "取消"),
                    None,
                    creating,
                    true,
                    28.0,
                    theme,
                    move || {
                        signals.im_create_open.set(false);
                        signals.im_create_error.set(None);
                    },
                ))
                .child(primary_btn(
                    if creating {
                        loc.tr("Creating", "创建中", "建立中")
                    } else {
                        loc.tr("Create channel", "创建渠道", "建立管道")
                    },
                    None,
                    submit_disabled,
                    28.0,
                    theme,
                    move || {
                        let name = signals.im_name_draft.get_untracked().trim().to_string();
                        if is_plugin {
                            let chosen = signals
                                .im_plugin_choice
                                .get_untracked()
                                .or_else(|| first_plugin_fallback.clone());
                            let Some((plugin_id, channel_id)) = chosen else {
                                signals.im_create_error.set(Some(
                                    loc.tr(
                                        "Select a plugin IM connector first.",
                                        "请先选择一个插件消息连接器。",
                                        "請先選擇一個外掛訊息連接器。",
                                    )
                                    .to_string(),
                                ));
                                return;
                            };
                            if name.is_empty() {
                                signals.im_create_error.set(Some(
                                    loc.tr(
                                        "Channel name is required.",
                                        "请填写渠道名称。",
                                        "請填寫管道名稱。",
                                    )
                                    .to_string(),
                                ));
                                return;
                            }
                            let chat_id_raw =
                                signals.im_chat_id_draft.get_untracked().trim().to_string();
                            let chat_id = (!chat_id_raw.is_empty()).then_some(chat_id_raw);
                            signals.im_create_error.set(None);
                            b_sub.send(SettingsCommand::ImChannelsCreatePlugin {
                                name,
                                plugin_id,
                                channel_id,
                                chat_id,
                                require_mention_in_groups: signals
                                    .im_plugin_require_mention
                                    .get_untracked(),
                            });
                            return;
                        }
                        let bot_token = signals.im_token_draft.get_untracked().trim().to_string();
                        let chat_id = signals.im_chat_id_draft.get_untracked().trim().to_string();
                        if name.is_empty() || bot_token.is_empty() || chat_id.is_empty() {
                            signals.im_create_error.set(Some(
                                loc.tr(
                                    "A channel name, bot token, and chat ID are all required.",
                                    "渠道名称、Bot Token 和 Chat ID 均为必填项。",
                                    "管道名稱、Bot Token 與 Chat ID 均為必填項。",
                                )
                                .to_string(),
                            ));
                            return;
                        }
                        signals.im_create_error.set(None);
                        b_sub.send(SettingsCommand::ImChannelsCreateTelegram {
                            name,
                            bot_token,
                            chat_id,
                            topic_mode: signals.im_topic_mode_draft.get_untracked(),
                        });
                    },
                )),
        );

        let card_title = if is_plugin {
            loc.tr(
                "New plugin IM channel",
                "新建插件消息渠道",
                "新增外掛訊息管道",
            )
        } else {
            loc.tr(
                "New Telegram channel",
                "新建 Telegram 渠道",
                "新增 Telegram 管道",
            )
        };
        let card_sub = if is_plugin {
            loc.tr(
                "Connect any enabled plugin declaring contributes.imChannels. Credentials remain inside the plugin's Keychain settings.",
                "挂载任意已启用且声明了 contributes.imChannels 的连接器插件。凭证继续保留在插件自己的密钥链配置中。",
                "掛載任意已啟用且聲明了 contributes.imChannels 的連接器外掛。憑證繼續保留在外掛自己的鑰匙圈設定中。",
            )
        } else {
            loc.tr(
                "Create a bot with @BotFather, then enter the bot token and target chat ID. Bot tokens are stored in your system keychain.",
                "请先通过 @BotFather 创建机器人并获取 Token，再填写目标 Chat ID。Bot Token 会安全存储在系统钥匙串中。",
                "請先透過 @BotFather 建立機器人並取得 Token，再填寫目標 Chat ID。Bot Token 會安全儲存在系統鑰匙圈中。",
            )
        };

        settings_card(
            Some(card_title),
            Some(card_sub),
            None,
            vec![card_block(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(12.0))
                    .child(kind_switcher)
                    .child(body_fields)
                    .child(footer_col)
                    .into_element(),
                false,
                theme,
            )],
            theme,
        )
    })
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

    let secret_meta = if ch.secret_configured {
        if ch.bot_token_masked.is_empty() {
            loc.tr("Secret configured", "密钥已配置", "金鑰已設定")
                .to_string()
        } else {
            format!(
                "{} ({})",
                loc.tr("Secret configured", "密钥已配置", "金鑰已設定"),
                ch.bot_token_masked
            )
        }
    } else {
        loc.tr("Secret missing", "未配置密钥", "未設定金鑰")
            .to_string()
    };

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
                        text(secret_meta)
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
                    text(
                        loc.tr(
                            "Send /pair <code> in {kind} to authorize your account.",
                            "在 {kind} 中发送 /pair <配对码> 完成账号授权。",
                            "在 {kind} 中傳送 /pair <配對碼> 完成帳號授權。",
                        )
                        .replace("{kind}", &ch.kind_label),
                    )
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

    if ch.paired_identities.is_empty() {
        pair_rows.push(card_block(
            text(loc.tr(
                "No paired users yet. Generate a pairing code and send /pair <code> in a direct message.",
                "暂无已配对用户。生成配对码并在私聊中发送 /pair <配对码> 即可授权。",
                "暫無已配對使用者。產生配對碼並在私聊中傳送 /pair <配對碼> 即可授權。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted)
            .into_element(),
            false,
            theme,
        ));
    } else {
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
    }

    let pair_title = loc.tr_fmt(
        "Paired identities ({count})",
        "配对与已授权用户（{count}）",
        "配對與已授權使用者（{count}）",
        &[("count", ch.paired_identities.len().to_string())],
    );
    stack = stack.child(settings_card(
        Some(pair_title.as_str()),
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

    let can_clear_default = ch.has_default_session || ch.default_session_id.is_some();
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
            .child(if can_clear_default {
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

    if ch.bindings.is_empty() {
        routing_rows.push(card_block(
            text(loc.tr(
                "No session bindings yet. Use /use in the chat to bind an existing session, or /new to start one.",
                "暂无活跃的会话绑定。可在聊天中发送 /use 绑定已有会话，或发送 /new 创建新会话。",
                "暫無作用中的工作階段綁定。可在聊天中傳送 /use 綁定既有工作階段，或傳送 /new 建立新工作階段。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted)
            .into_element(),
            false,
            theme,
        ));
    } else {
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
    }

    let bindings_title = loc.tr_fmt(
        "Session bindings ({count})",
        "路由与会话绑定（{count}）",
        "路由與工作階段綁定（{count}）",
        &[("count", ch.bindings.len().to_string())],
    );
    stack = stack.child(settings_card(
        Some(bindings_title.as_str()),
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
