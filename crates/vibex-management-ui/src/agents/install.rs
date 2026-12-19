//! Borderless tonal Installation & Version card for an Agent detail view.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{AgentManagedInstallStatus, AgentProgramPreference};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, accent_cta_btn, callout_banner, danger_btn, icon_btn, icons,
    kv_row, secondary_btn, section_card, segmented_control, spinning_icon_btn, status_badge,
    tonal_tile, tonal_tooltip,
};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, SelectedAgentDetailView},
    overlays::ConfirmModalState,
};

/// Render the borderless Installation & Version card for the selected Agent.
pub fn render_agent_install_card(
    detail: &SelectedAgentDetailView,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let install = &detail.install;
    let agent_id = detail.id.clone();
    let agent_label = detail.label.clone();
    let any_busy = detail.mutating
        || install.installing_or_upgrading
        || install.checking_update
        || install.rolling_back
        || install.uninstalling
        || install.preference_updating
        || install.probing;

    // ── Header Actions (accessible icon/tonal actions) ───────────────────────
    let mut actions_row = view().flex_row().flex_wrap().items_center().gap(px(6.0));

    if install.can_install {
        let b = bridge.clone();
        let id = agent_id.clone();
        actions_row = actions_row.child(accent_cta_btn(
            locale.tr("Install", "安装", "安裝"),
            Some(icons::download()),
            any_busy,
            28.0,
            theme,
            move || {
                b.send(ManagementCommand::InstallManagedAgent {
                    agent_id: id.clone(),
                    upgrading: false,
                });
            },
        ));
    }

    if !install.managed && !install.installed {
        let b = bridge.clone();
        let id = agent_id.clone();
        actions_row = actions_row.child(secondary_btn(
            locale.tr("Detect CLI", "重新探测", "重新探測"),
            Some(icons::refresh()),
            any_busy,
            true,
            28.0,
            theme,
            move || {
                b.send(ManagementCommand::ProbeAgent {
                    agent_id: id.clone(),
                });
            },
        ));
    }

    if install.can_upgrade {
        let b = bridge.clone();
        let id = agent_id.clone();
        actions_row = actions_row.child(accent_cta_btn(
            locale.tr("Upgrade", "升级", "升級"),
            Some(icons::arrow_up()),
            any_busy,
            28.0,
            theme,
            move || {
                b.send(ManagementCommand::InstallManagedAgent {
                    agent_id: id.clone(),
                    upgrading: true,
                });
            },
        ));
    }

    if install.can_check_update {
        let b = bridge.clone();
        let id = agent_id.clone();
        let tip = locale.tr("Check for updates", "检查更新", "檢查更新");
        actions_row = actions_row.child(view().tooltip(tonal_tooltip(tip, theme)).child(
            spinning_icon_btn(
                icons::refresh(),
                28.0,
                14.0,
                theme.fg_secondary,
                install.checking_update,
                any_busy,
                theme,
                move || {
                    b.send(ManagementCommand::CheckManagedAgentUpdate {
                        agent_id: id.clone(),
                    });
                },
            ),
        ));
    }

    if install.can_rollback {
        let b = bridge.clone();
        let id = agent_id.clone();
        let tip = if let Some(ver) = install.rollback_version.as_deref() {
            locale.tr_fmt(
                "Rollback to {ver}",
                "回滚至 {ver}",
                "回滾至 {ver}",
                &[("ver", ver.to_string())],
            )
        } else {
            locale.tr("Rollback", "回滚", "回滾").to_string()
        };
        actions_row = actions_row.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::rotate_ccw(),
            28.0,
            14.0,
            theme.fg_secondary,
            any_busy,
            theme,
            move || {
                b.send(ManagementCommand::RollbackManagedAgent {
                    agent_id: id.clone(),
                });
            },
        )));
    }

    if install.can_uninstall {
        let id = agent_id.clone();
        let name = agent_label.clone();
        let tip = locale.tr(
            "Uninstall managed runtime",
            "卸载托管运行时",
            "解除安裝託管執行階段",
        );
        actions_row =
            actions_row.child(view().tooltip(tonal_tooltip(tip, theme)).child(danger_btn(
                locale.tr("Uninstall", "卸载", "解除安裝"),
                Some(icons::trash()),
                false,
                any_busy,
                28.0,
                theme,
                move || {
                    confirm_modal.set(Some(ConfirmModalState::UninstallAgent {
                        id: id.clone(),
                        name: name.clone(),
                    }));
                },
            )));
    }

    // ── Card Body Rows ───────────────────────────────────────────────────────
    let mut rows: Vec<AnyElement> = Vec::new();

    // Summary badges row (Runtime source + version badges)
    let mut meta_bar = view()
        .w_full()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0));

    let runtime_kind_label = if install.managed {
        locale.tr("Vibex managed", "Vibex 托管", "Vibex 託管")
    } else {
        locale.tr("External CLI", "外部 CLI", "外部 CLI")
    };
    meta_bar = meta_bar.child(status_badge(
        runtime_kind_label,
        if install.managed {
            theme.primary
        } else {
            theme.fg_muted
        },
    ));

    if let Some(cur) = install.current_version.as_deref() {
        meta_bar = meta_bar.child(status_badge(format!("v{cur}"), theme.success));
    }

    if install.managed_status == AgentManagedInstallStatus::UpdateAvailable
        && let Some(latest) = install.latest_version.as_deref()
    {
        meta_bar = meta_bar.child(status_badge(
            locale.tr_fmt(
                "Update v{ver} available",
                "可升级至 v{ver}",
                "可升級至 v{ver}",
                &[("ver", latest.to_string())],
            ),
            theme.warning,
        ));
    }

    rows.push(meta_bar.into_element());

    // Active resolved origin row
    rows.push(kv_row(
        locale.tr("Active runtime", "当前运行时", "目前執行階段"),
        install.resolved_origin_summary.clone(),
        true,
        theme,
    ));

    if let Some(rollback) = install.rollback_version.as_deref() {
        rows.push(kv_row(
            locale.tr("Previous version", "可回滚版本", "可回滾版本"),
            format!("v{rollback}"),
            true,
            theme,
        ));
    }

    // Runtime preference segmented control for built-in agents
    if install.is_builtin {
        let active_idx = match install.program_preference {
            AgentProgramPreference::PreferUser | AgentProgramPreference::CustomCommand => 0,
            AgentProgramPreference::PreferManaged => 1,
        };
        let b_pref = bridge.clone();
        let id_pref = agent_id.clone();
        let seg = segmented_control(
            vec![
                SegmentItem::text(locale.tr("Prefer local", "优先本地", "優先本機")),
                SegmentItem::text(locale.tr("Prefer managed", "优先托管", "優先託管")),
            ],
            active_idx,
            true,
            28.0,
            any_busy,
            theme,
            move |idx| {
                let preference = if idx == 0 {
                    AgentProgramPreference::PreferUser
                } else {
                    AgentProgramPreference::PreferManaged
                };
                b_pref.send(ManagementCommand::SetAgentProgramPreference {
                    agent_id: id_pref.clone(),
                    preference,
                });
            },
        );

        let pref_row = view()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .flex_wrap()
            .child(
                view()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        text(locale.tr("Runtime preference", "启动来源偏好", "啟動來源偏好"))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(locale.tr(
                            "Choose whether Vibex prefers your locally installed CLI or the Vibex-managed runtime.",
                            "选择 Vibex 启动时优先使用本地已安装的 CLI 还是 Vibex 托管运行时。",
                            "選擇 Vibex 啟動時優先使用本機已安裝的 CLI 還是 Vibex 託管執行階段。",
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(seg);

        rows.push(pref_row.into_element());
    }

    // User CLI upgrade command copy tile (when external CLI has an update command)
    if let Some(cmd) = install.user_cli_upgrade_command.as_deref() {
        let cmd_text = cmd.to_string();
        let cmd_copy = cmd.to_string();
        let b_copy = bridge.clone();
        let copied_notice = locale
            .tr(
                "Upgrade command copied to clipboard",
                "升级命令已复制到剪贴板",
                "升級指令已複製到剪貼簿",
            )
            .to_string();
        let copy_tip = locale.tr("Copy command", "复制命令", "複製指令");

        let tile = view().w_full().px(px(12.0)).py(px(6.0)).child(
            tonal_tile(theme)
                .px(px(12.0))
                .py(px(9.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "External CLI upgrade command",
                        "外部 CLI 升级命令",
                        "外部 CLI 升級指令",
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(cmd_text)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            view()
                                .tooltip(tonal_tooltip(copy_tip, theme))
                                .child(icon_btn(
                                    icons::copy(),
                                    26.0,
                                    13.0,
                                    theme.fg_secondary,
                                    false,
                                    theme,
                                    move || {
                                        b_copy.send(ManagementCommand::CopyToClipboard {
                                            text: cmd_copy.clone(),
                                            notice: copied_notice.clone(),
                                        });
                                    },
                                )),
                        ),
                ),
        );
        rows.push(tile.into_element());
    }

    // Install error callout
    if let Some(err) = install.last_error_message.as_deref() {
        rows.push(
            view()
                .w_full()
                .px(px(12.0))
                .pb(px(10.0))
                .child(callout_banner(
                    icons::alert_triangle(),
                    err.to_string(),
                    theme.danger,
                    None,
                    theme,
                ))
                .into_element(),
        );
    }

    section_card(
        Some(locale.tr("Installation and version", "安装与版本", "安裝與版本")),
        Some(locale.tr(
            "Manage the local CLI binary or Vibex-managed runtime version for this Agent.",
            "管理此 Agent 的本地 CLI 或 Vibex 托管运行时版本。",
            "管理此 Agent 的本機 CLI 或 Vibex 託管執行階段版本。",
        )),
        Some(actions_row.into_element()),
        rows,
        theme,
    )
    .into_element()
}
