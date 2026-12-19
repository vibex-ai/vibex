//! Borderless tonal Native Credentials / Account & Authentication card for an
//! Agent detail view, plus live handoff into the GPUI interactive CLI terminal
//! modal slot.

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::AgentAuthMethodKind;
use vibex_nsh_ui::{
    NshLocale, NshTheme, callout_banner, danger_btn, empty_state, ghost_btn, icon_btn, icons,
    inline_confirm_strip, muted_pill, primary_btn, secondary_btn, section_card, spinning_icon_btn,
    status_badge, status_pill, text_field, tonal_tile, tonal_tooltip, with_alpha,
};

use crate::{
    agents::AgentsLocalState,
    bridge::{
        AgentAuthStatusTone, AgentAuthTerminalStatus, AgentAuthView, ManagementBridge,
        ManagementCommand, SelectedAgentDetailView,
    },
};

/// Render the borderless Native Credentials / Account & Authentication card.
pub fn render_agent_auth_card(
    detail: &SelectedAgentDetailView,
    local: AgentsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let auth: &AgentAuthView = &detail.auth;
    let pending = auth.pending || detail.mutating;

    // ── Header Icon Actions ──────────────────────────────────────────────────
    let mut header_actions = view().flex_row().items_center().gap(px(6.0));

    {
        let b = bridge.clone();
        let tip = locale.tr("Refresh methods", "刷新认证方式", "重新整理驗證方式");
        header_actions = header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(
            spinning_icon_btn(
                icons::rotate_ccw(),
                28.0,
                14.0,
                theme.fg_secondary,
                auth.loading,
                pending || auth.loading || !auth.available,
                theme,
                move || b.send(ManagementCommand::RefreshAgentAuth),
            ),
        ));
    }

    if auth.has_context && !auth.native_authenticated {
        let b = bridge.clone();
        let tip = locale.tr("Verify account", "验证账号", "驗證帳號");
        header_actions =
            header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
                icons::shield_check(),
                28.0,
                14.0,
                theme.fg_secondary,
                pending || auth.verify_loading,
                theme,
                move || b.send(ManagementCommand::VerifyAgentAuth),
            )));
    }

    if auth.native_authenticated {
        let b = bridge.clone();
        let tip = locale.tr("Refresh models", "刷新模型", "重新整理模型");
        header_actions = header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(
            spinning_icon_btn(
                icons::sparkles(),
                28.0,
                14.0,
                theme.fg_secondary,
                auth.models_loading,
                pending || auth.models_loading,
                theme,
                move || b.send(ManagementCommand::RefreshAgentAuthModels),
            ),
        ));
    }

    if auth.supports_reauthentication && !auth.reauthenticating {
        let b = bridge.clone();
        let tip = locale.tr("Re-authenticate", "重新认证", "重新驗證");
        header_actions =
            header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
                icons::pencil(),
                28.0,
                14.0,
                theme.fg_secondary,
                pending,
                theme,
                move || b.send(ManagementCommand::BeginAgentReauthentication),
            )));
    }

    if auth.reauthenticating {
        let b = bridge.clone();
        let tip = locale.tr("Cancel re-authentication", "取消重新认证", "取消重新驗證");
        header_actions =
            header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
                icons::x_mark(),
                28.0,
                14.0,
                theme.fg_secondary,
                pending,
                theme,
                move || b.send(ManagementCommand::CancelAgentReauthentication),
            )));
    }

    if auth.supports_logout {
        let b = bridge.clone();
        let tip = locale.tr("Sign out", "退出登录", "登出");
        header_actions =
            header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(danger_btn(
                tip,
                Some(icons::external_link()),
                false,
                pending || auth.logout_loading,
                28.0,
                theme,
                move || b.send(ManagementCommand::RequestAgentLogout),
            )));
    }

    // ── Body Content ─────────────────────────────────────────────────────────
    let mut col = view().w_full().p(px(12.0)).flex_col().gap(px(10.0));

    // Status strip
    let tone_color = match auth.status_tone {
        AgentAuthStatusTone::Success => theme.success,
        AgentAuthStatusTone::Warning => theme.warning,
        AgentAuthStatusTone::Danger => theme.danger,
        AgentAuthStatusTone::Info => theme.primary,
        AgentAuthStatusTone::Muted => theme.fg_muted,
    };

    let mut status_col = view().w_full().flex_col().gap(px(4.0)).child(
        view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(status_pill(
                auth.status_label.clone(),
                tone_color,
                true,
                theme,
            ))
            .child(
                text(locale.tr(
                    "Agent-native account · shared with the external Agent CLI",
                    "Agent 原生账号 · 与外部 Agent CLI 共用",
                    "Agent 原生帳號 · 與外部 Agent CLI 共用",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
    );

    if let Some(summary) = auth.account_summary.as_deref() {
        status_col = status_col.child(
            text(summary.to_string())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary)
                .truncate(),
        );
    }

    if let Some(model_count) = auth.model_catalog_count {
        status_col = status_col.child(
            text(locale.tr_fmt(
                "Models available to this account: {count}",
                "此账号可用模型：{count}",
                "此帳號可用模型：{count}",
                &[("count", model_count.to_string())],
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    }

    col = col.child(status_col);

    // Auth error banner
    if let Some(err) = auth.error.as_deref() {
        col = col.child(callout_banner(
            icons::alert_triangle(),
            err.to_string(),
            theme.danger,
            None,
            theme,
        ));
    }

    // Re-authentication warning callout
    if auth.reauthenticating {
        col = col.child(callout_banner(
            icons::alert_triangle(),
            locale.tr(
                "Choose a method to update the shared Agent credentials. Agent processes using the previous credentials will stop.",
                "选择一种方式来更新共享的 Agent 凭证。使用旧凭证的 Agent 进程将停止。",
                "選擇一種方式來更新共用的 Agent 憑證。使用舊憑證的 Agent 處理程序將停止。",
            ),
            theme.warning,
            None,
            theme,
        ));
    }

    // Inline logout confirmation strip
    if let Some(affected_count) = auth.logout_preview_affected_count {
        let b_confirm = bridge.clone();
        let b_cancel = bridge.clone();
        col = col.child(inline_confirm_strip(
            locale.tr_fmt(
                "Signing out also affects the external CLI and Vibex sessions ({count})",
                "退出也会影响外部 CLI 与 Vibex 会话（受影响会话数：{count}）",
                "登出也會影響外部 CLI 與 Vibex 工作階段（受影響工作階段數：{count}）",
                &[("count", affected_count.to_string())],
            ),
            locale.tr("Confirm sign out", "确认退出", "確認登出"),
            locale.tr("Cancel", "取消", "取消"),
            true,
            theme,
            move || b_confirm.send(ManagementCommand::ConfirmAgentLogout),
            move || b_cancel.send(ManagementCommand::CancelAgentLogout),
        ));
    }

    // Availability / loading notices
    if !auth.available {
        col = col.child(
            text(locale.tr(
                "Enable this Agent to access its sign-in methods.",
                "启用此 Agent 后可使用其登录方式。",
                "啟用此 Agent 後可使用其登入方式。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted),
        );
    } else if auth.loading && !auth.has_catalog {
        col = col.child(
            text(locale.tr(
                "Reading authentication methods reported by the Agent",
                "正在读取 Agent 上报的认证方式",
                "正在讀取 Agent 回報的驗證方式",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted),
        );
    }

    // Native credentials signed in via non-visible method
    if auth.native_authenticated && !auth.authenticated_method_visible {
        let msg = if auth.supports_logout {
            locale.tr(
                "Native credentials are signed in; sign out or re-authenticate to change them.",
                "原生凭证已登录；可退出登录或重新认证来更改凭证。",
                "原生憑證已登入；可登出或重新驗證來變更憑證。",
            )
        } else {
            locale.tr(
                "Native credentials are signed in; re-authenticate to update them.",
                "原生凭证已登录；可通过重新认证来更新凭证。",
                "原生憑證已登入；可透過重新驗證來更新憑證。",
            )
        };
        col = col.child(callout_banner(
            icons::check_circle(),
            msg,
            theme.success,
            None,
            theme,
        ));
    }

    // Externally managed credentials notice
    if auth.externally_managed_credentials {
        col = col.child(callout_banner(
            icons::info(),
            locale.tr(
                "This Agent manages its credentials outside Vibex, so they cannot be replaced here. Follow the method's own instructions on the external CLI.",
                "此 Agent 的凭证在 Vibex 之外管理，无法在此重新认证。请按下面各方式自身的说明在外部 CLI 中配置。",
                "此 Agent 的憑證在 Vibex 之外管理，無法在此重新驗證。請依下列各方式自身的說明在外部 CLI 中設定。",
            ),
            theme.fg_muted,
            None,
            theme,
        ));
    }

    // Methods list
    if auth.has_catalog && auth.methods.is_empty() {
        col = col.child(empty_state(
            icons::key_round(),
            locale.tr(
                "No Agent account sign-in method reported",
                "Agent 未上报账户登录方式",
                "Agent 未回報帳戶登入方式",
            ),
            Some(
                locale
                    .tr(
                        "Use Verify account to reuse an existing external CLI sign-in.",
                        "可验证并复用外部 CLI 中已有的登录状态。",
                        "可驗證並重用外部 CLI 中既有的登入狀態。",
                    )
                    .to_string(),
            ),
            None,
            theme,
        ));
    }

    for method in &auth.methods {
        col = col.child(render_auth_method_tile(
            &detail.id,
            auth,
            method,
            local,
            pending,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // Remote browser OAuth handoff card
    if let Some(handoff) = auth.browser_handoff.as_ref() {
        col = col.child(render_browser_handoff_tile(
            handoff,
            local,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // Active interactive CLI sign-in terminal status strip (opens GPUI TerminalSurface modal)
    if let Some(term) = auth.terminal.as_ref() {
        let (status_label, tone) = match term.status {
            AgentAuthTerminalStatus::Running => (
                locale.tr("Sign-in in progress", "正在登录", "正在登入"),
                theme.primary,
            ),
            AgentAuthTerminalStatus::Succeeded => (
                locale.tr("Sign-in completed", "登录已完成", "登入已完成"),
                theme.success,
            ),
            AgentAuthTerminalStatus::Failed => (
                locale.tr("Sign-in failed", "登录失败", "登入失敗"),
                theme.danger,
            ),
            AgentAuthTerminalStatus::Ready => (
                locale.tr("Sign-in terminal", "登录终端", "登入終端"),
                theme.fg_secondary,
            ),
        };
        let b_focus = bridge.clone();
        let b_close = bridge.clone();

        let term_tile = tonal_tile(theme)
            .px(px(12.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(svg(icons::terminal()).size(px(15.0)).text_color(tone))
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(locale.tr(
                                    "Agent CLI authentication session",
                                    "Agent CLI 认证会话",
                                    "Agent CLI 驗證工作階段",
                                ))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                            )
                            .child(status_badge(status_label, tone)),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(primary_btn(
                        locale.tr("Open terminal", "打开登录终端", "開啟登入終端"),
                        Some(icons::terminal()),
                        false,
                        28.0,
                        theme,
                        move || b_focus.send(ManagementCommand::FocusAgentAuthTerminal),
                    ))
                    .child(danger_btn(
                        locale.tr("Close terminal", "关闭登录终端", "關閉登入終端"),
                        Some(icons::x_mark()),
                        false,
                        false,
                        28.0,
                        theme,
                        move || b_close.send(ManagementCommand::CloseAgentAuthTerminal),
                    )),
            );

        col = col.child(term_tile);
    }

    section_card(
        Some(locale.tr("Native credentials", "原生凭证", "原生憑證")),
        Some(locale.tr(
            "Sign in with authentication methods reported by this Agent.",
            "使用此 Agent 探测并上报的认证方式登录。",
            "使用此 Agent 探測並回報的驗證方式登入。",
        )),
        Some(header_actions.into_element()),
        vec![col.into_element()],
        theme,
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_auth_method_tile(
    agent_id: &str,
    auth: &AgentAuthView,
    method: &crate::bridge::AgentAuthMethodView,
    local: AgentsLocalState,
    pending: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let tile_bg = if method.authenticated {
        with_alpha(theme.success, if theme.dark { 0.14 } else { 0.08 })
    } else {
        theme.nested_tile_bg()
    };

    let submit_disabled =
        pending || !method.drivable || (auth.native_authenticated && !auth.reauthenticating);

    let action_btn: AnyElement = if let Some(operation_id) = method.active_operation_id.as_ref() {
        let b = bridge.clone();
        let stop_agent_id = agent_id.to_string();
        let stop_op_id = operation_id.clone();
        let label = if method.cancelling {
            locale.tr("Stopping sign-in", "正在终止登录", "正在終止登入")
        } else {
            locale.tr("Stop sign-in", "终止登录", "終止登入")
        };
        danger_btn(
            label,
            Some(icons::x_mark()),
            false,
            method.cancelling,
            28.0,
            theme,
            move || {
                b.send(ManagementCommand::CancelAgentAuthentication {
                    agent_id: stop_agent_id.clone(),
                    operation_id: stop_op_id.clone(),
                });
            },
        )
    } else if method.terminal_running {
        let b = bridge.clone();
        danger_btn(
            locale.tr("Stop sign-in", "终止登录", "終止登入"),
            Some(icons::x_mark()),
            false,
            false,
            28.0,
            theme,
            move || b.send(ManagementCommand::CloseAgentAuthTerminal),
        )
    } else if method.authenticated && !auth.reauthenticating {
        status_badge(locale.tr("Signed in", "已登录", "已登入"), theme.success).into_element()
    } else {
        let label = if auth.reauthenticating {
            if method.authenticated {
                locale.tr("Re-authenticate", "重新认证", "重新驗證")
            } else {
                locale.tr(
                    "Switch and re-authenticate",
                    "切换并重新认证",
                    "切換並重新驗證",
                )
            }
        } else {
            match method.kind {
                AgentAuthMethodKind::Agent => locale.tr("Sign in", "登录", "登入"),
                AgentAuthMethodKind::Environment => {
                    locale.tr("Save and sign in", "保存并登录", "儲存並登入")
                }
                AgentAuthMethodKind::Terminal => {
                    locale.tr("Open sign-in terminal", "打开登录终端", "開啟登入終端")
                }
            }
        };
        let icon = match method.kind {
            AgentAuthMethodKind::Agent => icons::key_round(),
            AgentAuthMethodKind::Environment => icons::shield(),
            AgentAuthMethodKind::Terminal => icons::terminal(),
        };
        let b = bridge.clone();
        let method_id = method.id.clone();
        let env_keys: Vec<String> = method
            .environment
            .iter()
            .map(|v| v.input_key.clone())
            .collect();
        let env_sig = local.auth_env_values;
        primary_btn(label, Some(icon), submit_disabled, 28.0, theme, move || {
            let all_vals = env_sig.get_untracked();
            let mut scoped = BTreeMap::new();
            for k in &env_keys {
                if let Some(val) = all_vals.get(k) {
                    scoped.insert(k.clone(), val.clone());
                }
            }
            b.send(ManagementCommand::AuthenticateAgent {
                method_id: method_id.clone(),
                env_values: scoped,
            });
        })
    };

    let mut tile = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(tile_bg)
        .flex_col()
        .gap(px(8.0));

    if method.locked {
        tile = tile.opacity(0.6);
    }

    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(6.0));
    if method.authenticated {
        title_row = title_row.child(
            svg(icons::check_circle())
                .size(px(15.0))
                .flex_shrink_0()
                .text_color(theme.success),
        );
    }
    title_row = title_row.child(
        text(method.name.clone())
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if method.authenticated {
                theme.success
            } else {
                theme.fg
            })
            .truncate(),
    );

    let mut heading_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(3.0))
        .child(title_row);
    if let Some(desc) = method.description.as_deref() {
        heading_col = heading_col.child(
            text(desc.to_string())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    tile = tile.child(
        view()
            .w_full()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(heading_col)
            .child(action_btn),
    );

    if method.authenticated {
        tile = tile.child(
            text(locale.tr(
                "Authenticated through this native credential method",
                "已通过此原生凭证方式完成登录",
                "已透過此原生憑證方式完成登入",
            ))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.success),
        );
    } else if method.locked {
        tile = tile.child(
            text(locale.tr(
                "Re-authentication is required to switch to this method",
                "切换到此方式需要重新认证",
                "切換到此方式需要重新驗證",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    }

    // Environment credential inputs
    for var in &method.environment {
        let label = var
            .label
            .as_deref()
            .map(|l| format!("{l} · {}", var.name))
            .unwrap_or_else(|| var.name.clone());
        let key_for_change = var.input_key.clone();
        let key_for_clear = var.input_key.clone();
        let env_sig = local.auth_env_values;
        let current_val = env_sig
            .get()
            .get(&var.input_key)
            .cloned()
            .unwrap_or_default();
        let placeholder = if var.configured && !var.clearing {
            locale.tr(
                "Configured (leave blank to keep)",
                "已配置（留空则保留）",
                "已設定（留空則保留）",
            )
        } else {
            locale.tr("Enter value", "输入值", "輸入值")
        };

        let mut var_header = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0));

        let mut badges = view()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                text(label)
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary)
                    .truncate(),
            );
        if var.optional {
            badges = badges.child(muted_pill(
                locale.tr("Optional", "可选", "選填"),
                false,
                theme,
            ));
        }
        if var.configured && !var.clearing {
            badges = badges.child(status_badge(
                locale.tr("Configured", "已配置", "已設定"),
                theme.success,
            ));
        }
        var_header = var_header.child(badges);

        if var.configured {
            let b_clear = bridge.clone();
            let clear_tip = if var.clearing {
                locale.tr("Keep saved value", "保留已保存值", "保留已儲存值")
            } else {
                locale.tr("Clear saved value", "清除已保存值", "清除已儲存值")
            };
            var_header = var_header.child(view().tooltip(tonal_tooltip(clear_tip, theme)).child(
                icon_btn(
                    if var.clearing {
                        icons::rotate_ccw()
                    } else {
                        icons::trash()
                    },
                    24.0,
                    12.0,
                    if var.clearing {
                        theme.primary
                    } else {
                        theme.danger
                    },
                    pending,
                    theme,
                    move || {
                        b_clear.send(ManagementCommand::ToggleAgentAuthClearEnv {
                            key: key_for_clear.clone(),
                        });
                    },
                ),
            ));
        }

        let input_el = text_field(
            current_val,
            placeholder,
            true,
            var.secret,
            false,
            None,
            theme,
            move |next_val| {
                let mut map = env_sig.get_untracked();
                map.insert(key_for_change.clone(), next_val);
                env_sig.set(map);
            },
        );

        tile = tile.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(var_header)
                .child(input_el),
        );
    }

    if let Some(link) = method.credential_link.as_deref() {
        let open_url = link.to_string();
        let b_link = bridge.clone();
        tile = tile.child(view().w_full().flex_row().justify_end().child(ghost_btn(
            locale.tr("Get credentials", "获取凭据", "取得憑證"),
            Some(icons::external_link()),
            false,
            false,
            26.0,
            theme,
            move || {
                b_link.send(ManagementCommand::OpenExternalUrl {
                    url: open_url.clone(),
                });
            },
        )));
    }

    tile.into_element()
}

fn render_browser_handoff_tile(
    handoff: &crate::bridge::AgentAuthBrowserHandoffView,
    local: AgentsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let status_text = if let Some(port) = handoff.bridge_port {
        locale.tr_fmt(
            "Local callback bridge listening on localhost:{port}",
            "本地回调桥接已监听 localhost:{port}",
            "本機回呼橋接已監聽 localhost:{port}",
            &[("port", port.to_string())],
        )
    } else if handoff.bridge_error.is_some() {
        locale
            .tr(
                "Local callback port unavailable — paste callback URL below",
                "本地回调端口被占用，请在下方粘贴回调地址",
                "本機回呼連接埠已被佔用，請在下方貼上回呼網址",
            )
            .to_string()
    } else {
        locale
            .tr(
                "Complete sign-in in your local browser",
                "请在本地浏览器中完成登录",
                "請在本機瀏覽器中完成登入",
            )
            .to_string()
    };

    let open_url = handoff.url.clone();
    let copy_url = handoff.url.clone();
    let copy_notice = locale
        .tr(
            "Sign-in URL copied to clipboard",
            "登录链接已复制到剪贴板",
            "登入連結已複製到剪貼簿",
        )
        .to_string();
    let b_open = bridge.clone();
    let b_copy = bridge.clone();

    let mut card = tonal_tile(theme)
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Remote browser sign-in", "远程浏览器登录", "遠端瀏覽器登入"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(status_badge(status_text, theme.primary)),
        )
        .child(
            text(if handoff.callback_port.is_some() {
                locale.tr(
                    "The remote instance requested a browser sign-in. Complete authorization in your local browser and Vibex will automatically forward the localhost callback to the remote host.",
                    "远程实例发起了浏览器登录请求。在本地浏览器完成授权后，Vibex 会自动将 localhost 回调转发回远程主机。",
                    "遠端實例發起了瀏覽器登入請求。在本機瀏覽器完成授權後，Vibex 會自動將 localhost 回呼轉發回遠端主機。",
                )
            } else {
                locale.tr(
                    "The remote instance requested a browser sign-in. Follow the verification steps in your local browser.",
                    "远程实例发起了浏览器登录请求，请按本地浏览器中的提示完成验证。",
                    "遠端實例發起了瀏覽器登入請求，請依本機瀏覽器中的提示完成驗證。",
                )
            })
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );

    if let Some(err) = handoff.bridge_error.as_deref() {
        card = card.child(callout_banner(
            icons::alert_triangle(),
            format!(
                "{}: {err}",
                locale.tr("Callback bridge warning", "回调桥接提示", "回呼橋接提示")
            ),
            theme.warning,
            None,
            theme,
        ));
    }

    card = card.child(
        view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(primary_btn(
                locale.tr("Open in browser", "在浏览器中打开", "在瀏覽器中開啟"),
                Some(icons::external_link()),
                false,
                28.0,
                theme,
                move || {
                    b_open.send(ManagementCommand::OpenExternalUrl {
                        url: open_url.clone(),
                    });
                },
            ))
            .child(secondary_btn(
                locale.tr("Copy sign-in link", "复制登录链接", "複製登入連結"),
                Some(icons::copy()),
                false,
                false,
                28.0,
                theme,
                move || {
                    b_copy.send(ManagementCommand::CopyToClipboard {
                        text: copy_url.clone(),
                        notice: copy_notice.clone(),
                    });
                },
            )),
    );

    if handoff.callback_port.is_some() {
        let cb_sig = local.callback_url;
        let b_submit = bridge;
        let submitting = handoff.submitting;
        card = card
            .child(
                text(locale.tr(
                    "Fallback: if your browser could not reach localhost automatically, paste the final redirected URL here:",
                    "备用方案：如果浏览器未能自动完成 localhost 回调，请将跳转后的完整地址粘贴到此处：",
                    "備用方案：如果瀏覽器未能自動完成 localhost 回呼，請將跳轉後的完整網址貼到此處：",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view().flex_1().min_w(px(0.0)).child(text_field(
                            cb_sig.get(),
                            "http://localhost:.../callback?code=...",
                            true,
                            false,
                            false,
                            None,
                            theme,
                            move |v| cb_sig.set(v),
                        )),
                    )
                    .child(secondary_btn(
                        if submitting {
                            locale.tr("Submitting", "提交中", "提交中")
                        } else {
                            locale.tr("Submit callback", "提交回调", "提交回呼")
                        },
                        None,
                        submitting,
                        false,
                        30.0,
                        theme,
                        move || {
                            b_submit.send(ManagementCommand::SubmitAgentAuthManualCallback {
                                callback_url: cb_sig.get_untracked(),
                            });
                        },
                    )),
            );

        if let Some(err) = handoff.submit_error.as_deref() {
            card = card.child(
                text(err.to_string())
                    .text_size(px(11.5))
                    .text_color(theme.danger),
            );
        }
    }

    card.into_element()
}
