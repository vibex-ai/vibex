//! Runtime management controls and compact version/path details embedded into
//! the top Agent identity card.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::AgentProgramPreference;
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, accent_cta_btn, danger_btn, icon_btn, icons, secondary_btn,
    segmented_control, tonal_tile, tonal_tooltip,
};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, SelectedAgentDetailView},
    overlays::ConfirmModalState,
};

fn is_install_busy(detail: &SelectedAgentDetailView) -> bool {
    let install = &detail.install;
    detail.mutating
        || detail.installation_pending
        || install.installing_or_upgrading
        || install.checking_update
        || install.rolling_back
        || install.uninstalling
        || install.preference_updating
        || install.probing
}

/// Prominent Update / Rollback / Uninstall (and Install / Detect CLI) action
/// buttons rendered in the top-right corner of the Agent identity card.
pub fn render_agent_install_actions(
    detail: &SelectedAgentDetailView,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> Vec<AnyElement> {
    let install = &detail.install;
    let agent_id = detail.id.clone();
    let agent_label = detail.label.clone();
    let any_busy = is_install_busy(detail);

    let mut actions: Vec<AnyElement> = Vec::new();

    if install.can_install {
        let b = bridge.clone();
        let id = agent_id.clone();
        actions.push(accent_cta_btn(
            locale.tr("Install", "安装", "安裝"),
            Some(icons::download()),
            any_busy,
            30.0,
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
        actions.push(secondary_btn(
            locale.tr("Detect CLI", "重新探测", "重新探測"),
            Some(icons::refresh()),
            any_busy,
            true,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::ProbeAgent {
                    agent_id: id.clone(),
                });
            },
        ));
    }

    // 1) Update / Check for updates entry
    if install.can_upgrade {
        let b = bridge.clone();
        let id = agent_id.clone();
        let label = match install
            .latest_version
            .as_deref()
            .filter(|v| !v.is_empty() && v.len() <= 14)
        {
            Some(ver) => locale.tr_fmt(
                "Update v{ver}",
                "更新 v{ver}",
                "更新 v{ver}",
                &[("ver", ver.to_string())],
            ),
            None => locale.tr("Update", "更新", "更新").to_string(),
        };
        actions.push(accent_cta_btn(
            label,
            Some(icons::arrow_up()),
            any_busy,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::InstallManagedAgent {
                    agent_id: id.clone(),
                    upgrading: true,
                });
            },
        ));
    } else if install.can_check_update {
        let b = bridge.clone();
        let id = agent_id.clone();
        let label = if install.checking_update {
            locale.tr("Checking…", "检查中…", "檢查中…")
        } else {
            locale.tr("Check updates", "检查更新", "檢查更新")
        };
        actions.push(secondary_btn(
            label,
            Some(icons::refresh()),
            any_busy,
            true,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::CheckManagedAgentUpdate {
                    agent_id: id.clone(),
                });
            },
        ));
    }

    // 2) Rollback entry (always surfaced alongside Update & Uninstall for installed managed runtimes)
    if install.can_rollback {
        let b = bridge.clone();
        let id = agent_id.clone();
        let label = match install
            .rollback_version
            .as_deref()
            .filter(|v| !v.is_empty() && v.len() <= 14)
        {
            Some(ver) => locale.tr_fmt(
                "Rollback v{ver}",
                "回滚 v{ver}",
                "回滾 v{ver}",
                &[("ver", ver.to_string())],
            ),
            None => locale.tr("Rollback", "回滚", "回滾").to_string(),
        };
        let tip = if let Some(ver) = install.rollback_version.as_deref() {
            locale.tr_fmt(
                "Rollback to v{ver}",
                "回滚至 v{ver}",
                "回滾至 v{ver}",
                &[("ver", ver.to_string())],
            )
        } else {
            locale.tr("Rollback", "回滚", "回滾").to_string()
        };
        actions.push(
            view()
                .tooltip(tonal_tooltip(tip, theme))
                .child(secondary_btn(
                    label,
                    Some(icons::rotate_ccw()),
                    any_busy,
                    true,
                    30.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::RollbackManagedAgent {
                            agent_id: id.clone(),
                        });
                    },
                ))
                .into_element(),
        );
    } else if install.managed && install.installed {
        let tip = locale.tr(
            "No previous managed version available yet",
            "暂无可回滚的旧版本（升级后可用）",
            "尚無可回滾的舊版本（升級後可用）",
        );
        actions.push(
            view()
                .tooltip(tonal_tooltip(tip, theme))
                .child(secondary_btn(
                    locale.tr("Rollback", "回滚", "回滾"),
                    Some(icons::rotate_ccw()),
                    true,
                    true,
                    30.0,
                    theme,
                    || {},
                ))
                .into_element(),
        );
    }

    // 3) Uninstall entry
    if install.can_uninstall {
        let id = agent_id;
        let name = agent_label;
        let tip = locale.tr(
            "Uninstall managed runtime",
            "卸载托管运行时",
            "解除安裝託管執行階段",
        );
        actions.push(
            view()
                .tooltip(tonal_tooltip(tip, theme))
                .child(danger_btn(
                    locale.tr("Uninstall", "卸载", "解除安裝"),
                    Some(icons::trash()),
                    false,
                    any_busy,
                    30.0,
                    theme,
                    move || {
                        confirm_modal.set(Some(ConfirmModalState::UninstallAgent {
                            id: id.clone(),
                            name: name.clone(),
                        }));
                    },
                ))
                .into_element(),
        );
    }

    actions
}

/// Returns true when the top identity card has inline runtime/version footer
/// details to display beneath the primary spec strip.
pub fn has_agent_install_footer(detail: &SelectedAgentDetailView) -> bool {
    let install = &detail.install;
    !install.resolved_origin_summary.trim().is_empty()
        || install.rollback_version.is_some()
        || install.is_builtin
        || install.user_cli_upgrade_command.is_some()
}

/// Render the compact inline runtime path, rollback target, startup preference,
/// and external CLI upgrade command strip embedded inside the top Agent
/// identity card.
pub fn render_agent_install_card(
    detail: &SelectedAgentDetailView,
    _confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let install = &detail.install;
    let agent_id = detail.id.clone();
    let any_busy = is_install_busy(detail);

    let mut rows = view().w_full().min_w(px(0.0)).flex_col().gap(px(10.0));

    // Active resolved runtime origin (zero-overflow inline metadata strip)
    if !install.resolved_origin_summary.trim().is_empty() {
        let origin_val = install.resolved_origin_summary.clone();
        let origin_tip = origin_val.clone();
        rows = rows.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .child(
                    text(locale.tr("Active runtime", "当前运行时", "目前執行階段"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .tooltip(tonal_tooltip(origin_tip, theme))
                        .child(
                            text(origin_val)
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                ),
        );
    }

    // Rollback target version when present
    if let Some(rollback) = install.rollback_version.as_deref() {
        rows = rows.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .child(
                    text(locale.tr("Previous version", "可回滚版本", "可回滾版本"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(format!("v{rollback}"))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    }

    // Runtime preference segmented control for built-in agents
    if install.is_builtin {
        let active_idx = match install.program_preference {
            AgentProgramPreference::PreferUser | AgentProgramPreference::CustomCommand => 0,
            AgentProgramPreference::PreferManaged => 1,
        };
        let b_pref = bridge.clone();
        let id_pref = agent_id;
        let seg = segmented_control(
            vec![
                SegmentItem::text(locale.tr("Prefer local", "优先本地", "優先本機")),
                SegmentItem::text(locale.tr("Prefer managed", "优先托管", "優先託管")),
            ],
            active_idx,
            true,
            26.0,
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

        rows = rows.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(locale.tr("Runtime preference", "启动来源偏好", "啟動來源偏好"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Prefer your local CLI or the Vibex-managed runtime on launch.",
                                "选择启动时优先使用本地 CLI 还是 Vibex 托管运行时。",
                                "選擇啟動時優先使用本機 CLI 還是 Vibex 託管執行階段。",
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(view().flex_shrink_0().child(seg)),
        );
    }

    // User CLI upgrade command copy tile (when external CLI has an update command)
    if let Some(cmd) = install.user_cli_upgrade_command.as_deref() {
        let cmd_text = cmd.to_string();
        let cmd_copy = cmd.to_string();
        let b_copy = bridge;
        let copied_notice = locale
            .tr(
                "Upgrade command copied to clipboard",
                "升级命令已复制到剪贴板",
                "升級指令已複製到剪貼簿",
            )
            .to_string();
        let copy_tip = locale.tr("Copy command", "复制命令", "複製指令");

        rows = rows.child(
            tonal_tile(theme)
                .px(px(12.0))
                .py(px(8.0))
                .flex_col()
                .gap(px(5.0))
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
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .tooltip(tonal_tooltip(copy_tip, theme))
                                .child(icon_btn(
                                    icons::copy(),
                                    24.0,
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
    }

    rows.into_element()
}
