//! Desktop-only managed Agent update panel renderer, tooltips, and aggregated
//! notification copy helpers.

use gpui::{
    AnyElement, App, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::NotificationType,
    progress::Progress,
    spinner::Spinner,
    v_flex,
};
use vibex_core::{
    AgentId, AgentUpdateBatchNotice, AgentUpdateItem, AgentUpdateItemLifecycle,
    AgentUpdateSummarySnapshot,
};

use crate::assets::agent_brand_icon;
use crate::locale;
use crate::typography as type_scale;

/// Interactive actions emitted from the Managed Agent updates section inside
/// the title-bar update panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentUpdatePanelAction {
    UpdateAll,
    UpdateOne(AgentId),
    SkipVersion { agent_id: AgentId, version: String },
    CancelPending(AgentId),
    Rollback(AgentId),
}

/// Returns true when a newer monitor snapshot either completed an Agent
/// update/rollback or discovered a changed update set from a new check cycle,
/// indicating that the workbench overview and Management -> Agents view should
/// refresh their Agent rows.
pub(crate) fn snapshot_mutated_installations(
    previous: &AgentUpdateSummarySnapshot,
    next: &AgentUpdateSummarySnapshot,
) -> bool {
    let any_new_completion = next.items.iter().any(|item| {
        matches!(item.lifecycle, AgentUpdateItemLifecycle::Updated { .. })
            && !previous.items.iter().any(|old| {
                old.agent_id == item.agent_id
                    && old.installed_version == item.installed_version
                    && matches!(old.lifecycle, AgentUpdateItemLifecycle::Updated { .. })
            })
    });
    let check_changed_items =
        next.last_checked_at_ms != previous.last_checked_at_ms && next.items != previous.items;
    any_new_completion || check_changed_items
}

/// Returns the actionable managed adapter update item for `agent_id`, when one
/// is ready to surface inline inside the desktop model picker.
pub(crate) fn model_picker_update_item<'a>(
    snapshot: &'a AgentUpdateSummarySnapshot,
    agent_id: &AgentId,
) -> Option<&'a AgentUpdateItem> {
    snapshot
        .items
        .iter()
        .find(|item| item.agent_id == *agent_id && item.is_actionable())
}

/// Renders a quiet, inline managed-adapter update strip inside the desktop
/// model picker footer so users looking for newly released models can update
/// the adapter in one click or dismiss the prompt for that version.
pub(crate) fn render_model_picker_update_row<F>(
    item: &AgentUpdateItem,
    menu_prefix: &str,
    on_action: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(AgentUpdatePanelAction, &mut Window, &mut App) + 'static,
{
    let on_action = std::rc::Rc::new(on_action);
    let agent_key = item.agent_id.as_str().to_string();
    let version_delta = format!("{} -> {}", item.installed_version, item.available_version);

    let leading_icon: AnyElement = match &item.lifecycle {
        AgentUpdateItemLifecycle::UpdateAvailable => Icon::new(IconName::ArrowDown)
            .size(px(14.0))
            .flex_none()
            .text_color(cx.theme().primary)
            .into_any_element(),
        AgentUpdateItemLifecycle::PendingIdle { .. } => Icon::new(IconName::Info)
            .size(px(14.0))
            .flex_none()
            .text_color(cx.theme().warning)
            .into_any_element(),
        AgentUpdateItemLifecycle::Updating => Spinner::new().xsmall().into_any_element(),
        AgentUpdateItemLifecycle::Failed { .. } => Icon::new(IconName::TriangleAlert)
            .size(px(14.0))
            .flex_none()
            .text_color(cx.theme().danger)
            .into_any_element(),
        AgentUpdateItemLifecycle::Updated { .. } => Icon::new(IconName::Check)
            .size(px(14.0))
            .flex_none()
            .text_color(cx.theme().success)
            .into_any_element(),
    };

    let title: &'static str = match &item.lifecycle {
        AgentUpdateItemLifecycle::UpdateAvailable => locale::text(
            "Newer models may be available",
            "可能有新模型可用",
            "可能有新模型可用",
        ),
        AgentUpdateItemLifecycle::PendingIdle { .. } => locale::text(
            "Adapter update queued",
            "适配器更新已排队",
            "配接器更新已排隊",
        ),
        AgentUpdateItemLifecycle::Updating => {
            locale::text("Updating adapter", "正在更新适配器", "正在更新配接器")
        }
        AgentUpdateItemLifecycle::Failed { .. } => {
            locale::text("Adapter update failed", "适配器更新失败", "配接器更新失敗")
        }
        AgentUpdateItemLifecycle::Updated { .. } => {
            locale::text("Adapter updated", "适配器已更新", "配接器已更新")
        }
    };

    let subtitle = match &item.lifecycle {
        AgentUpdateItemLifecycle::PendingIdle { active_sessions } => {
            let count = *active_sessions;
            match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => format!("等待 {count} 个活跃会话结束"),
                locale::ResolvedLocale::ZhTw => format!("等待 {count} 個使用中工作階段結束"),
                _ => {
                    if count == 1 {
                        "Waiting for 1 active session".to_string()
                    } else {
                        format!("Waiting for {count} active sessions")
                    }
                }
            }
        }
        AgentUpdateItemLifecycle::Updating => version_delta,
        _ => format!("{} {version_delta}", item.label),
    };

    let make_dismiss_button = |agent_id: AgentId, version: String| {
        let on_dismiss = on_action.clone();
        Button::new(SharedString::from(format!(
            "{menu_prefix}-runtime-model-picker-dismiss-{agent_key}"
        )))
        .xsmall()
        .ghost()
        .compact()
        .icon(IconName::Close)
        .tooltip(locale::text(
            "Skip this version",
            "忽略此版本",
            "略過此版本",
        ))
        .on_click(move |_, window, cx| {
            on_dismiss(
                AgentUpdatePanelAction::SkipVersion {
                    agent_id: agent_id.clone(),
                    version: version.clone(),
                },
                window,
                cx,
            );
        })
    };

    let trailing_action: Option<AnyElement> = match &item.lifecycle {
        AgentUpdateItemLifecycle::UpdateAvailable => {
            let agent_id = item.agent_id.clone();
            let dismiss = make_dismiss_button(agent_id.clone(), item.available_version.clone());
            let on_update = on_action.clone();
            Some(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!(
                            "{menu_prefix}-runtime-model-picker-update-{agent_key}"
                        )))
                        .xsmall()
                        .outline()
                        .label(locale::text("Update", "更新", "更新"))
                        .on_click(move |_, window, cx| {
                            on_update(
                                AgentUpdatePanelAction::UpdateOne(agent_id.clone()),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(dismiss)
                    .into_any_element(),
            )
        }
        AgentUpdateItemLifecycle::PendingIdle { .. } => {
            let agent_id = item.agent_id.clone();
            let on_cancel = on_action.clone();
            Some(
                Button::new(SharedString::from(format!(
                    "{menu_prefix}-runtime-model-picker-cancel-{agent_key}"
                )))
                .xsmall()
                .ghost()
                .label(locale::text("Cancel", "取消", "取消"))
                .on_click(move |_, window, cx| {
                    on_cancel(
                        AgentUpdatePanelAction::CancelPending(agent_id.clone()),
                        window,
                        cx,
                    );
                })
                .into_any_element(),
            )
        }
        AgentUpdateItemLifecycle::Failed { .. } => {
            let agent_id = item.agent_id.clone();
            let dismiss = make_dismiss_button(agent_id.clone(), item.available_version.clone());
            let on_retry = on_action.clone();
            Some(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!(
                            "{menu_prefix}-runtime-model-picker-retry-{agent_key}"
                        )))
                        .xsmall()
                        .outline()
                        .label(locale::text("Retry", "重试", "重試"))
                        .on_click(move |_, window, cx| {
                            on_retry(
                                AgentUpdatePanelAction::UpdateOne(agent_id.clone()),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(dismiss)
                    .into_any_element(),
            )
        }
        AgentUpdateItemLifecycle::Updating | AgentUpdateItemLifecycle::Updated { .. } => None,
    };

    let mut row = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .pl(px(12.0))
        .pr(px(8.0))
        .py(px(6.0))
        .child(
            h_flex()
                .min_w_0()
                .flex_1()
                .items_center()
                .gap_2()
                .child(leading_icon)
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap(px(1.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(type_scale::menu_row())
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(title),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(type_scale::menu_subline())
                                .text_color(cx.theme().muted_foreground)
                                .child(subtitle),
                        ),
                ),
        );

    if let Some(action) = trailing_action {
        row = row.child(div().flex_none().child(action));
    }

    row.into_any_element()
}

pub(crate) fn update_trigger_tooltip(
    app_version: &str,
    app_visible: bool,
    agent_actionable: usize,
) -> String {
    match (app_visible, agent_actionable) {
        (true, 0) => {
            if app_version.is_empty() {
                locale::text("Update available", "有可用更新", "有可用更新").to_string()
            } else {
                format!(
                    "{} {app_version}",
                    locale::text("Update available", "有可用更新", "有可用更新")
                )
            }
        }
        (false, 0) => locale::text("Update available", "有可用更新", "有可用更新").to_string(),
        (false, count) => match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("{count} 个托管 Agent 有可用更新"),
            locale::ResolvedLocale::ZhTw => format!("{count} 個託管 Agent 有可用更新"),
            _ => {
                if count == 1 {
                    "1 managed Agent update available".to_string()
                } else {
                    format!("{count} managed Agent updates available")
                }
            }
        },
        (true, count) => match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => {
                if app_version.is_empty() {
                    format!("Vibex 更新 + {count} 个托管 Agent 更新可用")
                } else {
                    format!("Vibex {app_version} + {count} 个托管 Agent 更新可用")
                }
            }
            locale::ResolvedLocale::ZhTw => {
                if app_version.is_empty() {
                    format!("Vibex 更新 + {count} 個託管 Agent 更新可用")
                } else {
                    format!("Vibex {app_version} + {count} 個託管 Agent 更新可用")
                }
            }
            _ => {
                if app_version.is_empty() {
                    format!("Vibex update + {count} managed Agent updates available")
                } else {
                    format!("Vibex {app_version} + {count} managed Agent updates available")
                }
            }
        },
    }
}

pub(crate) fn format_manual_check_toast(
    snapshot: &AgentUpdateSummarySnapshot,
    notice: &AgentUpdateBatchNotice,
) -> (NotificationType, String) {
    if !notice.auto_updated.is_empty() {
        return (
            NotificationType::Success,
            format_auto_updated_summary(&notice.auto_updated),
        );
    }
    if !notice.failed.is_empty() && snapshot.actionable_count() == notice.failed.len() {
        return (
            NotificationType::Error,
            format_failed_summary(&notice.failed),
        );
    }
    if snapshot.managed_installed_count == 0 {
        return (
            NotificationType::Info,
            locale::text(
                "No Vibex-managed Agents are installed on this machine.",
                "本机暂无 Vibex 托管安装的 Agent。",
                "本機暫無 Vibex 託管安裝的 Agent。",
            )
            .to_string(),
        );
    }
    let actionable = snapshot.actionable_count();
    if actionable == 0 {
        return (
            NotificationType::Success,
            locale::text(
                "All Vibex-managed Agents are up to date.",
                "所有 Vibex 托管安装的 Agent 均已是最新版本。",
                "所有 Vibex 託管安裝的 Agent 均已是最新版本。",
            )
            .to_string(),
        );
    }
    let message = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => {
            format!("发现 {actionable} 个托管 Agent 可用更新，可在标题栏更新面板查看。")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("發現 {actionable} 個託管 Agent 可用更新，可在標題列更新面板檢視。")
        }
        _ => {
            if actionable == 1 {
                "1 Vibex-managed Agent update is ready in the title bar.".to_string()
            } else {
                format!("{actionable} Vibex-managed Agent updates are ready in the title bar.")
            }
        }
    };
    (NotificationType::Info, message)
}

/// Formats an in-app toast for a background cycle.
///
/// Silent background discoveries (`newly_available`) intentionally return
/// `None` so background checks never interrupt active coding sessions.
pub(crate) fn format_background_toast(
    notice: &AgentUpdateBatchNotice,
) -> Option<(NotificationType, String)> {
    if !notice.failed.is_empty() {
        return Some((
            NotificationType::Error,
            format_failed_summary(&notice.failed),
        ));
    }
    if !notice.auto_updated.is_empty() {
        return Some((
            NotificationType::Success,
            format_auto_updated_summary(&notice.auto_updated),
        ));
    }
    None
}

pub(crate) fn format_os_notification_body(newly_available: &[AgentUpdateItem]) -> Option<String> {
    match newly_available {
        [] => None,
        [only] => Some(match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!(
                "{} {} -> {} 已就绪，可在 Vibex 中更新。",
                only.label, only.installed_version, only.available_version
            ),
            locale::ResolvedLocale::ZhTw => format!(
                "{} {} -> {} 已就緒，可在 Vibex 中更新。",
                only.label, only.installed_version, only.available_version
            ),
            _ => format!(
                "{} {} -> {} is ready to update in Vibex.",
                only.label, only.installed_version, only.available_version
            ),
        }),
        [first, second] => Some(match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!(
                "{} 和 {} 有可用更新，可在 Vibex 中一键更新。",
                first.label, second.label
            ),
            locale::ResolvedLocale::ZhTw => format!(
                "{} 和 {} 有可用更新，可在 Vibex 中一鍵更新。",
                first.label, second.label
            ),
            _ => format!(
                "{} and {} have updates ready in Vibex.",
                first.label, second.label
            ),
        }),
        [first, second, rest @ ..] => {
            let more = rest.len();
            Some(match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => format!(
                    "{}、{} 等 {} 个托管 Agent 有可用更新。",
                    first.label,
                    second.label,
                    more + 2
                ),
                locale::ResolvedLocale::ZhTw => format!(
                    "{}、{} 等 {} 個託管 Agent 有可用更新。",
                    first.label,
                    second.label,
                    more + 2
                ),
                _ => format!(
                    "{}, {}, and {more} more managed Agents have updates ready in Vibex.",
                    first.label, second.label
                ),
            })
        }
    }
}

fn format_auto_updated_summary(updated: &[AgentUpdateItem]) -> String {
    match updated {
        [] => String::new(),
        [only] => match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => {
                format!("已自动更新 {} 至 {}。", only.label, only.installed_version)
            }
            locale::ResolvedLocale::ZhTw => {
                format!("已自動更新 {} 至 {}。", only.label, only.installed_version)
            }
            _ => format!(
                "Automatically updated {} to {}.",
                only.label, only.installed_version
            ),
        },
        items => {
            let count = items.len();
            let names = items
                .iter()
                .take(2)
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => {
                    format!("已自动更新 {count} 个托管 Agent（{names}）。")
                }
                locale::ResolvedLocale::ZhTw => {
                    format!("已自動更新 {count} 個託管 Agent（{names}）。")
                }
                _ => {
                    format!("Automatically updated {count} managed Agents ({names}).")
                }
            }
        }
    }
}

fn format_failed_summary(failed: &[AgentUpdateItem]) -> String {
    match failed {
        [] => String::new(),
        [only] => match &only.lifecycle {
            AgentUpdateItemLifecycle::Failed { message, .. } => match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => format!("更新 {} 失败：{message}", only.label),
                locale::ResolvedLocale::ZhTw => format!("更新 {} 失敗：{message}", only.label),
                _ => {
                    format!("Failed to update {}: {message}", only.label)
                }
            },
            _ => match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => format!("更新 {} 失败。", only.label),
                locale::ResolvedLocale::ZhTw => format!("更新 {} 失敗。", only.label),
                _ => format!("Failed to update {}.", only.label),
            },
        },
        items => {
            let count = items.len();
            match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => {
                    format!("{count} 个托管 Agent 更新失败，请在标题栏更新面板中重试。")
                }
                locale::ResolvedLocale::ZhTw => {
                    format!("{count} 個託管 Agent 更新失敗，請在標題列更新面板中重試。")
                }
                _ => {
                    format!("{count} managed Agent updates failed. Open the update panel to retry.")
                }
            }
        }
    }
}

/// Renders the Managed Agent updates block inside the unified title-bar update
/// panel.
pub(crate) fn render_managed_agent_updates_section<F>(
    snapshot: &AgentUpdateSummarySnapshot,
    on_action: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(AgentUpdatePanelAction, &mut Window, &mut App) + Clone + 'static,
{
    let available_count = snapshot.available_count();
    let actionable_count = snapshot.actionable_count();
    let badge_count = if actionable_count > 0 {
        actionable_count
    } else {
        snapshot.items.len()
    };

    let muted_fg = cx.theme().muted_foreground;
    let border_color = cx.theme().border;
    let mono_font = cx.theme().mono_font_family.clone();

    let mut header = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(muted_fg)
                        .child(locale::text(
                            "Managed Agent updates",
                            "托管 Agent 更新",
                            "託管 Agent 更新",
                        )),
                )
                .child(status_pill(badge_count.to_string(), cx.theme().primary)),
        );

    if available_count >= 2 {
        let on_all = on_action.clone();
        header = header.child(
            Button::new("agent-updates-update-all")
                .xsmall()
                .primary()
                .label(locale::text("Update all", "全部更新", "全部更新"))
                .on_click(move |_, window, cx| {
                    on_all(AgentUpdatePanelAction::UpdateAll, window, cx);
                }),
        );
    }

    let mut rows = v_flex().w_full().min_w_0().gap_2();
    for item in &snapshot.items {
        rows = rows.child(render_agent_update_row(
            item,
            mono_font.clone(),
            on_action.clone(),
            cx,
        ));
    }

    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(header)
        .child(
            div()
                .id("agent-updates-scroll-list")
                .w_full()
                .min_w_0()
                .max_h(px(280.0))
                .overflow_y_scroll()
                .child(rows),
        )
        .border_color(border_color)
        .into_any_element()
}

fn render_agent_update_row<F>(
    item: &AgentUpdateItem,
    mono_font: SharedString,
    on_action: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(AgentUpdatePanelAction, &mut Window, &mut App) + Clone + 'static,
{
    let muted_fg = cx.theme().muted_foreground;
    let agent_key = item.agent_id.as_str().to_string();

    let (badge_label, badge_color): (&'static str, Hsla) = match &item.lifecycle {
        AgentUpdateItemLifecycle::UpdateAvailable => {
            if item.is_verified_target {
                (
                    locale::text("Verified", "已验证", "已驗證"),
                    cx.theme().success,
                )
            } else {
                (
                    locale::text("Latest", "最新版", "最新版"),
                    cx.theme().primary,
                )
            }
        }
        AgentUpdateItemLifecycle::PendingIdle { .. } => (
            locale::text("Waiting for idle", "等待空闲", "等待閒置"),
            cx.theme().warning,
        ),
        AgentUpdateItemLifecycle::Updating => (
            locale::text("Updating", "更新中", "更新中"),
            cx.theme().primary,
        ),
        AgentUpdateItemLifecycle::Updated { .. } => (
            locale::text("Updated", "已更新", "已更新"),
            cx.theme().success,
        ),
        AgentUpdateItemLifecycle::Failed { .. } => {
            (locale::text("Failed", "失败", "失敗"), cx.theme().danger)
        }
    };

    let version_delta = match &item.lifecycle {
        AgentUpdateItemLifecycle::Updated { previous_version } => {
            format!("{previous_version} -> {}", item.installed_version)
        }
        _ => format!("{} -> {}", item.installed_version, item.available_version),
    };

    let mut detail_row = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_family(mono_font)
                .text_color(muted_fg)
                .truncate()
                .child(version_delta),
        );

    if item.requires_node_24 {
        detail_row = detail_row.child(status_pill("Node 24+".to_string(), muted_fg));
    }

    let mut card = v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .p_2()
        .rounded(px(8.0))
        .bg(cx.theme().secondary.opacity(0.45))
        .border_1()
        .border_color(cx.theme().border.opacity(0.55))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .flex_1()
                        .child(agent_brand_icon(item.agent_id.as_str(), px(16.0), None))
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .truncate()
                                .child(item.label.clone()),
                        ),
                )
                .child(status_pill(badge_label.to_string(), badge_color)),
        )
        .child(detail_row);

    match &item.lifecycle {
        AgentUpdateItemLifecycle::PendingIdle { active_sessions } => {
            let count = *active_sessions;
            let note = match locale::current_locale() {
                locale::ResolvedLocale::ZhCn => {
                    format!("等待 {count} 个活跃会话空闲后自动更新。")
                }
                locale::ResolvedLocale::ZhTw => {
                    format!("等待 {count} 個使用中工作階段閒置後自動更新。")
                }
                _ => {
                    if count == 1 {
                        "Waiting for 1 active session to finish.".to_string()
                    } else {
                        format!("Waiting for {count} active sessions to finish.")
                    }
                }
            };
            card = card.child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(cx.theme().warning)
                    .child(note),
            );
        }
        AgentUpdateItemLifecycle::Failed { message, .. } => {
            card = card.child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(cx.theme().danger)
                    .child(message.clone()),
            );
        }
        _ => {}
    }

    let action_bar = match &item.lifecycle {
        AgentUpdateItemLifecycle::UpdateAvailable => {
            let agent_id_skip = item.agent_id.clone();
            let version_skip = item.available_version.clone();
            let on_skip = on_action.clone();
            let agent_id_update = item.agent_id.clone();
            let on_update = on_action;
            Some(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap_1p5()
                    .child(
                        Button::new(SharedString::from(format!("agent-update-skip-{agent_key}")))
                            .xsmall()
                            .ghost()
                            .label(locale::text("Skip", "跳过", "略過"))
                            .on_click(move |_, window, cx| {
                                on_skip(
                                    AgentUpdatePanelAction::SkipVersion {
                                        agent_id: agent_id_skip.clone(),
                                        version: version_skip.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "agent-update-install-{agent_key}"
                        )))
                        .xsmall()
                        .primary()
                        .label(locale::text("Update", "更新", "更新"))
                        .on_click(move |_, window, cx| {
                            on_update(
                                AgentUpdatePanelAction::UpdateOne(agent_id_update.clone()),
                                window,
                                cx,
                            );
                        }),
                    )
                    .into_any_element(),
            )
        }
        AgentUpdateItemLifecycle::PendingIdle { .. } => {
            let agent_id = item.agent_id.clone();
            Some(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .child(
                        Button::new(SharedString::from(format!(
                            "agent-update-cancel-{agent_key}"
                        )))
                        .xsmall()
                        .ghost()
                        .label(locale::text("Cancel", "取消", "取消"))
                        .on_click(move |_, window, cx| {
                            on_action(
                                AgentUpdatePanelAction::CancelPending(agent_id.clone()),
                                window,
                                cx,
                            );
                        }),
                    )
                    .into_any_element(),
            )
        }
        AgentUpdateItemLifecycle::Updating => Some(
            Progress::new(SharedString::from(format!(
                "agent-update-progress-{agent_key}"
            )))
            .small()
            .loading(true)
            .into_any_element(),
        ),
        AgentUpdateItemLifecycle::Updated { .. } => {
            if item.can_rollback() {
                let agent_id = item.agent_id.clone();
                Some(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_end()
                        .child(
                            Button::new(SharedString::from(format!(
                                "agent-update-rollback-{agent_key}"
                            )))
                            .xsmall()
                            .secondary()
                            .icon(IconName::Undo2)
                            .label(locale::text("Rollback", "回滚", "還原"))
                            .on_click(move |_, window, cx| {
                                on_action(
                                    AgentUpdatePanelAction::Rollback(agent_id.clone()),
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .into_any_element(),
                )
            } else {
                None
            }
        }
        AgentUpdateItemLifecycle::Failed { .. } => {
            let agent_id_retry = item.agent_id.clone();
            let on_retry = on_action.clone();
            let mut bar = h_flex().w_full().items_center().justify_end().gap_1p5();
            if item.can_rollback() {
                let agent_id_rb = item.agent_id.clone();
                bar = bar.child(
                    Button::new(SharedString::from(format!(
                        "agent-update-rollback-{agent_key}"
                    )))
                    .xsmall()
                    .ghost()
                    .label(locale::text("Rollback", "回滚", "還原"))
                    .on_click(move |_, window, cx| {
                        on_action(
                            AgentUpdatePanelAction::Rollback(agent_id_rb.clone()),
                            window,
                            cx,
                        );
                    }),
                );
            }
            bar = bar.child(
                Button::new(SharedString::from(format!(
                    "agent-update-retry-{agent_key}"
                )))
                .xsmall()
                .secondary()
                .label(locale::text("Retry", "重试", "重試"))
                .on_click(move |_, window, cx| {
                    on_retry(
                        AgentUpdatePanelAction::UpdateOne(agent_id_retry.clone()),
                        window,
                        cx,
                    );
                }),
            );
            Some(bar.into_any_element())
        }
    };

    if let Some(bar) = action_bar {
        card = card.child(bar);
    }

    card.into_any_element()
}

fn status_pill(label: String, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .px_1p5()
        .py(px(1.5))
        .rounded_full()
        .bg(color.opacity(0.14))
        .text_color(color)
        .text_size(px(10.5))
        .font_medium()
        .child(label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(id: &str, label: &str, lifecycle: AgentUpdateItemLifecycle) -> AgentUpdateItem {
        AgentUpdateItem {
            agent_id: AgentId::parse(id).expect("valid agent id"),
            label: label.to_string(),
            installed_version: "1.0.0".to_string(),
            available_version: "1.1.0".to_string(),
            verified_version: Some("1.1.0".to_string()),
            is_verified_target: true,
            supports_rollback: true,
            requires_node_24: false,
            lifecycle,
        }
    }

    #[test]
    fn silent_background_discoveries_never_trigger_in_app_toast() {
        let notice = AgentUpdateBatchNotice {
            notice_seq: 1,
            from_manual_check: false,
            newly_available: vec![sample_item(
                "claude",
                "Claude Code",
                AgentUpdateItemLifecycle::UpdateAvailable,
            )],
            auto_updated: Vec::new(),
            failed: Vec::new(),
        };
        assert!(format_background_toast(&notice).is_none());
    }

    #[test]
    fn background_auto_update_and_failure_produce_aggregated_toasts() {
        let auto_notice = AgentUpdateBatchNotice {
            notice_seq: 2,
            from_manual_check: false,
            newly_available: Vec::new(),
            auto_updated: vec![sample_item(
                "codex",
                "Codex",
                AgentUpdateItemLifecycle::Updated {
                    previous_version: "0.9.0".to_string(),
                },
            )],
            failed: Vec::new(),
        };
        let (tone, body) = format_background_toast(&auto_notice).expect("auto-update toast");
        assert!(matches!(tone, NotificationType::Success));
        assert!(body.contains("Codex"));

        let fail_notice = AgentUpdateBatchNotice {
            notice_seq: 3,
            from_manual_check: false,
            newly_available: Vec::new(),
            auto_updated: Vec::new(),
            failed: vec![sample_item(
                "zcode",
                "ZCode",
                AgentUpdateItemLifecycle::Failed {
                    code: "network".to_string(),
                    message: "timeout".to_string(),
                },
            )],
        };
        let (tone, body) = format_background_toast(&fail_notice).expect("failure toast");
        assert!(matches!(tone, NotificationType::Error));
        assert!(body.contains("ZCode"));
    }

    #[test]
    fn os_notification_aggregates_multiple_agents_into_one_message() {
        assert!(format_os_notification_body(&[]).is_none());

        let one = vec![sample_item(
            "claude",
            "Claude Code",
            AgentUpdateItemLifecycle::UpdateAvailable,
        )];
        let body_one = format_os_notification_body(&one).expect("one item body");
        assert!(body_one.contains("Claude Code"));

        let three = vec![
            sample_item(
                "claude",
                "Claude Code",
                AgentUpdateItemLifecycle::UpdateAvailable,
            ),
            sample_item("codex", "Codex", AgentUpdateItemLifecycle::UpdateAvailable),
            sample_item(
                "qwen-code",
                "Qwen Code",
                AgentUpdateItemLifecycle::UpdateAvailable,
            ),
        ];
        let body_three = format_os_notification_body(&three).expect("three items body");
        assert!(body_three.contains("Claude Code"));
        assert!(body_three.contains("Codex"));
    }

    #[test]
    fn snapshot_mutation_detector_triggers_on_new_completion_and_check_delta_only() {
        let base = AgentUpdateSummarySnapshot {
            seq: 1,
            checking: false,
            last_checked_at_ms: Some(1_000),
            managed_installed_count: 1,
            items: vec![sample_item(
                "claude",
                "Claude Code",
                AgentUpdateItemLifecycle::UpdateAvailable,
            )],
            last_notice: None,
        };
        assert!(!snapshot_mutated_installations(&base, &base));

        // Moving to Updating does not mutate disk installations yet.
        let mut updating = base.clone();
        updating.seq = 2;
        updating.items[0].lifecycle = AgentUpdateItemLifecycle::Updating;
        assert!(!snapshot_mutated_installations(&base, &updating));

        // Completing the update triggers a management refresh once, not on repeat.
        let mut updated = updating.clone();
        updated.seq = 3;
        updated.items[0].installed_version = "1.1.0".to_string();
        updated.items[0].lifecycle = AgentUpdateItemLifecycle::Updated {
            previous_version: "1.0.0".to_string(),
        };
        assert!(snapshot_mutated_installations(&updating, &updated));
        assert!(!snapshot_mutated_installations(&updated, &updated));

        // A new check timestamp with changed items triggers a refresh.
        let mut next_check = base.clone();
        next_check.seq = 4;
        next_check.last_checked_at_ms = Some(2_000);
        next_check.items.push(sample_item(
            "codex",
            "Codex",
            AgentUpdateItemLifecycle::UpdateAvailable,
        ));
        assert!(snapshot_mutated_installations(&base, &next_check));
    }

    #[test]
    fn model_picker_update_item_matches_only_actionable_entry_for_selected_agent() {
        let claude = AgentId::parse("claude").unwrap();
        let codex = AgentId::parse("codex").unwrap();
        let gemini = AgentId::parse("gemini").unwrap();

        let snapshot = AgentUpdateSummarySnapshot {
            seq: 1,
            checking: false,
            last_checked_at_ms: Some(1_000),
            managed_installed_count: 2,
            items: vec![
                sample_item(
                    "claude",
                    "Claude Code",
                    AgentUpdateItemLifecycle::UpdateAvailable,
                ),
                sample_item(
                    "codex",
                    "Codex",
                    AgentUpdateItemLifecycle::Updated {
                        previous_version: "1.0.0".to_string(),
                    },
                ),
            ],
            last_notice: None,
        };

        assert_eq!(
            model_picker_update_item(&snapshot, &claude).map(|item| item.agent_id.as_str()),
            Some("claude")
        );
        assert!(
            model_picker_update_item(&snapshot, &codex).is_none(),
            "completed updates must not keep prompting in the model picker"
        );
        assert!(model_picker_update_item(&snapshot, &gemini).is_none());

        for lifecycle in [
            AgentUpdateItemLifecycle::PendingIdle { active_sessions: 1 },
            AgentUpdateItemLifecycle::Updating,
            AgentUpdateItemLifecycle::Failed {
                code: "err".to_string(),
                message: "boom".to_string(),
            },
        ] {
            let mut active = snapshot.clone();
            active.items[0].lifecycle = lifecycle;
            assert!(model_picker_update_item(&active, &claude).is_some());
        }
    }
}
