//! Runtime management controls and compact version/path details embedded into
//! the top Agent identity card.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{AgentAutoUpdateMode, AgentProgramPreference};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, accent_cta_btn, danger_btn, icon_btn, icons, muted_pill,
    secondary_btn, segmented_control, toggle_switch, tonal_tile, tonal_tooltip,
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
        if install.can_configure_update_policy && install.update_policy.pinned {
            let tip = locale.tr(
                "Pinned at current version. Click to upgrade manually.",
                "当前已固定版本，手动点击仍可显式升级。",
                "目前已固定版本，手動點擊仍可明確升級。",
            );
            actions.push(
                view()
                    .tooltip(tonal_tooltip(tip, theme))
                    .child(secondary_btn(
                        label,
                        Some(icons::arrow_up()),
                        any_busy,
                        true,
                        30.0,
                        theme,
                        move || {
                            b.send(ManagementCommand::InstallManagedAgent {
                                agent_id: id.clone(),
                                upgrading: true,
                            });
                        },
                    ))
                    .into_element(),
            );
        } else {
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
        }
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
        || install.can_switch_program_preference
        || (install.managed
            && install.current_version.is_some()
            && install.can_configure_update_policy)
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

    // Runtime preference segmented control for non-custom agents with a Vibex-managed runtime
    if install.can_switch_program_preference {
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

    // Per-Agent managed update policy overrides (Desktop-only, local managed installs only)
    if install.managed && install.current_version.is_some() && install.can_configure_update_policy {
        let policy = &install.update_policy;
        let active_mode_idx = match policy.mode_override {
            None => 0,
            Some(AgentAutoUpdateMode::Off) => 1,
            Some(AgentAutoUpdateMode::VerifiedOnly) => 2,
            Some(AgentAutoUpdateMode::Latest) => 3,
        };
        let global_mode_label = match install.global_auto_update_mode {
            AgentAutoUpdateMode::Off => locale.tr("Notify only", "仅通知", "僅通知"),
            AgentAutoUpdateMode::VerifiedOnly => locale.tr("Verified", "已验证", "已驗證"),
            AgentAutoUpdateMode::Latest => locale.tr("Latest", "最新版", "最新版"),
        };
        let mode_desc = if policy.pinned {
            locale
                .tr(
                    "Pinned at the current version. Background checks, prompts, and automatic updates are paused for this Agent.",
                    "已固定当前版本，已暂停此 Agent 的后台更新检查、提醒与自动更新。",
                    "已固定目前版本，已暫停此 Agent 的背景更新檢查、提醒與自動更新。",
                )
                .to_string()
        } else {
            match policy.mode_override {
                None => locale.tr_fmt(
                    "Follows global Agent update policy (currently {mode}).",
                    "跟随全局 Agent 更新策略（当前：{mode}）。",
                    "跟隨全域 Agent 更新策略（目前：{mode}）。",
                    &[("mode", global_mode_label.to_string())],
                ),
                Some(AgentAutoUpdateMode::Off) => locale
                    .tr(
                        "Notify only for this Agent. Updates run only when you click Update.",
                        "此 Agent 仅通知提醒，仅在你手动点击「更新」时升级。",
                        "此 Agent 僅通知提醒，僅在你手動點擊「更新」時升級。",
                    )
                    .to_string(),
                Some(AgentAutoUpdateMode::VerifiedOnly) => locale
                    .tr(
                        "Automatically upgrade this Agent while idle up to Vibex's verified version pin.",
                        "此 Agent 空闲时自动升级至 Vibex 已验证兼容版本。",
                        "此 Agent 閒置時自動升級至 Vibex 已驗證相容版本。",
                    )
                    .to_string(),
                Some(AgentAutoUpdateMode::Latest) => locale
                    .tr(
                        "Automatically upgrade this Agent while idle to the latest upstream release.",
                        "此 Agent 空闲时自动升级至上游最新版，可随时回滚。",
                        "此 Agent 閒置時自動升級至上游最新版，可隨時還原。",
                    )
                    .to_string(),
            }
        };

        let b_mode = bridge.clone();
        let id_mode = agent_id.clone();
        let mode_seg = segmented_control(
            vec![
                SegmentItem::text(locale.tr("Follow global", "跟随全局", "跟隨全域")),
                SegmentItem::text(locale.tr("Notify only", "仅通知", "僅通知")),
                SegmentItem::text(locale.tr("Verified", "已验证", "已驗證")),
                SegmentItem::text(locale.tr("Latest", "最新版", "最新版")),
            ],
            active_mode_idx,
            true,
            26.0,
            any_busy || policy.pinned,
            theme,
            move |idx| {
                let mode_override = match idx {
                    1 => Some(AgentAutoUpdateMode::Off),
                    2 => Some(AgentAutoUpdateMode::VerifiedOnly),
                    3 => Some(AgentAutoUpdateMode::Latest),
                    _ => None,
                };
                b_mode.send(ManagementCommand::SetAgentUpdateModeOverride {
                    agent_id: id_mode.clone(),
                    mode_override,
                });
            },
        );

        let b_pin = bridge.clone();
        let id_pin = agent_id.clone();
        let pinned_now = policy.pinned;
        let pin_toggle = toggle_switch(pinned_now, any_busy, theme, move || {
            b_pin.send(ManagementCommand::SetAgentUpdatePinned {
                agent_id: id_pin.clone(),
                pinned: !pinned_now,
            });
        });

        let mut policy_tile = tonal_tile(theme)
            .px(px(12.0))
            .py(px(10.0))
            .flex_col()
            .gap(px(10.0))
            .child(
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
                            .gap(px(1.5))
                            .child(
                                text(locale.tr("Update policy", "更新策略", "更新策略"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(
                                text(mode_desc)
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(view().flex_shrink_0().child(mode_seg)),
            )
            .child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(160.0))
                            .flex_col()
                            .gap(px(1.5))
                            .child(
                                text(locale.tr(
                                    "Pin current version",
                                    "固定当前版本",
                                    "固定目前版本",
                                ))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                            )
                            .child(
                                text(locale.tr(
                                    "Pause update checks, prompts, and automatic updates for this Agent.",
                                    "暂停此 Agent 的后台更新检查、提示与自动更新。",
                                    "暫停此 Agent 的背景更新檢查、提示與自動更新。",
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                            ),
                    )
                    .child(view().flex_shrink_0().child(pin_toggle)),
            );

        if let Some(skipped) = policy.ignored_version.as_deref() {
            let b_restore = bridge.clone();
            let id_restore = agent_id;
            policy_tile = policy_tile.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .pt(px(8.0))
                    .border_t(px(1.0))
                    .border_color(theme.divider_border)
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
                            .gap(px(3.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(locale.tr(
                                            "Skipped version",
                                            "已跳过版本",
                                            "已略過版本",
                                        ))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg),
                                    )
                                    .child(muted_pill(format!("v{skipped}"), true, theme)),
                            )
                            .child(
                                text(locale.tr(
                                    "Hidden from update prompts until a newer release arrives.",
                                    "在新版本发布前已隐藏此版本的更新提醒。",
                                    "在新版本發布前已隱藏此版本的更新提醒。",
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                            ),
                    )
                    .child(secondary_btn(
                        locale.tr("Restore", "恢复提醒", "恢復提醒"),
                        Some(icons::rotate_ccw()),
                        any_busy,
                        true,
                        26.0,
                        theme,
                        move || {
                            b_restore.send(ManagementCommand::ClearAgentSkippedVersion {
                                agent_id: id_restore.clone(),
                            });
                        },
                    )),
            );
        }

        rows = rows.child(policy_tile);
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
