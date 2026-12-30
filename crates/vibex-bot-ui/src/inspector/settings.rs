//! Settings drill-down views (`SettingsRoot` + 7 subpages) for the Bot Right
//! Inspector, using single-layer macOS-style inset groups with 1px hairlines.

use std::{sync::Arc, time::Duration};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    BotAutonomyPreset, BotAvatarColor, BotBackingKind, BotLiveBackendSelection, BotLiveBrainSource,
    BotLiveCapabilitySupport, BotLiveCaptureScope, BotLiveCoPilotConfig, BotLiveCoPilotMode,
    BotLiveCoPilotPhase, BotLiveSttConfig, BotLiveTtsConfig, BotMemoryScope, BotRemoteGrantKind,
    BotReplyStyle, BotStatusSnapshot, CloudAssistantAccountUpdateRequest,
    CloudAssistantConnectionState, ComputerPlatform, DEFAULT_GEMINI_LIVE_MODEL,
    REMOTE_CAPABILITY_BOT_EVENTS_V1, REMOTE_CAPABILITY_PEER_FEDERATION_V1, ScheduledTaskStatus,
    default_bot_silhouette, default_native_realtime_model,
};
use vibex_ui::bot_avatar::{parse_silhouette_json, to_silhouette_json};

use crate::{
    avatar::AvatarLiveClock,
    bridge::{BotRoutinePreset, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    carousel::avatar_preset_carousel,
    color_picker::{rainbow_color_trigger, render_color_picker_panel},
    controls::{
        badge_pill, choice_pill, format_bytes, format_schedule_label, gradient_button, icon_btn,
        pill_button, toggle_switch,
    },
    icons,
    runtime_picker::{
        render_brand_icon, resolve_effective_selection, resolve_runtime_summary_icon,
        runtime_status_badge, summarize_runtime,
    },
    theme::{
        ALL_AVATAR_COLORS, SpaceTheme, autonomy_label, bot_palette, reply_style_label, with_alpha,
    },
};

use super::{
    BotInspectorRoute, BotInspectorSignals, BotSettingsPage,
    primitives::{
        breadcrumb_bar, clean_journal_summary, expand_list_toggle_btn,
        humanize_memory_journal_action, info_row, inset_action_row, inset_divider, inset_group,
        inset_nav_row, inset_toggle_row, shorten_display_path, styled_input,
    },
};

/// Human-readable localized title for each Settings drill-down subpage.
pub(crate) fn settings_page_title(
    page: BotSettingsPage,
    is_cloud: bool,
    locale: BotSpaceLocale,
) -> &'static str {
    match page {
        BotSettingsPage::AgentModel => locale.tr("Agent & Model", "Agent 与模型", "Agent 與模型"),
        BotSettingsPage::IdentityBehavior => {
            if is_cloud {
                locale.tr("Identity & Appearance", "形象与资料", "形象與資料")
            } else {
                locale.tr("Identity & Behavior", "形象与行为", "形象與行為")
            }
        }
        BotSettingsPage::TagGroup => {
            if is_cloud {
                locale.tr("Tag", "标签", "標籤")
            } else {
                locale.tr("Tag & Group", "标签与分组", "標籤與分組")
            }
        }
        BotSettingsPage::Automation => locale.tr("Automation", "自动化与巡检", "自動化與巡檢"),
        BotSettingsPage::MemoryMaintenance => {
            locale.tr("Memory Maintenance", "记忆与整理", "記憶與整理")
        }
        BotSettingsPage::SayGoHost => {
            locale.tr("SayGo & Host", "SayGo 与本机环境", "SayGo 與本機環境")
        }
        BotSettingsPage::RemoteAccess => locale.tr("Links & Remote", "互联与远程", "互聯與遠端"),
    }
}

/// Renders either `SettingsRoot` or a drilled-in `SettingsSubpage` inside the
/// Right Inspector shell with a sticky 46px breadcrumb bar.
pub(crate) fn render_bot_settings_view(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    subpage: Option<BotSettingsPage>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let is_cloud = status.bot.backing_kind == BotBackingKind::CloudAssistant;
    let bot_name = status.bot.name.clone();
    let settings_label = locale.tr("Settings", "设置", "設定");
    let sub_title = subpage.map(|p| settings_page_title(p, is_cloud, locale));

    let settings_scroll_ref = element_ref();
    if subpage.is_none() && sig.restore_settings_scroll.get_untracked() {
        sig.restore_settings_scroll.set(false);
        let saved_y = sig.settings_root_scroll_y.get_untracked();
        if saved_y > 0.5 {
            let sr = settings_scroll_ref;
            set_timeout(Duration::from_millis(16), move || {
                sr.scroll_to(Point::new(px(0.0), px(saved_y)), false);
            });
        }
    }

    let go_back = move || {
        sig.runtime_edit_open.set(false);
        match sig.route.get_untracked() {
            BotInspectorRoute::SettingsSubpage(_) => {
                sig.restore_settings_scroll.set(true);
                sig.route.set(BotInspectorRoute::SettingsRoot);
            }
            BotInspectorRoute::SettingsRoot | BotInspectorRoute::ItemDetail(_) => {
                sig.route.set(BotInspectorRoute::WorkTabs);
            }
            BotInspectorRoute::WorkTabs => {}
        }
    };
    let exit_to_work = move || {
        sig.runtime_edit_open.set(false);
        sig.route.set(BotInspectorRoute::WorkTabs);
    };
    let to_settings_root = move || {
        sig.runtime_edit_open.set(false);
        sig.restore_settings_scroll.set(true);
        sig.route.set(BotInspectorRoute::SettingsRoot);
    };

    let header = breadcrumb_bar(
        &bot_name,
        settings_label,
        sub_title,
        theme,
        go_back,
        exit_to_work,
        to_settings_root,
    );

    let body = match subpage {
        None => {
            if is_cloud {
                render_cloud_settings_root(snap, status, theme, bridge, sig).into_element()
            } else {
                render_settings_root(snap, status, theme, bridge, sig).into_element()
            }
        }
        Some(BotSettingsPage::AgentModel) => {
            render_agent_model_subpage(snap, status, theme, sig).into_element()
        }
        Some(BotSettingsPage::IdentityBehavior) => {
            render_identity_behavior_subpage(snap, status, theme, bridge, sig, avatar_clock)
                .into_element()
        }
        Some(BotSettingsPage::TagGroup) => {
            render_tag_group_subpage(snap, status, theme, bridge, sig).into_element()
        }
        Some(BotSettingsPage::Automation) => {
            render_automation_subpage(snap, status, theme, bridge, sig).into_element()
        }
        Some(BotSettingsPage::MemoryMaintenance) => {
            render_memory_maintenance_subpage(snap, status, theme, bridge, sig).into_element()
        }
        Some(BotSettingsPage::SayGoHost) => {
            render_saygo_host_subpage(snap, status, theme, bridge, sig).into_element()
        }
        Some(BotSettingsPage::RemoteAccess) => {
            render_remote_access_subpage(snap, status, theme, bridge, sig).into_element()
        }
    };

    let is_root = subpage.is_none();
    view()
        .w_full()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(header)
        .child(
            scroll()
                .element_ref(&settings_scroll_ref)
                .on_scroll(move |ev: &ScrollEvent| {
                    if is_root {
                        sig.settings_root_scroll_y.set(ev.offset.y.0);
                    }
                })
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().p(px(14.0)).gap(px(16.0)).child(body)),
        )
}

// ---------------------------------------------------------------------------
// Cloud Assistant Settings Root (trimmed from Local Bot Settings Root)
// ---------------------------------------------------------------------------

fn render_cloud_settings_root(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let account = crate::cloud_assistant::account_for_bot(snap, &bot.id);
    let is_narrow = sig.is_narrow();
    let is_paused = bot.paused;

    let current_tag = snap
        .bot_tags
        .get(&bot.id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let tag_value = current_tag
        .map(ToString::to_string)
        .unwrap_or_else(|| locale.tr("None", "无", "無").to_string());
    let service_value = account.map(|a| a.connector_display_name.clone());

    let b_pause = bridge.clone();
    let bid_pause = bot.id.clone();

    let identity_rows = view()
        .child(inset_nav_row(
            Some(icons::sliders()),
            locale.tr("Identity & Appearance", "形象与资料", "形象與資料"),
            None,
            (!is_narrow).then_some(service_value).flatten(),
            None,
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::IdentityBehavior,
                ));
            },
        ))
        .child(inset_divider(true, theme))
        .child(inset_nav_row(
            Some(icons::tag()),
            locale.tr("Tag", "标签", "標籤"),
            None,
            (!is_narrow).then_some(tag_value),
            None,
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::TagGroup,
                ));
            },
        ))
        .child(inset_divider(true, theme))
        .child(inset_toggle_row(
            Some(icons::zap()),
            locale.tr("Active", "启用状态", "啟用狀態"),
            None,
            None,
            !is_paused,
            theme.primary,
            theme,
            None,
            move || {
                b_pause.send(BotSpaceCommand::SetBotPaused {
                    bot_id: bid_pause.clone(),
                    paused: !is_paused,
                });
            },
        ));

    let mut out = view().w_full().gap(px(14.0)).child(inset_group(
        Some(locale.tr("Identity", "形象与资料", "形象與資料")),
        None,
        identity_rows,
        theme,
    ));

    if let Some(acc) = account {
        let is_advisory_disabled =
            acc.connection_state == CloudAssistantConnectionState::DisabledByAdvisory;
        let receive_proactive = acc.receive_proactive;
        let acc_proactive = acc.account_id.clone();
        let b_proactive = bridge.clone();

        let mut conn_rows = view().child(view().px(px(13.0)).py(px(9.0)).child(info_row(
            locale.tr("Service", "服务", "服務"),
            acc.connector_display_name.clone(),
            theme,
        )));
        if let Some(email) = acc
            .account_email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            conn_rows = conn_rows.child(inset_divider(false, theme)).child(
                view().px(px(13.0)).py(px(9.0)).child(info_row(
                    locale.tr("Account", "账号", "帳號"),
                    email.to_string(),
                    theme,
                )),
            );
        }
        if let Some(ref pid) = acc.plugin_id {
            let plugin_val = match acc.plugin_version.as_deref() {
                Some(ver) => format!("v{ver}"),
                None => pid.clone(),
            };
            let b_plugin = bridge.clone();
            let pid_open = Some(pid.clone());
            conn_rows = conn_rows
                .child(inset_divider(false, theme))
                .child(inset_nav_row(
                    Some(icons::cloud()),
                    locale.tr("Connector plugin", "连接器插件", "連接器外掛"),
                    None,
                    (!is_narrow).then_some(plugin_val),
                    is_advisory_disabled.then_some(theme.danger),
                    theme,
                    move || {
                        b_plugin.send(BotSpaceCommand::OpenPluginsConnectors {
                            plugin_id: pid_open.clone(),
                        });
                    },
                ));
        }

        conn_rows = conn_rows
            .child(inset_divider(true, theme))
            .child(inset_toggle_row(
                Some(icons::eye()),
                locale.tr(
                    "Receive proactive updates",
                    "接收主动消息提醒",
                    "接收主動訊息提醒",
                ),
                None,
                None,
                receive_proactive,
                theme.primary,
                theme,
                None,
                move || {
                    b_proactive.send(BotSpaceCommand::UpdateCloudAssistantAccount(
                        CloudAssistantAccountUpdateRequest {
                            account_id: acc_proactive.clone(),
                            display_name: None,
                            accent_color: None,
                            receive_proactive: Some(!receive_proactive),
                            paused: None,
                        },
                    ));
                },
            ));

        if !is_advisory_disabled {
            let acc_sync = acc.account_id.clone();
            let b_sync = bridge.clone();
            let acc_rec = acc.account_id.clone();
            let cid_rec = acc.connector_id.clone();
            let b_rec = bridge.clone();
            conn_rows = conn_rows
                .child(inset_divider(true, theme))
                .child(inset_action_row(
                    icons::refresh_cw(),
                    locale.tr("Sync now", "立即同步", "立即同步"),
                    theme.fg,
                    theme,
                    move || {
                        b_sync.send(BotSpaceCommand::RetryCloudAssistantSync {
                            account_id: acc_sync.clone(),
                        });
                    },
                ))
                .child(inset_divider(true, theme))
                .child(inset_action_row(
                    icons::cloud(),
                    locale.tr("Reconnect account", "重新登录账号", "重新登入帳號"),
                    theme.fg,
                    theme,
                    move || {
                        b_rec.send(BotSpaceCommand::OpenCloudAssistantDialog {
                            reconnect_account_id: Some(acc_rec.clone()),
                            connector_id: Some(cid_rec.clone()),
                        });
                    },
                ));
        }

        out = out.child(inset_group(
            Some(locale.tr("Cloud Connection", "云端连接", "雲端連線")),
            None,
            conn_rows,
            theme,
        ));

        let confirming_disc = sig.confirm_delete_bot.get().as_ref() == Some(&bot.id);
        let b_disc = bridge;
        let acc_disc = acc.account_id.clone();
        let bid_arm = bot.id.clone();
        let disconnect_prompt = locale.tr_fmt(
            "Disconnect \"{name}\" from Vibex? Your remote conversation history stays untouched.",
            "断开「{name}」与 Vibex 的连接？仅移除本地凭证，不会删除云端历史会话。",
            "中斷「{name}」與 Vibex 的連線？僅移除本機憑證，不會刪除雲端歷史對話。",
            &[("name", bot.name.clone())],
        );

        let danger_footer = if confirming_disc {
            view()
                .w_full()
                .p(px(12.0))
                .rounded(px(11.0))
                .bg(with_alpha(theme.danger, 0.09))
                .border_1()
                .border_color(with_alpha(theme.danger, 0.24))
                .gap(px(8.0))
                .child(
                    text(disconnect_prompt)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || sig.confirm_delete_bot.set(None),
                        ))
                        .child(pill_button(
                            locale.tr("Disconnect", "确认断开", "確認中斷"),
                            Some(icons::trash()),
                            theme.danger,
                            theme.danger,
                            theme.danger_fg,
                            None,
                            move || {
                                sig.confirm_delete_bot.set(None);
                                b_disc.send(BotSpaceCommand::DisconnectCloudAssistant {
                                    account_id: acc_disc.clone(),
                                });
                            },
                        )),
                )
        } else {
            view().w_full().pt(px(2.0)).child(
                button()
                    .on_press(move || sig.confirm_delete_bot.set(Some(bid_arm.clone())))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .transition_colors()
                    .duration(120.0)
                    .hover(move |s| s.bg(with_alpha(theme.danger, 0.12)))
                    .child(svg(icons::trash()).size(px(13.5)).text_color(theme.danger))
                    .child(
                        text(locale.tr("Disconnect account", "断开账号", "中斷帳號"))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger),
                    ),
            )
        };
        out = out.child(danger_footer);
    }

    out
}

// ---------------------------------------------------------------------------
// Settings Root
// ---------------------------------------------------------------------------

fn render_settings_root(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;

    let effective_runtime = resolve_effective_selection(
        snap.runtime_catalog.as_deref(),
        snap.active_bot_runtime
            .as_ref()
            .or(bot.default_runtime.as_ref()),
    );
    let runtime_summary = summarize_runtime(
        snap.runtime_catalog.as_deref(),
        effective_runtime.as_ref(),
        locale,
    );

    let identity_value = format!(
        "{} · {}",
        reply_style_label(bot.reply_style, locale),
        autonomy_label(bot.autonomy_preset, locale)
    );

    let current_tag = snap.bot_tags.get(&bot.id).map(String::as_str).unwrap_or("");
    let current_group_name = snap
        .bot_group_assignments
        .get(&bot.id)
        .and_then(|gid| snap.custom_groups.iter().find(|g| &g.id == gid))
        .map(|g| g.name.as_str())
        .unwrap_or_else(|| locale.tr("Ungrouped", "未分组", "未分組"));
    let tag_group_value = if current_tag.trim().is_empty() {
        current_group_name.to_string()
    } else {
        format!("{} · {current_group_name}", current_tag.trim())
    };

    let mem = snap.direct_memory.as_ref();
    let has_soul_drift = mem.is_some_and(|m| m.soul_drift.is_some());
    let mem_value = mem.map(|m| format!("{}/{}", m.global_lines, m.global_max_lines.max(1)));
    let home_dir = mem.map(|m| m.home_dir.clone()).unwrap_or_default();

    let active_routines = snap
        .direct_routines
        .iter()
        .filter(|r| r.status == ScheduledTaskStatus::Active)
        .count();
    let look_enabled = bot.look_around.enabled;
    let automation_value = if active_routines > 0 {
        Some(locale.tr_fmt(
            "{count} routines",
            "{count} 项任务",
            "{count} 項任務",
            &[("count", active_routines.to_string())],
        ))
    } else {
        None
    };

    let saygo_cfg = snap
        .bot_live_configs
        .get(&bot.id)
        .cloned()
        .unwrap_or_else(|| BotLiveCoPilotConfig::default_for_autonomy(bot.autonomy_preset));
    let saygo_value = match saygo_cfg.backend.as_ref() {
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => {
            locale.tr("Bot default", "跟随默认", "跟隨預設").to_string()
        }
        Some(BotLiveBackendSelection::NativeRealtime { .. }) => locale
            .tr("Native realtime", "原生全双工", "原生全雙工")
            .to_string(),
        Some(BotLiveBackendSelection::Composed { .. }) => {
            locale.tr("Composed", "通用组合", "通用組合").to_string()
        }
    };

    let is_narrow = sig.is_narrow();
    let is_paused = bot.paused;
    let b_pause = bridge.clone();
    let bid_pause = bot.id.clone();
    let b_look = bridge.clone();
    let bid_look = bot.id.clone();

    // Group 1: Agent & Identity
    let agent_group_rows = view()
        .child(inset_nav_row(
            Some(icons::cpu()),
            locale.tr("Agent & Model", "Agent 与模型", "Agent 與模型"),
            None,
            (!is_narrow).then_some(runtime_summary.provider_model_label),
            None,
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::AgentModel,
                ));
            },
        ))
        .child(inset_divider(true, theme))
        .child(inset_nav_row(
            Some(icons::sliders()),
            locale.tr("Identity & Behavior", "形象与行为", "形象與行為"),
            None,
            (!is_narrow).then_some(identity_value),
            None,
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::IdentityBehavior,
                ));
            },
        ))
        .child(inset_divider(true, theme))
        .child(inset_nav_row(
            Some(icons::tag()),
            locale.tr("Tag & Group", "标签与分组", "標籤與分組"),
            None,
            (!is_narrow).then_some(tag_group_value),
            None,
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::TagGroup,
                ));
            },
        ))
        .child(inset_divider(true, theme))
        .child(inset_toggle_row(
            Some(icons::zap()),
            locale.tr("Active", "启用状态", "啟用狀態"),
            None,
            None,
            !is_paused,
            theme.primary,
            theme,
            None,
            move || {
                b_pause.send(BotSpaceCommand::SetBotPaused {
                    bot_id: bid_pause.clone(),
                    paused: !is_paused,
                });
            },
        ));

    // Group 2: Automation & Memory
    let auto_mem_rows = view()
        .child(inset_toggle_row(
            Some(icons::eye()),
            locale.tr(
                "Look Around & Routines",
                "主动巡检与例行任务",
                "主動巡檢與例行任務",
            ),
            None,
            if is_narrow { None } else { automation_value },
            look_enabled,
            theme.primary,
            theme,
            Some(Box::new(move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::Automation,
                ));
            })),
            move || {
                b_look.send(BotSpaceCommand::SetLookAround {
                    bot_id: bid_look.clone(),
                    enabled: !look_enabled,
                });
            },
        ))
        .child(inset_divider(true, theme))
        .child(inset_nav_row(
            Some(icons::brain()),
            locale.tr("Memory & Persona", "记忆整理与性格", "記憶整理與性格"),
            None,
            if is_narrow { None } else { mem_value },
            has_soul_drift.then_some(theme.warning),
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::MemoryMaintenance,
                ));
            },
        ));

    // Group 3: SayGo & Links
    let mut env_rows = view().child(inset_nav_row(
        Some(icons::mic()),
        locale.tr("SayGo & Host", "SayGo 与本机环境", "SayGo 與本機環境"),
        None,
        (!is_narrow).then_some(saygo_value),
        None,
        theme,
        move || {
            sig.route.set(BotInspectorRoute::SettingsSubpage(
                BotSettingsPage::SayGoHost,
            ));
        },
    ));
    // Always expose Links & Remote so users can configure the 4-chip Colleague Link preset
    // and pair colleagues directly from Bot Settings.
    let link_value =
        crate::colleague_link::peer_link_preset_label(bot.peer_link_preset, locale).to_string();
    env_rows = env_rows
        .child(inset_divider(true, theme))
        .child(inset_nav_row(
            Some(icons::link_chain()),
            locale.tr("Links & Remote", "互联与远程", "互聯與遠端"),
            None,
            (!is_narrow).then_some(link_value),
            None,
            theme,
            move || {
                sig.route.set(BotInspectorRoute::SettingsSubpage(
                    BotSettingsPage::RemoteAccess,
                ));
            },
        ));

    // Group 4: Backup & Workspace path
    let b_export = bridge.clone();
    let bid_export = bot.id.clone();
    let mut actions_rows = view().child(inset_action_row(
        icons::share_export(),
        locale.tr("Export Bot", "导出备份", "匯出備份"),
        theme.fg,
        theme,
        move || b_export.send(BotSpaceCommand::ExportBundle(bid_export.clone())),
    ));
    if !home_dir.trim().is_empty() {
        let b_copy = bridge.clone();
        let home_copy = home_dir;
        actions_rows = actions_rows
            .child(inset_divider(true, theme))
            .child(inset_action_row(
                icons::copy(),
                locale.tr("Copy workspace path", "复制工作区路径", "複製工作區路徑"),
                theme.fg,
                theme,
                move || b_copy.send(BotSpaceCommand::CopyText(home_copy.clone())),
            ));
    }

    // Quiet 2-step destructive Delete footer
    let confirming_del = sig.confirm_delete_bot.get().as_ref() == Some(&bot.id);
    let b_del = bridge;
    let bid_del = bot.id.clone();
    let bid_arm = bot.id.clone();
    let delete_prompt = locale.tr_fmt(
        "Permanently delete \"{name}\" and its memory?",
        "永久删除「{name}」及其记忆？",
        "永久刪除「{name}」及其記憶？",
        &[("name", bot.name.clone())],
    );

    let danger_footer = if confirming_del {
        view()
            .w_full()
            .p(px(12.0))
            .rounded(px(11.0))
            .bg(with_alpha(theme.danger, 0.09))
            .border_1()
            .border_color(with_alpha(theme.danger, 0.24))
            .gap(px(8.0))
            .child(
                text(delete_prompt)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.danger),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(pill_button(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        None,
                        move || sig.confirm_delete_bot.set(None),
                    ))
                    .child(pill_button(
                        locale.tr("Delete Bot", "删除 Bot", "刪除 Bot"),
                        Some(icons::trash()),
                        theme.danger,
                        theme.danger,
                        theme.danger_fg,
                        None,
                        move || {
                            sig.confirm_delete_bot.set(None);
                            b_del.send(BotSpaceCommand::DeleteBot(bid_del.clone()));
                        },
                    )),
            )
    } else {
        view().w_full().pt(px(2.0)).child(
            button()
                .on_press(move || sig.confirm_delete_bot.set(Some(bid_arm.clone())))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .cursor_pointer()
                .transition_colors()
                .duration(120.0)
                .hover(move |s| s.bg(with_alpha(theme.danger, 0.12)))
                .child(svg(icons::trash()).size(px(13.5)).text_color(theme.danger))
                .child(
                    text(locale.tr("Delete Bot", "删除 Bot", "刪除 Bot"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger),
                ),
        )
    };

    view()
        .w_full()
        .gap(px(14.0))
        .child(inset_group(
            Some(locale.tr("Agent & Identity", "引擎与身份", "引擎與身份")),
            None,
            agent_group_rows,
            theme,
        ))
        .child(inset_group(
            Some(locale.tr("Automation & Memory", "自动化与记忆", "自動化與記憶")),
            None,
            auto_mem_rows,
            theme,
        ))
        .child(inset_group(
            Some(locale.tr("SayGo & Links", "SayGo 与互联", "SayGo 與互聯")),
            None,
            env_rows,
            theme,
        ))
        .child(inset_group(None, None, actions_rows, theme))
        .child(danger_footer)
}

// ---------------------------------------------------------------------------
// Subpage 1: Agent & Model
// ---------------------------------------------------------------------------

fn render_agent_model_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let rt_edit_open = sig.runtime_edit_open.get();
    let effective_runtime = resolve_effective_selection(
        snap.runtime_catalog.as_deref(),
        snap.active_bot_runtime
            .as_ref()
            .or(bot.default_runtime.as_ref()),
    );
    let runtime_summary = summarize_runtime(
        snap.runtime_catalog.as_deref(),
        effective_runtime.as_ref(),
        locale,
    );
    let runtime_status = runtime_status_badge(
        snap.active_bot_runtime_state.as_ref(),
        locale,
        theme,
        theme.fg_secondary,
        theme.surface_subtle,
    );
    let runtime_icon = resolve_runtime_summary_icon(
        &runtime_summary,
        &snap.runtime_agent_icons,
        &snap.runtime_model_icons,
    );
    let mono_color = with_alpha(theme.fg, 0.88);
    let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);

    let mut picker_trigger = button()
        .on_press(move || sig.runtime_edit_open.set(!sig.runtime_edit_open.get()))
        .w_full()
        .min_h(px(40.0))
        .px(px(12.0))
        .py(px(8.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .bg(if rt_edit_open {
            theme.surface_active
        } else {
            Hsla::transparent_black()
        })
        .hover(move |s| s.bg(theme.surface_hover))
        .child(render_brand_icon(
            runtime_icon,
            icons::sparkles(),
            16.0,
            semantic_blue,
            mono_color,
        ))
        .child(
            text(runtime_summary.provider_model_label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(effort) = runtime_summary.effort_label {
        picker_trigger = picker_trigger.child(
            text(effort)
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }
    picker_trigger = picker_trigger.child(
        svg(icons::chevron_down())
            .flex_shrink_0()
            .size(px(12.5))
            .text_color(theme.fg_muted),
    );

    let mut rows = view()
        .child(picker_trigger)
        .child(inset_divider(false, theme))
        .child(view().px(px(13.0)).py(px(9.0)).child(info_row(
            locale.tr("Agent", "Agent", "Agent"),
            runtime_summary.agent_label,
            theme,
        )))
        .child(inset_divider(false, theme))
        .child(view().px(px(13.0)).py(px(9.0)).child(info_row(
            locale.tr("Provider", "模型供应商", "模型供應商"),
            runtime_summary.auth_source_label,
            theme,
        )))
        .child(inset_divider(false, theme))
        .child(view().px(px(13.0)).py(px(9.0)).child(info_row(
            locale.tr("Model", "模型", "模型"),
            runtime_summary.model_label,
            theme,
        )))
        .child(inset_divider(false, theme))
        .child(view().px(px(13.0)).py(px(9.0)).child(info_row(
            locale.tr("Options", "运行选项", "執行選項"),
            runtime_summary.options_summary,
            theme,
        )));

    if let Some((status_txt, status_bg, status_fg)) = runtime_status {
        rows = rows.child(inset_divider(false, theme)).child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Status", "状态", "狀態"))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(badge_pill(status_txt, status_bg, status_fg)),
        );
    }

    let mut col = view().w_full().gap(px(12.0)).child(inset_group(
        Some(locale.tr("Runtime Selection", "模型与运行时", "模型與執行時")),
        Some(locale.tr(
            "Click the model row above to switch Agent, Provider, or reasoning effort.",
            "点击上方模型行可切换 Agent、模型或思考深度。",
            "點擊上方模型行可切換 Agent、模型或思考深度。",
        )),
        rows,
        theme,
    ));

    if let Some(err) = snap
        .active_bot_runtime_state
        .as_ref()
        .and_then(|st| st.actionable_error.as_ref())
    {
        let mut msg = err.message.clone();
        if let Some(detail) = err.detail.as_deref()
            && !detail.trim().is_empty()
        {
            msg = format!("{msg} ({detail})");
        }
        col = col.child(
            view()
                .w_full()
                .px(px(11.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(with_alpha(theme.danger, 0.11))
                .child(text(msg).text_size(px(11.5)).text_color(theme.danger)),
        );
    }

    col
}

// ---------------------------------------------------------------------------
// Subpage 2: Identity & Behavior
// ---------------------------------------------------------------------------

fn render_identity_behavior_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let is_cloud = bot.backing_kind == BotBackingKind::CloudAssistant;

    let cur_name = sig.profile_name.get();
    let cur_desc = sig.profile_desc.get();
    let cur_custom = sig.profile_custom_silhouette.get();
    let cur_json_open = sig.profile_json_open.get();
    let cur_json_text = sig.profile_json_text.get();
    let cur_json_err = sig.profile_json_error.get();
    let cur_color = sig.profile_color.get();
    let cur_color_picker_open = sig.profile_color_picker_open.get();
    let cur_reply = sig.profile_reply.get();
    let cur_autonomy = sig.profile_autonomy.get();
    let cur_delegate = sig.profile_delegate.get();

    // Instant-apply helper for color, preset, reply style, autonomy & delegate switches
    let dispatch_instant = {
        let b_inst = bridge.clone();
        let bid_inst = bot.id.clone();
        let fallback_name = bot.name.clone();
        let fallback_bio = crate::controls::resolved_bot_description(bot, locale);
        move |tile_color: BotAvatarColor,
              custom_silhouette: Option<vibex_core::BotSilhouetteSpec>,
              reply_style: BotReplyStyle,
              autonomy_preset: BotAutonomyPreset,
              delegate_code_work: bool| {
            let trimmed_name = sig.profile_name.get_untracked().trim().to_string();
            let effective_name = if trimmed_name.is_empty() {
                fallback_name.clone()
            } else {
                trimmed_name
            };
            let raw_desc = sig.profile_desc.get_untracked().trim().to_string();
            let effective_desc = if raw_desc.is_empty() {
                fallback_bio.clone()
            } else {
                raw_desc
            };
            b_inst.send(BotSpaceCommand::UpdateBotProfile {
                bot_id: bid_inst.clone(),
                name: effective_name,
                description: effective_desc,
                custom_silhouette,
                tile_color,
                reply_style,
                autonomy_preset,
                delegate_code_work,
            });
        }
    };

    let mut color_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(7.0));
    for c in ALL_AVATAR_COLORS {
        let p = bot_palette(c, theme.dark);
        let is_sel = cur_color == c;
        let apply_col = dispatch_instant.clone();
        color_row = color_row.child(
            button()
                .on_press(move || {
                    sig.profile_color.set(c);
                    apply_col(
                        c,
                        sig.profile_custom_silhouette.get_untracked(),
                        sig.profile_reply.get_untracked(),
                        sig.profile_autonomy.get_untracked(),
                        sig.profile_delegate.get_untracked(),
                    );
                })
                .size(px(24.0))
                .rounded_full()
                .bg_linear_to_br()
                .gradient_from(p.grad_from)
                .gradient_to(p.grad_to)
                .border_2()
                .border_color(if is_sel {
                    theme.fg
                } else if c == BotAvatarColor::Monochrome {
                    with_alpha(theme.fg, 0.22)
                } else {
                    Hsla::transparent_black()
                })
                .cursor_pointer()
                .transition_all()
                .duration(130.0)
                .hover(|s| s.scale(1.10))
                .active(|s| s.scale(0.92)),
        );
    }
    color_row = color_row.child(rainbow_color_trigger(
        cur_color,
        cur_color_picker_open,
        theme,
        24.0,
        18.0,
        move || {
            let next = !sig.profile_color_picker_open.with_untracked(|v| *v);
            sig.profile_color_picker_open.set(next);
        },
    ));

    let mut color_section = view().w_full().gap(px(8.0)).child(color_row);
    if cur_color_picker_open {
        let apply_picked = dispatch_instant.clone();
        color_section = color_section.child(render_color_picker_panel(
            cur_color,
            sig.color_picker,
            locale,
            theme,
            move |picked| {
                sig.profile_color.set(picked);
                apply_picked(
                    picked,
                    sig.profile_custom_silhouette.get_untracked(),
                    sig.profile_reply.get_untracked(),
                    sig.profile_autonomy.get_untracked(),
                    sig.profile_delegate.get_untracked(),
                );
            },
            move || sig.profile_color_picker_open.set(false),
        ));
    }

    let selected_preset_id = cur_custom.as_ref().map(|c| c.id.clone());
    let apply_preset = dispatch_instant.clone();
    let preset_carousel = avatar_preset_carousel(
        selected_preset_id,
        cur_color,
        locale,
        theme,
        avatar_clock,
        sig.carousel,
        true,
        move |preset| {
            sig.profile_custom_silhouette.set(Some(preset.spec.clone()));
            sig.profile_color.set(preset.default_color);
            sig.profile_json_error.set(None);
            if sig.profile_json_open.with_untracked(|v| *v) {
                sig.profile_json_text.set(to_silhouette_json(&preset.spec));
            }
            apply_preset(
                preset.default_color,
                Some(preset.spec.clone()),
                sig.profile_reply.get_untracked(),
                sig.profile_autonomy.get_untracked(),
                sig.profile_delegate.get_untracked(),
            );
        },
    );

    let template_source = cur_custom.clone().unwrap_or_else(default_bot_silhouette);
    let template_json = to_silhouette_json(&template_source);
    let mut custom_silhouette_section = view().w_full().gap(px(6.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(locale.tr("Custom Silhouette", "自定义剪影", "自訂剪影"))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            )
            .child(pill_button(
                if cur_json_open {
                    locale.tr("Hide JSON", "收起", "收合")
                } else {
                    locale.tr("JSON", "自定义 JSON", "自訂 JSON")
                },
                None,
                theme.surface_card,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    let next_open = !sig.profile_json_open.get();
                    if next_open && sig.profile_json_text.get().trim().is_empty() {
                        sig.profile_json_text.set(template_json.clone());
                    }
                    sig.profile_json_open.set(next_open);
                },
            )),
    );

    if cur_json_open {
        let mut panel = view().w_full().gap(px(6.0)).child(styled_input(
            cur_json_text,
            "{ \"version\": 1, \"id\": \"custom-bot\" }",
            theme.fg,
            theme,
            true,
            move |raw| {
                sig.profile_json_text.set(raw.clone());
                if raw.trim().is_empty() {
                    sig.profile_json_error.set(None);
                    sig.profile_custom_silhouette.set(None);
                } else {
                    match parse_silhouette_json(&raw) {
                        Ok(valid) => {
                            sig.profile_custom_silhouette.set(Some(valid.spec));
                            sig.profile_json_error.set(None);
                        }
                        Err(errs) => {
                            sig.profile_json_error.set(errs.into_iter().next());
                        }
                    }
                }
            },
        ));
        if let Some(err) = cur_json_err {
            panel = panel.child(text(err).text_size(px(10.5)).text_color(theme.danger));
        } else if let Some(spec) = &cur_custom {
            panel = panel.child(
                text(format!(
                    "{}: {}",
                    locale.tr("Active", "已生效", "已生效"),
                    spec.name
                ))
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.success),
            );
        }
        custom_silhouette_section = custom_silhouette_section.child(panel);
    }

    let mut reply_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for rs in [
        BotReplyStyle::Concise,
        BotReplyStyle::WarmDetailed,
        BotReplyStyle::BulletPoints,
        BotReplyStyle::ChattyBurst,
    ] {
        let apply_rs = dispatch_instant.clone();
        reply_row = reply_row.child(choice_pill(
            reply_style_label(rs, locale),
            cur_reply == rs,
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                sig.profile_reply.set(rs);
                apply_rs(
                    sig.profile_color.get_untracked(),
                    sig.profile_custom_silhouette.get_untracked(),
                    rs,
                    sig.profile_autonomy.get_untracked(),
                    sig.profile_delegate.get_untracked(),
                );
            },
        ));
    }

    let mut autonomy_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for au in [
        BotAutonomyPreset::Cautious,
        BotAutonomyPreset::StandardEngineering,
        BotAutonomyPreset::HighAutonomy,
    ] {
        let apply_au = dispatch_instant.clone();
        autonomy_row = autonomy_row.child(choice_pill(
            autonomy_label(au, locale),
            cur_autonomy == au,
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                sig.profile_autonomy.set(au);
                apply_au(
                    sig.profile_color.get_untracked(),
                    sig.profile_custom_silhouette.get_untracked(),
                    sig.profile_reply.get_untracked(),
                    au,
                    sig.profile_delegate.get_untracked(),
                );
            },
        ));
    }

    let apply_delegate = dispatch_instant;
    let b_save = bridge;
    let bid_save = bot.id.clone();
    let save_name = cur_name.clone();
    let save_desc = cur_desc.clone();
    let save_custom = cur_custom;
    let resolved_bio = crate::controls::resolved_bot_description(bot, locale);
    let baseline_desc = if vibex_ui::bot_avatar::is_generic_bot_description(&bot.description) {
        ""
    } else {
        bot.description.trim()
    };
    let text_dirty =
        save_name.trim() != bot.name.trim() || save_desc.trim() != baseline_desc || cur_json_open;

    let profile_group = inset_group(
        Some(locale.tr("Profile", "基本资料", "基本資料")),
        None,
        view()
            .p(px(12.0))
            .gap(px(8.0))
            .child(styled_input(
                cur_name,
                locale.tr("Bot name", "Bot 名称", "Bot 名稱"),
                theme.fg,
                theme,
                false,
                move |v| sig.profile_name.set(v),
            ))
            .child(styled_input(
                cur_desc,
                &resolved_bio,
                theme.fg,
                theme,
                false,
                move |v| sig.profile_desc.set(v),
            )),
        theme,
    );

    let appearance_group = inset_group(
        Some(locale.tr("Appearance", "3D 形象与配色", "3D 形象與配色")),
        None,
        view()
            .p(px(12.0))
            .gap(px(10.0))
            .child(preset_carousel)
            .child(color_section)
            .child(custom_silhouette_section),
        theme,
    );

    let behavior_group = inset_group(
        Some(locale.tr("Behavior", "回复与自治", "回覆與自治")),
        None,
        view()
            .child(
                view()
                    .p(px(12.0))
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("Reply style", "回复风格", "回覆風格"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(reply_row),
            )
            .child(inset_divider(false, theme))
            .child(
                view()
                    .p(px(12.0))
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("Autonomy", "自治级别", "自治級別"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(autonomy_row),
            )
            .child(inset_divider(false, theme))
            .child(inset_toggle_row(
                None,
                locale.tr("Delegate code work", "委派代码任务", "委派程式碼任務"),
                None,
                None,
                cur_delegate,
                theme.primary,
                theme,
                None,
                move || {
                    let next = !cur_delegate;
                    sig.profile_delegate.set(next);
                    apply_delegate(
                        sig.profile_color.get_untracked(),
                        sig.profile_custom_silhouette.get_untracked(),
                        sig.profile_reply.get_untracked(),
                        sig.profile_autonomy.get_untracked(),
                        next,
                    );
                },
            )),
        theme,
    );

    let mut out = view()
        .w_full()
        .gap(px(14.0))
        .child(profile_group)
        .child(appearance_group);
    if !is_cloud {
        out = out.child(behavior_group);
    }
    if text_dirty {
        out = out.child(
            view()
                .w_full()
                .flex_row()
                .justify_end()
                .child(gradient_button(
                    locale.tr("Save", "保存修改", "儲存變更"),
                    Some(icons::check()),
                    theme.primary,
                    theme.primary_hover,
                    theme.primary_fg,
                    save_name.trim().is_empty(),
                    move || {
                        let next_desc = {
                            let trimmed = save_desc.trim();
                            if trimmed.is_empty() {
                                resolved_bio.clone()
                            } else {
                                trimmed.to_string()
                            }
                        };
                        b_save.send(BotSpaceCommand::UpdateBotProfile {
                            bot_id: bid_save.clone(),
                            name: save_name.trim().to_string(),
                            description: next_desc,
                            custom_silhouette: save_custom.clone(),
                            tile_color: cur_color,
                            reply_style: cur_reply,
                            autonomy_preset: cur_autonomy,
                            delegate_code_work: cur_delegate,
                        });
                        sig.profile_color_picker_open.set(false);
                    },
                )),
        );
    }
    out
}

// ---------------------------------------------------------------------------
// Subpage 3: Tag & Group
// ---------------------------------------------------------------------------

fn render_tag_group_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let current_tag = snap
        .bot_tags
        .get(&bot.id)
        .map(String::as_str)
        .unwrap_or("")
        .to_string();
    let current_group_id = snap.bot_group_assignments.get(&bot.id).map(String::as_str);

    let b_tag_submit = bridge.clone();
    let bid_tag_submit = bot.id.clone();
    let b_tag_save = bridge.clone();
    let bid_tag_save = bot.id.clone();
    let b_tag_clear = bridge.clone();
    let bid_tag_clear = bot.id.clone();
    let current_tag_border = current_tag.clone();
    let current_tag_actions = current_tag.clone();

    let tag_actions_slot = dynamic(move || {
        let tag_draft_val = sig.tag_draft.get();
        let tag_dirty = tag_draft_val.trim() != current_tag_actions.trim();
        let has_any_tag_text =
            !current_tag_actions.trim().is_empty() || !tag_draft_val.trim().is_empty();
        if !tag_dirty && !has_any_tag_text {
            return view().size(px(0.0)).into_element();
        }
        let mut row = view().flex_row().items_center().gap(px(5.0));
        if tag_dirty {
            let save_val = tag_draft_val.trim().to_string();
            let b_tag_save = b_tag_save.clone();
            let bid_tag_save = bid_tag_save.clone();
            row = row.child(icon_btn(
                icons::check(),
                28.0,
                13.0,
                theme.fg,
                theme.surface_hover,
                None,
                move || {
                    sig.tag_synced_value.set(save_val.clone());
                    sig.tag_draft.set(save_val.clone());
                    b_tag_save.send(BotSpaceCommand::SetBotTag {
                        bot_id: bid_tag_save.clone(),
                        tag: (!save_val.is_empty()).then_some(save_val.clone()),
                    });
                },
            ));
        }
        if has_any_tag_text {
            let b_tag_clear = b_tag_clear.clone();
            let bid_tag_clear = bid_tag_clear.clone();
            row = row.child(icon_btn(
                icons::x_mark(),
                28.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || {
                    sig.tag_synced_value.set(String::new());
                    sig.tag_draft.set(String::new());
                    b_tag_clear.send(BotSpaceCommand::SetBotTag {
                        bot_id: bid_tag_clear.clone(),
                        tag: None,
                    });
                },
            ));
        }
        row.into_element()
    });

    let tag_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(9.0))
                .bg(theme.input_bg)
                .border_1()
                .border_color(move || {
                    if sig.tag_draft.get().trim() != current_tag_border.trim() {
                        theme.border_strong
                    } else {
                        theme.border
                    }
                })
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(svg(icons::tag()).size(px(12.0)).text_color(theme.fg_muted))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(move || sig.tag_draft.get())
                        .placeholder(locale.tr(
                            "Short tag (e.g. Research, Coding)",
                            "简短标签（如：调研、代码）",
                            "簡短標籤（如：調研、程式）",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .placeholder_color(theme.fg_muted)
                        .selection_color(with_alpha(theme.fg, 0.16))
                        .on_change(move |v: &str| sig.tag_draft.set(v.to_string()))
                        .on_submit(move |v: &str| {
                            let trimmed = v.trim().to_string();
                            sig.tag_synced_value.set(trimmed.clone());
                            sig.tag_draft.set(trimmed.clone());
                            b_tag_submit.send(BotSpaceCommand::SetBotTag {
                                bot_id: bid_tag_submit.clone(),
                                tag: (!trimmed.is_empty()).then_some(trimmed),
                            });
                        }),
                ),
        )
        .child(tag_actions_slot);

    let mut group_pills = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    {
        let b_ungroup = bridge.clone();
        let bid_ungroup = bot.id.clone();
        group_pills = group_pills.child(choice_pill(
            locale.tr("Ungrouped", "未分组", "未分組"),
            current_group_id.is_none(),
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_ungroup.send(BotSpaceCommand::AssignBotGroup {
                    bot_id: bid_ungroup.clone(),
                    group_id: None,
                });
            },
        ));
    }
    for group in &snap.custom_groups {
        let selected = current_group_id == Some(group.id.as_str());
        let b_assign = bridge.clone();
        let bid_assign = bot.id.clone();
        let gid = group.id.clone();
        group_pills = group_pills.child(choice_pill(
            &group.name,
            selected,
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_assign.send(BotSpaceCommand::AssignBotGroup {
                    bot_id: bid_assign.clone(),
                    group_id: Some(gid.clone()),
                });
            },
        ));
    }

    let new_grp_open = sig.new_group_open.get();
    let mut group_body = view().p(px(12.0)).gap(px(8.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(locale.tr("Sidebar group", "侧边栏分组", "側邊欄分組"))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            )
            .child(pill_button(
                if new_grp_open {
                    locale.tr("Cancel", "取消", "取消")
                } else {
                    locale.tr("New group", "新建分组", "新建分組")
                },
                if new_grp_open {
                    None
                } else {
                    Some(icons::folder_plus())
                },
                theme.surface_card,
                theme.surface_hover,
                if new_grp_open {
                    theme.fg_muted
                } else {
                    theme.fg_secondary
                },
                None,
                move || {
                    let next = !sig.new_group_open.get();
                    sig.new_group_open.set(next);
                    if !next {
                        sig.new_group_draft.set(String::new());
                    }
                },
            )),
    );
    group_body = group_body.child(group_pills);

    if new_grp_open {
        let b_create_sub = bridge.clone();
        let b_create_btn = bridge;
        let create_btn_slot = dynamic(move || {
            let can_create_grp = !sig.new_group_draft.get().trim().is_empty();
            let b_create_btn = b_create_btn.clone();
            icon_btn(
                icons::check(),
                26.0,
                12.5,
                if can_create_grp {
                    theme.fg
                } else {
                    theme.fg_muted
                },
                theme.surface_hover,
                None,
                move || {
                    let trimmed = sig.new_group_draft.get_untracked().trim().to_string();
                    if !trimmed.is_empty() {
                        b_create_btn.send(BotSpaceCommand::CreateBotGroup { name: trimmed });
                        sig.new_group_draft.set(String::new());
                        sig.new_group_open.set(false);
                    }
                },
            )
            .into_element()
        });
        group_body = group_body.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border_strong)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .flex_1()
                                .min_w(px(0.0))
                                .value(move || sig.new_group_draft.get())
                                .placeholder(locale.tr(
                                    "Group name (e.g. Productivity)",
                                    "分组名称（如：生产力）",
                                    "分組名稱（如：生產力）",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .placeholder_color(theme.fg_muted)
                                .on_change(move |v: &str| sig.new_group_draft.set(v.to_string()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_string();
                                    if !trimmed.is_empty() {
                                        b_create_sub.send(BotSpaceCommand::CreateBotGroup {
                                            name: trimmed,
                                        });
                                        sig.new_group_draft.set(String::new());
                                        sig.new_group_open.set(false);
                                    }
                                }),
                        ),
                )
                .child(create_btn_slot),
        );
    }

    let is_cloud = bot.backing_kind == BotBackingKind::CloudAssistant;
    let mut out = view().w_full().gap(px(14.0)).child(inset_group(
        Some(locale.tr("Sidebar Tag", "侧边栏标签", "側邊欄標籤")),
        None,
        view().p(px(12.0)).child(tag_row),
        theme,
    ));
    if !is_cloud {
        out = out.child(inset_group(
            Some(locale.tr("Group Assignment", "所属分组", "所屬分組")),
            None,
            group_body,
            theme,
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Subpage 4: Automation (Look Around + Routines)
// ---------------------------------------------------------------------------

fn render_automation_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let look_enabled = bot.look_around.enabled;
    let b_look = bridge.clone();
    let bid_look = bot.id.clone();
    let form_open = sig.routine_form_open.get();

    let look_group = inset_group(
        Some(locale.tr("Look Around", "主动巡检", "主動巡檢")),
        Some(locale.tr(
            "Periodically checks workspace activity and highlights what matters.",
            "定期巡视工作区动态并主动汇报重点。",
            "定期巡視工作區動態並主動回報重點。",
        )),
        view().child(inset_toggle_row(
            Some(icons::eye()),
            locale.tr("Enable Look Around", "开启主动巡检", "開啟主動巡檢"),
            None,
            None,
            look_enabled,
            theme.primary,
            theme,
            None,
            move || {
                b_look.send(BotSpaceCommand::SetLookAround {
                    bot_id: bid_look.clone(),
                    enabled: !look_enabled,
                });
            },
        )),
        theme,
    );

    let mut routines_rows = view().child(
        view()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(locale.tr("Scheduled Routines", "定时例行任务", "定時例行任務"))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(pill_button(
                if form_open {
                    locale.tr("Cancel", "取消", "取消")
                } else {
                    locale.tr("Add", "添加", "新增")
                },
                if form_open { None } else { Some(icons::plus()) },
                theme.surface_card,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || sig.routine_form_open.set(!sig.routine_form_open.get()),
            )),
    );

    if form_open {
        let cur_title = sig.routine_title.get();
        let cur_prompt = sig.routine_prompt.get();
        let cur_preset = sig.routine_preset.get();
        let can_add = !cur_title.trim().is_empty() && !cur_prompt.trim().is_empty();

        let mut presets_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for p in BotRoutinePreset::ALL {
            presets_row = presets_row.child(choice_pill(
                p.label(locale),
                cur_preset == p,
                theme.fg,
                theme.surface_active,
                theme,
                move || sig.routine_preset.set(p),
            ));
        }

        let b_create = bridge.clone();
        let bid_create = bot.id.clone();
        let t_sub = cur_title.clone();
        let p_sub = cur_prompt.clone();

        routines_rows = routines_rows.child(inset_divider(false, theme)).child(
            view()
                .w_full()
                .p(px(12.0))
                .gap(px(8.0))
                .child(styled_input(
                    cur_title,
                    locale.tr(
                        "Routine name (e.g. Morning briefing)",
                        "任务名称（如：每日早报）",
                        "任務名稱（如：每日早報）",
                    ),
                    theme.fg,
                    theme,
                    false,
                    move |v| sig.routine_title.set(v),
                ))
                .child(styled_input(
                    cur_prompt,
                    locale.tr(
                        "What should this Bot do on each run?",
                        "每次运行时让 Bot 做什么？",
                        "每次執行時讓 Bot 做什麼？",
                    ),
                    theme.fg,
                    theme,
                    true,
                    move |v| sig.routine_prompt.set(v),
                ))
                .child(presets_row)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_end()
                        .child(gradient_button(
                            locale.tr("Create routine", "创建例行任务", "建立例行任務"),
                            None,
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            !can_add,
                            move || {
                                b_create.send(BotSpaceCommand::CreateRoutine {
                                    bot_id: bid_create.clone(),
                                    title: t_sub.trim().to_string(),
                                    prompt: p_sub.trim().to_string(),
                                    preset: cur_preset,
                                });
                                sig.routine_title.set(String::new());
                                sig.routine_prompt.set(String::new());
                                sig.routine_form_open.set(false);
                            },
                        )),
                ),
        );
    }

    if snap.direct_routines.is_empty() && !form_open {
        routines_rows = routines_rows.child(inset_divider(false, theme)).child(
            view().px(px(12.0)).py(px(10.0)).child(
                text(locale.tr(
                    "No scheduled routines yet — add one here or ask in chat.",
                    "暂无定时任务，点右上角添加，或直接在对话里让 Bot 安排。",
                    "尚無定時任務，點右上角新增，或直接在對話裡讓 Bot 安排。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for r in &snap.direct_routines {
            let is_active = r.status == ScheduledTaskStatus::Active;
            let b_tog = bridge.clone();
            let b_del = bridge.clone();
            let bid_t = bot.id.clone();
            let bid_d = bot.id.clone();
            let tid_t = r.id.clone();
            let tid_d = r.id.clone();

            routines_rows = routines_rows.child(inset_divider(false, theme)).child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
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
                                text(r.title.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(format_schedule_label(&r.schedule, locale))
                                    .text_size(px(11.0))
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
                            .child(toggle_switch(is_active, theme.primary, theme, move || {
                                b_tog.send(BotSpaceCommand::SetRoutinePaused {
                                    bot_id: bid_t.clone(),
                                    task_id: tid_t.clone(),
                                    paused: is_active,
                                })
                            }))
                            .child(icon_btn(
                                icons::trash(),
                                24.0,
                                13.0,
                                theme.fg_muted,
                                with_alpha(theme.danger, 0.14),
                                None,
                                move || {
                                    b_del.send(BotSpaceCommand::DeleteRoutine {
                                        bot_id: bid_d.clone(),
                                        task_id: tid_d.clone(),
                                    })
                                },
                            )),
                    ),
            );
        }
    }

    view()
        .w_full()
        .gap(px(14.0))
        .child(look_group)
        .child(inset_group(
            Some(locale.tr("Routines", "例行任务", "例行任務")),
            None,
            routines_rows,
            theme,
        ))
}

// ---------------------------------------------------------------------------
// Subpage 5: Memory Maintenance (DREAM, Tidy, SOUL/MEMORY quick links, Journal)
// ---------------------------------------------------------------------------

fn render_memory_maintenance_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let mem = snap.direct_memory.as_ref();
    let lines = mem.map(|m| m.global_lines).unwrap_or(0);
    let max_lines = mem.map(|m| m.global_max_lines.max(1)).unwrap_or(200);
    let bytes = mem.map(|m| m.global_bytes).unwrap_or(0);
    let has_drift = mem.is_some_and(|m| m.soul_drift.is_some());

    let b_mem = bridge.clone();
    let bid_mem = bot.id.clone();
    let b_soul = bridge.clone();
    let bid_soul = bot.id.clone();
    let b_tidy = bridge.clone();
    let bid_tidy = bot.id.clone();
    let b_dry = bridge.clone();
    let bid_dry = bot.id.clone();
    let b_apply = bridge.clone();
    let bid_apply = bot.id.clone();

    let docs_rows = view()
        .child(inset_nav_row(
            Some(icons::book_open()),
            locale.tr("Long-term Memory", "长期记忆", "長期記憶"),
            Some("MEMORY.md"),
            Some(format!(
                "{lines}/{max_lines} · {}",
                format_bytes(bytes as u64)
            )),
            None,
            theme,
            move || b_mem.send(BotSpaceCommand::OpenGlobalMemory(bid_mem.clone())),
        ))
        .child(inset_divider(true, theme))
        .child(inset_nav_row(
            Some(icons::sparkles()),
            locale.tr("Personality & Principles", "性格与原则", "性格與原則"),
            Some("SOUL.md"),
            has_drift.then(|| locale.tr("Drifted", "有差异", "有差異").to_string()),
            has_drift.then_some(theme.warning),
            theme,
            move || b_soul.send(BotSpaceCommand::OpenSoulDoc(bid_soul.clone())),
        ))
        .child(inset_divider(true, theme))
        .child(inset_action_row(
            icons::sparkles(),
            locale.tr("Tidy memory now", "立即整理记忆", "立即整理記憶"),
            theme.fg,
            theme,
            move || b_tidy.send(BotSpaceCommand::RunTidyUp(bid_tidy.clone())),
        ));

    let mut dream_body = view()
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Review past conversations and extract reusable preferences into long-term memory.",
                "回顾过往人工对话，自动提炼值得长期记住的偏好与经验。",
                "回顧過往人工對話，自動提煉值得長期記住的偏好與經驗。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(pill_button(
                    locale.tr("Preview", "预览候选", "預覽候選"),
                    Some(icons::sparkles()),
                    theme.surface_card,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || {
                        b_dry.send(BotSpaceCommand::RunDream {
                            bot_id: bid_dry.clone(),
                            dry_run: true,
                        })
                    },
                ))
                .child(pill_button(
                    locale.tr("Consolidate", "提炼并写入", "提煉並寫入"),
                    None,
                    pal.soft_tint,
                    with_alpha(pal.accent, 0.22),
                    pal.accent,
                    None,
                    move || {
                        b_apply.send(BotSpaceCommand::RunDream {
                            bot_id: bid_apply.clone(),
                            dry_run: false,
                        })
                    },
                )),
        );

    if let Some(report) = &snap.direct_dream_report {
        let report_line = locale.tr_fmt(
            "Scanned {s} sessions · {c} candidates · {a} applied",
            "已扫描 {s} 个会话 · {c} 条候选 · 已写入 {a} 条",
            "已掃描 {s} 個會話 · {c} 條候選 · 已寫入 {a} 條",
            &[
                ("s", report.scanned_session_count.to_string()),
                ("c", report.candidates.len().to_string()),
                ("a", report.applied_count.to_string()),
            ],
        );
        dream_body = dream_body.child(
            text(report_line)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        );
    }

    let b_forget = bridge.clone();
    let bid_forget = bot.id.clone();

    let forget_group = inset_group(
        Some(locale.tr("Forget Keyword", "按关键词遗忘", "按關鍵詞遺忘")),
        None,
        view()
            .p(px(12.0))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .value(move || sig.forget_query.get())
                            .placeholder(locale.tr(
                                "Enter keyword to forget",
                                "输入想让 Bot 忘掉的关键词",
                                "輸入想讓 Bot 忘掉的關鍵詞",
                            ))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| sig.forget_query.set(v.to_string())),
                    ),
            )
            .child(pill_button(
                locale.tr("Forget", "遗忘", "遺忘"),
                Some(icons::trash()),
                with_alpha(theme.danger, 0.09),
                with_alpha(theme.danger, 0.16),
                theme.danger,
                None,
                move || {
                    let q = sig.forget_query.get_untracked().trim().to_string();
                    if !q.is_empty() {
                        b_forget.send(BotSpaceCommand::ForgetMemory {
                            bot_id: bid_forget.clone(),
                            scope: BotMemoryScope::Global,
                            topic: None,
                            query: q,
                        });
                        sig.forget_query.set(String::new());
                    }
                },
            )),
        theme,
    );

    let mut col = view()
        .w_full()
        .gap(px(14.0))
        .child(inset_group(
            Some(locale.tr("Core Memory", "核心记忆", "核心記憶")),
            None,
            docs_rows,
            theme,
        ))
        .child(inset_group(
            Some(locale.tr("Memory Consolidation", "历史记忆整理", "歷史記憶整理")),
            None,
            dream_body,
            theme,
        ))
        .child(forget_group);

    if let Some(m) = mem {
        let undoable: Vec<_> = m
            .recent_journal
            .iter()
            .rev()
            .filter(|entry| !entry.undone)
            .take(8)
            .cloned()
            .collect();
        if !undoable.is_empty() {
            let journal_expanded = sig.journal_expanded.get();
            let total_count = undoable.len();
            let visible_limit = if journal_expanded { total_count } else { 3 };
            let mut j_rows = view();
            for (idx, entry) in undoable.into_iter().take(visible_limit).enumerate() {
                if idx > 0 {
                    j_rows = j_rows.child(inset_divider(false, theme));
                }
                let b_undo = bridge.clone();
                let bid_undo = bot.id.clone();
                let jid_undo = entry.id.clone();
                let raw_summary = if entry.summary.trim().is_empty() {
                    entry.target_file.clone()
                } else {
                    entry.summary.clone()
                };
                let title_text = clean_journal_summary(&raw_summary);
                let (action_label, action_bg, action_fg) =
                    humanize_memory_journal_action(&entry.action, locale, theme);
                j_rows = j_rows.child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(3.0))
                                .child(view().flex_row().items_center().child(badge_pill(
                                    action_label,
                                    action_bg,
                                    action_fg,
                                )))
                                .child(
                                    text(title_text)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_secondary)
                                        .truncate(),
                                ),
                        )
                        .child(pill_button(
                            locale.tr("Undo", "撤销", "復原"),
                            Some(icons::undo_ccw()),
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                b_undo.send(BotSpaceCommand::UndoMemory {
                                    bot_id: bid_undo.clone(),
                                    journal_id: jid_undo.clone(),
                                })
                            },
                        )),
                );
            }
            if total_count > 3 {
                let toggle_label = if journal_expanded {
                    locale.tr("Show less", "收起", "收合").to_string()
                } else {
                    locale.tr_fmt(
                        "Show all ({count})",
                        "展开全部（{count}）",
                        "展開全部（{count}）",
                        &[("count", total_count.to_string())],
                    )
                };
                j_rows = j_rows
                    .child(inset_divider(false, theme))
                    .child(view().p(px(6.0)).child(expand_list_toggle_btn(
                        toggle_label,
                        theme,
                        move || sig.journal_expanded.set(!sig.journal_expanded.get()),
                    )));
            }
            col = col.child(inset_group(
                Some(locale.tr("Recent Memory Changes", "最近记忆变更", "最近記憶變更")),
                None,
                j_rows,
                theme,
            ));
        }
    }

    col
}

// ---------------------------------------------------------------------------
// Subpage 6: Bot SayGo & Host Readiness
// ---------------------------------------------------------------------------

const DEFAULT_COMPOSED_BRAIN_MODEL: &str = "default";

pub(crate) fn is_loopback_endpoint(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("ws://"))
        .or_else(|| trimmed.strip_prefix("wss://"))
        .unwrap_or(&trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if let Some(rest) = authority.strip_prefix('[') {
        let host = rest.split(']').next().unwrap_or_default();
        return host == "::1";
    }
    let host = authority.split(':').next().unwrap_or_default();
    matches!(host, "127.0.0.1" | "localhost")
}

pub(crate) fn live_backend_privacy_hint(
    backend: Option<&BotLiveBackendSelection>,
    locale: BotSpaceLocale,
) -> &'static str {
    match backend {
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => locale.tr(
            "Reuses this Bot's default Agent and Provider · zero extra setup",
            "直接复用当前 Bot 默认 Agent 与供应商 · 无需额外配置模型",
            "直接複用目前 Bot 預設 Agent 與供應商 · 無需額外設定模型",
        ),
        Some(BotLiveBackendSelection::NativeRealtime {
            endpoint_url: Some(url),
            ..
        }) if is_loopback_endpoint(url) => locale.tr(
            "Loopback only · audio stays on this machine",
            "仅本机环回地址 · 音频不出本机",
            "僅本機環回位址 · 音訊不出本機",
        ),
        Some(BotLiveBackendSelection::NativeRealtime { .. }) => locale.tr(
            "Direct full-duplex WebSocket · lowest latency",
            "直连全双工 WebSocket · 最低端到端延迟",
            "直連全雙工 WebSocket · 最低端到端延遲",
        ),
        Some(BotLiveBackendSelection::Composed {
            stt: BotLiveSttConfig::LocalLoopback { base_url, .. },
            ..
        }) if is_loopback_endpoint(base_url) => locale.tr(
            "Local loopback STT · routes visual turns via Vibex",
            "本机环回语音识别 · 视觉推理复用 Vibex 模型路由",
            "本機環回語音辨識 · 視覺推理複用 Vibex 模型路由",
        ),
        Some(BotLiveBackendSelection::Composed { .. }) => locale.tr(
            "Composed pipeline · works with any vision model",
            "通用组合管线 · 兼容任意视觉模型",
            "通用組合管線 · 相容任意視覺模型",
        ),
    }
}

fn bot_default_engine_summary(bot: &vibex_core::BotRecord, locale: BotSpaceLocale) -> String {
    match bot.default_runtime.as_ref() {
        Some(sel) => {
            let agent = sel.agent_id.as_str();
            match sel.model_id().map(str::trim).filter(|m| !m.is_empty()) {
                Some(model) => format!("{agent} · {model}"),
                None => agent.to_string(),
            }
        }
        None => locale
            .tr("Workspace default", "工作区默认 Agent", "工作區預設 Agent")
            .to_string(),
    }
}

fn global_speech_status_label(stt: &BotLiveSttConfig, locale: BotSpaceLocale) -> String {
    match stt {
        BotLiveSttConfig::Off => locale
            .tr("Off (text only)", "已关闭（仅文字）", "已關閉（僅文字）")
            .to_string(),
        BotLiveSttConfig::Builtin { model_id, .. } => format!(
            "{} · {}",
            locale.tr("Built-in offline", "内置离线", "內建離線"),
            model_id
        ),
        BotLiveSttConfig::LocalLoopback { .. } => locale
            .tr("Local Whisper", "本机 Whisper", "本機 Whisper")
            .to_string(),
        BotLiveSttConfig::Provider { model, .. } => format!(
            "{} · {}",
            locale.tr("Provider STT", "服务商 STT", "服務商 STT"),
            model
        ),
    }
}

pub(crate) fn capability_status_label(
    support: BotLiveCapabilitySupport,
    locale: BotSpaceLocale,
) -> &'static str {
    match support {
        BotLiveCapabilitySupport::Full => locale.tr("Ready", "就绪", "就緒"),
        BotLiveCapabilitySupport::Degraded => locale.tr("Degraded", "降级", "降級"),
        BotLiveCapabilitySupport::Unavailable => locale.tr("Unavailable", "不可用", "不可用"),
    }
}

fn capability_status_colors(
    support: BotLiveCapabilitySupport,
    theme: SpaceTheme,
) -> (Hsla, Hsla, Hsla) {
    match support {
        BotLiveCapabilitySupport::Full => (
            theme.success,
            with_alpha(theme.success, 0.13),
            theme.success,
        ),
        BotLiveCapabilitySupport::Degraded => (
            theme.warning,
            with_alpha(theme.warning, 0.14),
            theme.warning,
        ),
        BotLiveCapabilitySupport::Unavailable => {
            (theme.danger, with_alpha(theme.danger, 0.13), theme.danger)
        }
    }
}

pub(crate) fn display_server_label(
    platform: ComputerPlatform,
    locale: BotSpaceLocale,
) -> &'static str {
    match platform {
        ComputerPlatform::Macos => "macOS",
        ComputerPlatform::Windows => "Windows",
        ComputerPlatform::LinuxX11 => "Linux X11",
        ComputerPlatform::LinuxWayland => "Linux Wayland",
        ComputerPlatform::Unknown => locale.tr("Unknown", "未知", "未知"),
    }
}

fn live_backend_fingerprint(backend: Option<&BotLiveBackendSelection>) -> String {
    serde_json::to_string(&backend).unwrap_or_default()
}

fn default_native_backend(protocol: &str) -> BotLiveBackendSelection {
    let model = default_native_realtime_model(protocol);
    BotLiveBackendSelection::NativeRealtime {
        protocol: protocol.to_string(),
        provider_profile_id: None,
        endpoint_url: None,
        model: model.to_string(),
    }
}

fn default_composed_backend(bot: &vibex_core::BotRecord) -> BotLiveBackendSelection {
    let model = bot
        .default_runtime
        .as_ref()
        .and_then(|sel| sel.model_id())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(DEFAULT_COMPOSED_BRAIN_MODEL)
        .to_string();
    BotLiveBackendSelection::Composed {
        brain_source: BotLiveBrainSource::Gateway { model },
        stt: BotLiveSttConfig::Off,
        tts: BotLiveTtsConfig::Off,
    }
}

fn sync_live_copilot_drafts(
    bot: &vibex_core::BotRecord,
    cfg: &BotLiveCoPilotConfig,
    sig: BotInspectorSignals,
) {
    let fp = live_backend_fingerprint(cfg.backend.as_ref());
    let bot_changed = sig.live_synced_bot.get().as_ref() != Some(&bot.id);
    let backend_changed = sig.live_synced_backend_key.get() != fp;
    if !bot_changed && !backend_changed {
        return;
    }
    sig.live_synced_bot.set(Some(bot.id.clone()));
    sig.live_synced_backend_key.set(fp);
    match cfg.backend.as_ref() {
        Some(BotLiveBackendSelection::NativeRealtime {
            endpoint_url,
            model,
            ..
        }) => {
            sig.live_endpoint_draft
                .set(endpoint_url.clone().unwrap_or_default());
            sig.live_model_draft.set(model.clone());
        }
        Some(BotLiveBackendSelection::Composed { brain_source, .. }) => {
            let model = match brain_source {
                BotLiveBrainSource::Gateway { model }
                | BotLiveBrainSource::Provider { model, .. } => model.clone(),
            };
            sig.live_model_draft.set(model);
        }
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => {
            let fallback_model = bot
                .default_runtime
                .as_ref()
                .and_then(|sel| sel.model_id())
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(DEFAULT_COMPOSED_BRAIN_MODEL);
            sig.live_endpoint_draft.set(String::new());
            sig.live_model_draft.set(fallback_model.to_string());
        }
    }
}

fn live_field_label(label: &str, theme: SpaceTheme) -> impl IntoElement {
    text(label.to_string())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_secondary)
}

fn live_key_chip(label: impl Into<String>, theme: SpaceTheme) -> impl IntoElement {
    view()
        .px(px(6.5))
        .py(px(2.5))
        .rounded(px(6.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

fn readiness_row(
    label: &str,
    detail: Option<String>,
    support: BotLiveCapabilitySupport,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
) -> impl IntoElement {
    let (dot_color, badge_bg, badge_fg) = capability_status_colors(support, theme);
    let status_text = capability_status_label(support, locale);

    let mut left = view().flex_1().min_w(px(0.0)).gap(px(1.0)).child(
        text(label.to_string())
            .text_size(px(12.0))
            .text_color(theme.fg)
            .truncate(),
    );
    if let Some(sub) = detail.filter(|s| !s.trim().is_empty()) {
        left = left.child(
            text(sub)
                .text_size(px(10.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    view()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(left)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(7.0))
                .py(px(2.0))
                .rounded_full()
                .bg(badge_bg)
                .child(view().size(px(6.0)).rounded_full().bg(dot_color))
                .child(
                    text(status_text)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(badge_fg),
                ),
        )
}

fn render_saygo_host_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let cfg = snap
        .bot_live_configs
        .get(&bot.id)
        .cloned()
        .unwrap_or_else(|| BotLiveCoPilotConfig::default_for_autonomy(bot.autonomy_preset));

    sync_live_copilot_drafts(bot, &cfg, sig);

    let is_live = snap
        .active_live_copilot
        .as_ref()
        .is_some_and(|live| live.bot_id == bot.id && live.phase != BotLiveCoPilotPhase::Stopped);
    let is_custom_backend = matches!(
        cfg.backend,
        Some(
            BotLiveBackendSelection::NativeRealtime { .. }
                | BotLiveBackendSelection::Composed { .. }
        )
    );

    let engine_summary = match cfg.backend.as_ref() {
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => format!(
            "{}: {}",
            locale.tr("Engine", "跟随 Bot 默认", "跟隨 Bot 預設"),
            bot_default_engine_summary(bot, locale),
        ),
        Some(BotLiveBackendSelection::NativeRealtime { model, .. }) => format!(
            "{}: {model}",
            locale.tr("Native realtime", "原生全双工", "原生全雙工"),
        ),
        Some(BotLiveBackendSelection::Composed { brain_source, .. }) => {
            let mdl = match brain_source {
                BotLiveBrainSource::Gateway { model }
                | BotLiveBrainSource::Provider { model, .. } => model.as_str(),
            };
            format!(
                "{}: {mdl}",
                locale.tr("Composed", "通用模型组合", "通用模型組合"),
            )
        }
    };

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
    let mut mode_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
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

    let speech_label = global_speech_status_label(&snap.global_speech_stt, locale);
    let b_speech = bridge.clone();
    let scopes = [
        (
            BotLiveCaptureScope::ActiveWindow,
            locale.tr("Active window", "当前窗口", "目前視窗"),
        ),
        (
            BotLiveCaptureScope::Display,
            locale.tr("Full display", "整个屏幕", "整個螢幕"),
        ),
        (
            BotLiveCaptureScope::VirtualDesktop,
            locale.tr("Virtual desktop", "隔离虚拟桌面", "隔離虛擬桌面"),
        ),
    ];
    let mut scope_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for (scope_val, scope_label) in scopes {
        let b_s = bridge.clone();
        let bid_s = bot.id.clone();
        let cfg_s = cfg.clone();
        scope_row = scope_row.child(choice_pill(
            scope_label,
            cfg.default_capture_scope == scope_val,
            pal.accent,
            pal.soft_tint,
            theme,
            move || {
                let mut next = cfg_s.clone();
                next.default_capture_scope = scope_val;
                b_s.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_s.clone(),
                    config: next,
                });
            },
        ));
    }

    let b_ptr = bridge.clone();
    let bid_ptr = bot.id.clone();
    let cfg_ptr = cfg.clone();

    let timeouts: &[(u32, &str)] = &[
        (60, "1 min"),
        (180, "3 min"),
        (300, "5 min"),
        (900, "15 min"),
    ];
    let mut timeout_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for &(secs, label_en) in timeouts {
        let label = match secs {
            60 => locale.tr(label_en, "1 分钟", "1 分鐘"),
            180 => locale.tr(label_en, "3 分钟", "3 分鐘"),
            300 => locale.tr(label_en, "5 分钟", "5 分鐘"),
            _ => locale.tr(label_en, "15 分钟", "15 分鐘"),
        };
        let b_t = bridge.clone();
        let bid_t = bot.id.clone();
        let cfg_t = cfg.clone();
        timeout_row = timeout_row.child(choice_pill(
            label,
            cfg.clamped_idle_timeout_secs() == secs,
            pal.accent,
            pal.soft_tint,
            theme,
            move || {
                let mut next = cfg_t.clone();
                next.idle_timeout_secs = secs;
                b_t.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_t.clone(),
                    config: next,
                });
            },
        ));
    }

    let shortcuts_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(live_key_chip(
            format!(
                "{} {}",
                locale.tr("Toggle", "启停", "啟停"),
                cfg.hotkey_toggle
            ),
            theme,
        ))
        .child(live_key_chip(
            format!("{} {}", locale.tr("Mute", "静音", "靜音"), cfg.hotkey_mute),
            theme,
        ))
        .child(live_key_chip(
            format!(
                "{} {}+Drag",
                locale.tr("Circle", "圈选", "圈選"),
                cfg.hotkey_circle_modifier
            ),
            theme,
        ))
        .child(live_key_chip(
            locale.tr("Hard stop Esc×2", "急停 Esc×2", "急停 Esc×2"),
            theme,
        ));

    // Backend override controls
    let is_bot_default = !is_custom_backend;
    let is_native = matches!(
        cfg.backend,
        Some(BotLiveBackendSelection::NativeRealtime { .. })
    );
    let is_composed = matches!(cfg.backend, Some(BotLiveBackendSelection::Composed { .. }));

    let b_tier_default = bridge.clone();
    let bid_tier_default = bot.id.clone();
    let cfg_tier_default = cfg.clone();
    let b_tier_native = bridge.clone();
    let bid_tier_native = bot.id.clone();
    let cfg_tier_native = cfg.clone();
    let b_tier_composed = bridge.clone();
    let bid_tier_composed = bot.id.clone();
    let cfg_tier_composed = cfg.clone();
    let bot_for_composed = bot.clone();

    let mut backend_body = view()
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(choice_pill(
                    locale.tr("Bot default", "跟随 Bot 默认", "跟隨 Bot 預設"),
                    is_bot_default,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        if !is_bot_default {
                            let mut next = cfg_tier_default.clone();
                            next.backend = None;
                            next.speak_replies = false;
                            b_tier_default.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_tier_default.clone(),
                                config: next,
                            });
                        }
                    },
                ))
                .child(choice_pill(
                    locale.tr("Native full-duplex", "原生全双工", "原生全雙工"),
                    is_native,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_tier_native.clone();
                        if !matches!(
                            next.backend,
                            Some(BotLiveBackendSelection::NativeRealtime { .. })
                        ) {
                            next.backend = Some(default_native_backend("openai_realtime_compat"));
                            b_tier_native.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_tier_native.clone(),
                                config: next,
                            });
                        }
                    },
                ))
                .child(choice_pill(
                    locale.tr("Composed", "通用模型组合", "通用模型組合"),
                    is_composed,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_tier_composed.clone();
                        if !matches!(next.backend, Some(BotLiveBackendSelection::Composed { .. })) {
                            next.backend = Some(default_composed_backend(&bot_for_composed));
                            b_tier_composed.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_tier_composed.clone(),
                                config: next,
                            });
                        }
                    },
                )),
        )
        .child(
            text(live_backend_privacy_hint(cfg.backend.as_ref(), locale))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );

    match cfg.backend.clone() {
        Some(BotLiveBackendSelection::NativeRealtime {
            protocol,
            provider_profile_id,
            endpoint_url,
            model,
        }) => {
            let protocols = [
                (
                    "openai_realtime_compat",
                    locale.tr("OpenAI compat", "OpenAI 兼容", "OpenAI 相容"),
                ),
                ("gemini_live", "Gemini Live"),
                ("qwen_omni_dashscope", "Qwen-Omni"),
            ];
            let mut proto_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
            for (proto_id, proto_label) in protocols {
                let selected = protocol == proto_id;
                let b_proto = bridge.clone();
                let bid_proto = bot.id.clone();
                let cfg_proto = cfg.clone();
                let cur_profile = provider_profile_id.clone();
                let cur_url = endpoint_url.clone();
                proto_row = proto_row.child(choice_pill(
                    proto_label,
                    selected,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_proto.clone();
                        let default_model = default_native_realtime_model(proto_id);
                        next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                            protocol: proto_id.to_string(),
                            provider_profile_id: cur_profile.clone(),
                            endpoint_url: cur_url.clone(),
                            model: default_model.to_string(),
                        });
                        b_proto.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_proto.clone(),
                            config: next,
                        });
                    },
                ));
            }
            backend_body = backend_body.child(proto_row);

            if !snap.live_provider_profiles.is_empty() {
                let mut profile_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
                let b_custom = bridge.clone();
                let bid_custom = bot.id.clone();
                let cfg_custom = cfg.clone();
                let proto_custom = protocol.clone();
                let url_custom = endpoint_url.clone();
                let model_custom = model.clone();
                profile_row = profile_row.child(choice_pill(
                    locale.tr("Custom URL", "自定义端点", "自訂端點"),
                    provider_profile_id.is_none(),
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_custom.clone();
                        next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                            protocol: proto_custom.clone(),
                            provider_profile_id: None,
                            endpoint_url: url_custom.clone(),
                            model: model_custom.clone(),
                        });
                        b_custom.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_custom.clone(),
                            config: next,
                        });
                    },
                ));
                for (pid, pname) in &snap.live_provider_profiles {
                    let selected = provider_profile_id.as_deref() == Some(pid.as_str());
                    let b_prof = bridge.clone();
                    let bid_prof = bot.id.clone();
                    let cfg_prof = cfg.clone();
                    let proto_prof = protocol.clone();
                    let url_prof = endpoint_url.clone();
                    let model_prof = model.clone();
                    let pid_clone = pid.clone();
                    profile_row = profile_row.child(choice_pill(
                        pname.clone(),
                        selected,
                        pal.accent,
                        pal.soft_tint,
                        theme,
                        move || {
                            let mut next = cfg_prof.clone();
                            next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                                protocol: proto_prof.clone(),
                                provider_profile_id: Some(pid_clone.clone()),
                                endpoint_url: url_prof.clone(),
                                model: model_prof.clone(),
                            });
                            b_prof.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_prof.clone(),
                                config: next,
                            });
                        },
                    ));
                }
                backend_body = backend_body.child(profile_row);
            }

            let endpoint_draft = sig.live_endpoint_draft.get();
            let model_draft = sig.live_model_draft.get();
            let dirty = endpoint_draft.trim() != endpoint_url.as_deref().unwrap_or("").trim()
                || model_draft.trim() != model.trim();
            let b_save = bridge.clone();
            let bid_save = bot.id.clone();
            let cfg_save = cfg.clone();
            let proto_save = protocol;
            let prof_save = provider_profile_id;

            let model_placeholder = if proto_save == "gemini_live" {
                locale.tr_fmt(
                    "Realtime model ID (e.g. {model})",
                    "实时模型名（如 {model}）",
                    "即時模型名稱（如 {model}）",
                    &[("model", DEFAULT_GEMINI_LIVE_MODEL.to_string())],
                )
            } else {
                locale
                    .tr(
                        "Realtime model ID (e.g. gpt-realtime)",
                        "实时模型名（如 gpt-realtime）",
                        "即時模型名稱（如 gpt-realtime）",
                    )
                    .to_string()
            };

            backend_body = backend_body
                .child(styled_input(
                    endpoint_draft,
                    locale.tr(
                        "WebSocket URL (e.g. ws://127.0.0.1:8099/v1/realtime)",
                        "WebSocket 地址（如 ws://127.0.0.1:8099/v1/realtime）",
                        "WebSocket 位址（如 ws://127.0.0.1:8099/v1/realtime）",
                    ),
                    pal.accent,
                    theme,
                    false,
                    move |v| sig.live_endpoint_draft.set(v),
                ))
                .child(styled_input(
                    model_draft,
                    &model_placeholder,
                    pal.accent,
                    theme,
                    false,
                    move |v| sig.live_model_draft.set(v),
                ));
            if dirty {
                backend_body = backend_body.child(view().w_full().flex_row().justify_end().child(
                    pill_button(
                        locale.tr("Save backend", "保存后端", "儲存後端"),
                        Some(icons::check()),
                        pal.soft_tint,
                        theme.surface_hover,
                        pal.accent,
                        None,
                        move || {
                            let ep = sig.live_endpoint_draft.get().trim().to_string();
                            let mdl = sig.live_model_draft.get().trim().to_string();
                            let mut next = cfg_save.clone();
                            next.backend = Some(BotLiveBackendSelection::NativeRealtime {
                                protocol: proto_save.clone(),
                                provider_profile_id: prof_save.clone(),
                                endpoint_url: (!ep.is_empty()).then_some(ep),
                                model: if mdl.is_empty() {
                                    default_native_realtime_model(&proto_save).to_string()
                                } else {
                                    mdl
                                },
                            });
                            b_save.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_save.clone(),
                                config: next,
                            });
                        },
                    ),
                ));
            }
        }
        Some(BotLiveBackendSelection::Composed {
            brain_source, stt, ..
        }) => {
            let (brain_is_gateway, brain_profile_id, brain_model) = match &brain_source {
                BotLiveBrainSource::Gateway { model } => (true, None, model.clone()),
                BotLiveBrainSource::Provider {
                    provider_profile_id,
                    model,
                } => (false, Some(provider_profile_id.clone()), model.clone()),
            };
            let b_gw = bridge.clone();
            let bid_gw = bot.id.clone();
            let cfg_gw = cfg.clone();
            let stt_gw = stt.clone();
            let mdl_gw = brain_model.clone();

            let mut brain_row =
                view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(5.0))
                    .child(choice_pill(
                        "Model Gateway",
                        brain_is_gateway,
                        pal.accent,
                        pal.soft_tint,
                        theme,
                        move || {
                            let mut next = cfg_gw.clone();
                            next.backend = Some(BotLiveBackendSelection::Composed {
                                brain_source: BotLiveBrainSource::Gateway {
                                    model: mdl_gw.clone(),
                                },
                                stt: stt_gw.clone(),
                                tts: BotLiveTtsConfig::Off,
                            });
                            b_gw.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_gw.clone(),
                                config: next,
                            });
                        },
                    ));
            for (pid, pname) in &snap.live_provider_profiles {
                let selected =
                    !brain_is_gateway && brain_profile_id.as_deref() == Some(pid.as_str());
                let b_bp = bridge.clone();
                let bid_bp = bot.id.clone();
                let cfg_bp = cfg.clone();
                let stt_bp = stt.clone();
                let mdl_bp = brain_model.clone();
                let pid_bp = pid.clone();
                brain_row = brain_row.child(choice_pill(
                    pname.clone(),
                    selected,
                    pal.accent,
                    pal.soft_tint,
                    theme,
                    move || {
                        let mut next = cfg_bp.clone();
                        next.backend = Some(BotLiveBackendSelection::Composed {
                            brain_source: BotLiveBrainSource::Provider {
                                provider_profile_id: pid_bp.clone(),
                                model: mdl_bp.clone(),
                            },
                            stt: stt_bp.clone(),
                            tts: BotLiveTtsConfig::Off,
                        });
                        b_bp.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_bp.clone(),
                            config: next,
                        });
                    },
                ));
            }
            let model_draft = sig.live_model_draft.get();
            let dirty = model_draft.trim() != brain_model.trim();
            backend_body = backend_body.child(brain_row).child(styled_input(
                model_draft,
                locale.tr(
                    "Vision model ID (e.g. claude-sonnet-4-5, gpt-5.4)",
                    "视觉模型名（如 claude-sonnet-4-5、gpt-5.4）",
                    "視覺模型名稱（如 claude-sonnet-4-5、gpt-5.4）",
                ),
                pal.accent,
                theme,
                false,
                move |v| sig.live_model_draft.set(v),
            ));
            if dirty {
                let b_save = bridge.clone();
                let bid_save = bot.id.clone();
                let cfg_save = cfg.clone();
                let brain_save = brain_source;
                let stt_save = stt;
                backend_body = backend_body.child(view().w_full().flex_row().justify_end().child(
                    pill_button(
                        locale.tr("Save backend", "保存后端", "儲存後端"),
                        Some(icons::check()),
                        pal.soft_tint,
                        theme.surface_hover,
                        pal.accent,
                        None,
                        move || {
                            let mdl = sig.live_model_draft.get().trim().to_string();
                            let resolved_mdl = if mdl.is_empty() {
                                DEFAULT_COMPOSED_BRAIN_MODEL.to_string()
                            } else {
                                mdl
                            };
                            let next_brain = match &brain_save {
                                BotLiveBrainSource::Gateway { .. } => BotLiveBrainSource::Gateway {
                                    model: resolved_mdl,
                                },
                                BotLiveBrainSource::Provider {
                                    provider_profile_id,
                                    ..
                                } => BotLiveBrainSource::Provider {
                                    provider_profile_id: provider_profile_id.clone(),
                                    model: resolved_mdl,
                                },
                            };
                            let mut next = cfg_save.clone();
                            next.backend = Some(BotLiveBackendSelection::Composed {
                                brain_source: next_brain,
                                stt: stt_save.clone(),
                                tts: BotLiveTtsConfig::Off,
                            });
                            b_save.send(BotSpaceCommand::UpdateBotLiveConfig {
                                bot_id: bid_save.clone(),
                                config: next,
                            });
                        },
                    ),
                ));
            }
        }
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => {}
    }

    let saygo_general_rows = view()
        .child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(engine_summary)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary)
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
        .child(inset_divider(false, theme))
        .child(
            view()
                .p(px(12.0))
                .gap(px(6.0))
                .child(live_field_label(
                    locale.tr("SayGo mode", "SayGo 模式", "SayGo 模式"),
                    theme,
                ))
                .child(mode_row),
        )
        .child(inset_divider(false, theme))
        .child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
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
                            text(locale.tr("Speech input", "语音输入", "語音輸入"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(speech_label)
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(pill_button(
                    locale.tr("Speech settings", "语音设置", "語音設定"),
                    None,
                    theme.surface_card,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || b_speech.send(BotSpaceCommand::OpenSpeechSettings),
                )),
        )
        .child(inset_divider(false, theme))
        .child(
            view()
                .p(px(12.0))
                .gap(px(6.0))
                .child(live_field_label(
                    locale.tr("Default screen scope", "默认画面范围", "預設畫面範圍"),
                    theme,
                ))
                .child(scope_row),
        )
        .child(inset_divider(false, theme))
        .child(inset_toggle_row(
            None,
            locale.tr(
                "Pointer guidance (point & circle)",
                "鼠标指向与圈选",
                "滑鼠指向與圈選",
            ),
            None,
            None,
            cfg.pointer_copilot_enabled,
            pal.accent,
            theme,
            None,
            move || {
                let mut next = cfg_ptr.clone();
                next.pointer_copilot_enabled = !next.pointer_copilot_enabled;
                b_ptr.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_ptr.clone(),
                    config: next,
                });
            },
        ))
        .child(inset_divider(false, theme))
        .child({
            let cfg_sub = cfg.clone();
            let b_sub = bridge.clone();
            let bid_sub = bot.id.clone();
            inset_toggle_row(
                None,
                locale.tr("Floating subtitles", "悬浮实时字幕", "懸浮即時字幕"),
                None,
                None,
                cfg.show_subtitles,
                pal.accent,
                theme,
                None,
                move || {
                    let mut next = cfg_sub.clone();
                    next.show_subtitles = !next.show_subtitles;
                    b_sub.send(BotSpaceCommand::UpdateBotLiveConfig {
                        bot_id: bid_sub.clone(),
                        config: next,
                    });
                },
            )
        })
        .child(inset_divider(false, theme))
        .child(
            view()
                .p(px(12.0))
                .gap(px(6.0))
                .child(live_field_label(
                    locale.tr("Idle auto-disconnect", "空闲自动断开", "閒置自動斷開"),
                    theme,
                ))
                .child(timeout_row),
        )
        .child(inset_divider(false, theme))
        .child(
            view()
                .p(px(12.0))
                .gap(px(6.0))
                .child(live_field_label(
                    locale.tr("Shortcuts", "快捷键", "快速鍵"),
                    theme,
                ))
                .child(shortcuts_row),
        );

    // Host Environment & Diagnostics Readiness probe
    let host_label = if status.authority_host_label.trim().is_empty() {
        locale.tr("This computer", "本机", "本機").to_string()
    } else {
        status.authority_host_label.clone()
    };
    let b_refresh = bridge;
    let mut host_rows = view().child(
        view()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        svg(icons::laptop())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_secondary),
                    )
                    .child(
                        text(host_label)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(icon_btn(
                icons::refresh_cw(),
                26.0,
                12.5,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || b_refresh.send(BotSpaceCommand::RefreshBotLiveCapabilities),
            )),
    );

    if let Some(caps) = snap.live_platform_capabilities.as_ref() {
        let cua_support = if caps.cua_driver_meets_floor {
            BotLiveCapabilitySupport::Full
        } else if caps.cua_driver_version.is_some() {
            BotLiveCapabilitySupport::Degraded
        } else {
            BotLiveCapabilitySupport::Unavailable
        };
        let cua_detail = match caps.cua_driver_version.as_deref() {
            Some(ver) if caps.cua_persistent_transport => Some(format!("cua-driver {ver} · MCP")),
            Some(ver) => Some(format!("cua-driver {ver}")),
            None => Some(
                locale
                    .tr(
                        "cua-driver >= 0.79.3 required",
                        "需要 cua-driver >= 0.79.3",
                        "需要 cua-driver >= 0.79.3",
                    )
                    .to_string(),
            ),
        };
        let audio_support = match (caps.audio_capture, caps.audio_playback) {
            (BotLiveCapabilitySupport::Full, BotLiveCapabilitySupport::Full) => {
                BotLiveCapabilitySupport::Full
            }
            (BotLiveCapabilitySupport::Unavailable, BotLiveCapabilitySupport::Unavailable) => {
                BotLiveCapabilitySupport::Unavailable
            }
            _ => BotLiveCapabilitySupport::Degraded,
        };

        host_rows = host_rows
            .child(inset_divider(false, theme))
            .child(view().px(px(12.0)).py(px(8.0)).child(info_row(
                locale.tr("Display server", "显示会话", "顯示工作階段"),
                display_server_label(caps.display_server, locale).to_string(),
                theme,
            )))
            .child(inset_divider(false, theme))
            .child(readiness_row(
                locale.tr("Desktop driver", "桌面执行驱动", "桌面執行驅動"),
                cua_detail,
                cua_support,
                locale,
                theme,
            ))
            .child(inset_divider(false, theme))
            .child(readiness_row(
                locale.tr(
                    "Audio capture & playback",
                    "音频采集与播放",
                    "音訊採集與播放",
                ),
                None,
                audio_support,
                locale,
                theme,
            ))
            .child(inset_divider(false, theme))
            .child(readiness_row(
                locale.tr(
                    "Global physical input monitor",
                    "全局物理输入监听",
                    "全域物理輸入監聽",
                ),
                None,
                caps.physical_input_monitor,
                locale,
                theme,
            ))
            .child(inset_divider(false, theme))
            .child(readiness_row(
                locale.tr("Click-through overlay", "点击穿透标注层", "點擊穿透標註層"),
                None,
                caps.click_through_overlay,
                locale,
                theme,
            ))
            .child(inset_divider(false, theme))
            .child(readiness_row(
                locale.tr("HUD capture exclusion", "截屏隐藏浮条", "截圖隱藏浮條"),
                None,
                caps.capture_hud_exclusion,
                locale,
                theme,
            ))
            .child(inset_divider(false, theme))
            .child(readiness_row(
                locale.tr(
                    "Virtual desktop fallback",
                    "隔离虚拟桌面回退",
                    "隔離虛擬桌面回退",
                ),
                None,
                caps.virtual_desktop_fallback,
                locale,
                theme,
            ));

        if !caps.notes.is_empty() {
            let mut notes_col = view().px(px(12.0)).py(px(8.0)).gap(px(4.0));
            for note in caps.notes.iter().take(4) {
                notes_col = notes_col.child(
                    text(note.clone())
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                );
            }
            host_rows = host_rows
                .child(inset_divider(false, theme))
                .child(notes_col);
        }
    } else {
        host_rows = host_rows.child(inset_divider(false, theme)).child(
            view().px(px(12.0)).py(px(9.0)).child(
                text(locale.tr(
                    "Click refresh to inspect desktop driver, audio, and overlay support.",
                    "点击右侧刷新按钮检查桌面驱动、音频与浮层支持状态。",
                    "點擊右側重新整理按鈕檢查桌面驅動、音訊與浮層支援狀態。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            ),
        );
    }

    view()
        .w_full()
        .gap(px(14.0))
        .child(inset_group(
            Some(locale.tr("Bot SayGo", "Bot SayGo", "Bot SayGo")),
            None,
            saygo_general_rows,
            theme,
        ))
        .child(inset_group(
            Some(locale.tr("SayGo Backend", "SayGo 后端来源", "SayGo 後端來源")),
            None,
            backend_body,
            theme,
        ))
        .child(inset_group(
            Some(locale.tr("Host Readiness", "本机环境检测", "本機環境檢測")),
            None,
            host_rows,
            theme,
        ))
}

// ---------------------------------------------------------------------------
// Subpage 7: Colleague Link & My Remote Devices
// ---------------------------------------------------------------------------

fn render_remote_access_subpage(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let expanded_peers = sig.expanded_remote_peers.get();
    let current_preset = bot.peer_link_preset;

    let colleagues: Vec<&vibex_core::PeerInstanceSummary> = snap
        .peer_instances
        .iter()
        .filter(|p| p.trust_tier == vibex_core::PeerTrustTier::RestrictedPeer)
        .collect();
    let own_devices: Vec<&vibex_core::PeerInstanceSummary> = snap
        .peer_instances
        .iter()
        .filter(|p| p.trust_tier == vibex_core::PeerTrustTier::SameOwner)
        .collect();

    let mut col = view().w_full().gap(px(16.0));

    // Section 1: Bot Link (`Bot 互联`) — 4-chip preset control + dynamic explanation + per-peer overrides
    let mut preset_chips = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));
    for preset in crate::colleague_link::ALL_PEER_LINK_PRESETS {
        let b_preset = bridge.clone();
        let bid_preset = bot.id.clone();
        let is_active = current_preset == preset;
        preset_chips = preset_chips.child(choice_pill(
            crate::colleague_link::peer_link_preset_label(preset, locale),
            is_active,
            theme.primary,
            with_alpha(theme.primary, 0.14),
            theme,
            move || {
                if !is_active {
                    b_preset.send(BotSpaceCommand::SetBotPeerLinkPreset {
                        bot_id: bid_preset.clone(),
                        preset,
                    });
                }
            },
        ));
    }

    let b_open_link = bridge.clone();
    let mut colleague_body = view()
        .w_full()
        .p(px(12.0))
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Link permission", "互联权限", "互聯權限"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(pill_button(
                    locale.tr("Add Bot Link", "添加 Bot 互联", "新增 Bot 互聯"),
                    Some(icons::link_chain()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg,
                    None,
                    move || b_open_link.send(BotSpaceCommand::OpenColleagueLinkDialog),
                )),
        )
        .child(preset_chips)
        .child(
            text(crate::colleague_link::peer_link_preset_description(
                current_preset,
                locale,
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_secondary),
        )
        .child(
            text(locale.tr(
                "Local files, code writes, and your main chat history are never shared externally under any preset.",
                "任何档位下，本机文件、代码写入与主聊天记录都不会对外开放。",
                "任何檔位下，本機檔案、程式碼寫入與主聊天紀錄都不會對外開放。",
            ))
            .text_size(px(10.5))
            .text_color(theme.fg_muted),
        );

    // Collapsed disclosure: Per-colleague overrides (`按联系人单独调整`)
    if !colleagues.is_empty() {
        let overrides_key = "peer_colleague_overrides";
        let overrides_open =
            !sig.section_collapsed.get().contains(overrides_key) && sig.collab_open.get();
        let mut override_section = view()
            .w_full()
            .border_t_1()
            .border_color(theme.border_subtle)
            .pt(px(8.0))
            .gap(px(8.0))
            .child(
                button()
                    .on_press(move || {
                        sig.collab_open.set(!sig.collab_open.get_untracked());
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr_fmt(
                            "Per-peer overrides ({count})",
                            "按互联对象单独调整（{count}）",
                            "按互聯對象單獨調整（{count}）",
                            &[("count", colleagues.len().to_string())],
                        ))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                    )
                    .child(
                        svg(if overrides_open {
                            icons::chevron_up()
                        } else {
                            icons::chevron_down()
                        })
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            );

        if overrides_open {
            for colleague in &colleagues {
                let existing_override = snap
                    .bot_peer_link_overrides
                    .iter()
                    .find(|o| o.bot_id == bot.id && o.instance_id == colleague.instance_id);
                let active_override_preset = existing_override.map(|o| o.preset);
                let status_text = if colleague.online {
                    locale.tr("Online", "在线", "在線")
                } else {
                    locale.tr("Offline", "离线", "離線")
                };

                let mut chips = view().flex_row().flex_wrap().items_center().gap(px(4.0));
                // Follow default option
                {
                    let b_def = bridge.clone();
                    let bid_def = bot.id.clone();
                    let iid_def = colleague.instance_id.clone();
                    let is_default = active_override_preset.is_none();
                    chips = chips.child(choice_pill(
                        locale.tr("Follow default", "跟随默认", "跟隨預設"),
                        is_default,
                        theme.primary,
                        with_alpha(theme.primary, 0.14),
                        theme,
                        move || {
                            if !is_default {
                                b_def.send(BotSpaceCommand::RemoveBotPeerLinkOverride {
                                    bot_id: bid_def.clone(),
                                    instance_id: iid_def.clone(),
                                });
                            }
                        },
                    ));
                }
                for preset in crate::colleague_link::ALL_PEER_LINK_PRESETS {
                    let b_ov = bridge.clone();
                    let bid_ov = bot.id.clone();
                    let iid_ov = colleague.instance_id.clone();
                    let existing_projects =
                        existing_override.and_then(|o| o.allowed_project_ids.clone());
                    let is_sel = active_override_preset == Some(preset);
                    chips = chips.child(choice_pill(
                        crate::colleague_link::peer_link_preset_label(preset, locale),
                        is_sel,
                        theme.primary,
                        with_alpha(theme.primary, 0.14),
                        theme,
                        move || {
                            if !is_sel {
                                b_ov.send(BotSpaceCommand::SetBotPeerLinkOverride {
                                    bot_id: bid_ov.clone(),
                                    instance_id: iid_ov.clone(),
                                    preset,
                                    allowed_project_ids: existing_projects.clone(),
                                });
                            }
                        },
                    ));
                }

                let b_disc = bridge.clone();
                let iid_disc = colleague.instance_id.clone();

                // UI-1: Per-peer readable project scope picker (`allowed_project_ids`)
                let effective_override_preset = active_override_preset.unwrap_or(current_preset);
                let current_allowed_projects =
                    existing_override.and_then(|o| o.allowed_project_ids.clone());
                let mut project_scope_block: Option<AnyElement> = None;
                if !snap.projects.is_empty() {
                    let mut project_chips =
                        view().flex_row().flex_wrap().items_center().gap(px(4.0));
                    let all_selected = current_allowed_projects.is_none();
                    {
                        let b_all = bridge.clone();
                        let bid_all = bot.id.clone();
                        let iid_all = colleague.instance_id.clone();
                        project_chips = project_chips.child(choice_pill(
                            locale.tr("All work projects", "全部工作项目", "全部工作專案"),
                            all_selected,
                            theme.primary,
                            with_alpha(theme.primary, 0.14),
                            theme,
                            move || {
                                if !all_selected {
                                    b_all.send(BotSpaceCommand::SetBotPeerLinkOverride {
                                        bot_id: bid_all.clone(),
                                        instance_id: iid_all.clone(),
                                        preset: effective_override_preset,
                                        allowed_project_ids: None,
                                    });
                                }
                            },
                        ));
                    }
                    for project in &snap.projects {
                        let pid = project.id.clone();
                        let is_picked = current_allowed_projects
                            .as_ref()
                            .is_some_and(|list| list.contains(&pid));
                        let b_proj = bridge.clone();
                        let bid_proj = bot.id.clone();
                        let iid_proj = colleague.instance_id.clone();
                        let next_list_base = current_allowed_projects.clone();
                        project_chips = project_chips.child(choice_pill(
                            project.name.clone(),
                            is_picked,
                            theme.primary,
                            with_alpha(theme.primary, 0.14),
                            theme,
                            move || {
                                let mut next = next_list_base.clone().unwrap_or_default();
                                if let Some(pos) = next.iter().position(|x| x == &pid) {
                                    next.remove(pos);
                                } else {
                                    next.push(pid.clone());
                                }
                                let next_opt = (!next.is_empty()).then_some(next);
                                b_proj.send(BotSpaceCommand::SetBotPeerLinkOverride {
                                    bot_id: bid_proj.clone(),
                                    instance_id: iid_proj.clone(),
                                    preset: effective_override_preset,
                                    allowed_project_ids: next_opt,
                                });
                            },
                        ));
                    }
                    project_scope_block = Some(
                        view()
                            .w_full()
                            .pt(px(2.0))
                            .gap(px(4.0))
                            .child(
                                text(locale.tr(
                                    "Readable project scope",
                                    "限定可查项目范围",
                                    "限定可查專案範圍",
                                ))
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted),
                            )
                            .child(project_chips)
                            .into_element(),
                    );
                }

                let mut peer_row = view()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(9.0))
                    .bg(theme.surface_subtle)
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(view().size(px(6.0)).rounded_full().bg(
                                        if colleague.online {
                                            theme.success
                                        } else {
                                            theme.fg_muted
                                        },
                                    ))
                                    .child(
                                        text(colleague.display_name.clone())
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        text(status_text)
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted),
                                    ),
                            )
                            .child(pill_button(
                                locale.tr("Disconnect", "断开互联", "中斷互聯"),
                                None,
                                with_alpha(theme.danger, 0.11),
                                with_alpha(theme.danger, 0.20),
                                theme.danger,
                                None,
                                move || {
                                    b_disc.send(BotSpaceCommand::DisconnectColleague {
                                        instance_id: iid_disc.clone(),
                                    });
                                },
                            )),
                    )
                    .child(chips);
                if let Some(scope_el) = project_scope_block {
                    peer_row = peer_row.child(scope_el);
                }
                override_section = override_section.child(peer_row);
            }
        }
        colleague_body = colleague_body.child(override_section);
    }

    col = col.child(inset_group(
        Some(locale.tr("Bot Link", "Bot 互联", "Bot 互聯")),
        None,
        colleague_body,
        theme,
    ));

    // Section 2: My Remote Devices (`我的远程设备` — strictly SameOwner personal servers)
    if own_devices.is_empty() {
        return col.child(inset_group(
            Some(locale.tr("My Remote Devices", "我的远程设备", "我的遠端裝置")),
            None,
            view().p(px(12.0)).child(
                text(locale.tr(
                    "No personal remote devices connected.",
                    "暂无已连接的个人远程设备。",
                    "暫無已連線的個人遠端裝置。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
            theme,
        ));
    }

    for peer in own_devices {
        let peer_expanded =
            expanded_peers.contains(&peer.instance_id) || snap.peer_instances.len() == 1;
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
        let grant_badge = if peer_grant_count > 0 {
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
        let mut peer_rows = view().child(
            button()
                .on_press(move || {
                    sig.expanded_remote_peers.update(|set| {
                        if !set.remove(&toggle_peer_id) {
                            set.insert(toggle_peer_id.clone());
                        }
                    });
                })
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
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
                        .gap(px(1.5))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(view().size(px(6.5)).rounded_full().bg(if peer.online {
                                    theme.success
                                } else {
                                    theme.fg_muted
                                }))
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
                        .child(text(grant_badge).text_size(px(11.0)).text_color(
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

            peer_rows = peer_rows.child(inset_divider(false, theme)).child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr("All remote projects", "全部远程项目", "全部遠端專案"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(worker_controls),
            );

            if let Some(workspaces) = snap.remote_peer_workspaces.get(&peer.instance_id) {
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
                    let proj_allow_mut = proj_grant.map(|g| g.allow_code_mutation).unwrap_or(false);

                    let b_pg = bridge.clone();
                    let bid_pg = bot.id.clone();
                    let iid_pg = peer.instance_id.clone();
                    let tid_pg = proj_key.clone();
                    let b_pg_mut = bridge.clone();
                    let bid_pg_mut = bot.id.clone();
                    let iid_pg_mut = peer.instance_id.clone();
                    let tid_pg_mut = proj_key;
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

                    peer_rows = peer_rows.child(inset_divider(false, theme)).child(
                        view()
                            .w_full()
                            .pl(px(18.0))
                            .pr(px(12.0))
                            .py(px(7.0))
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

            peer_rows = peer_rows.child(inset_divider(false, theme));
            if supports_federation {
                peer_rows = peer_rows.child(inset_toggle_row(
                    None,
                    locale.tr("Bot Collaboration", "跨设备 Bot 协作", "跨裝置 Bot 協作"),
                    None,
                    None,
                    peer_bot_granted,
                    theme.primary,
                    theme,
                    None,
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
                ));
            } else {
                peer_rows = peer_rows.child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .gap(px(3.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(locale.tr(
                                        "Bot Collaboration",
                                        "跨设备 Bot 协作",
                                        "跨裝置 Bot 協作",
                                    ))
                                    .text_size(px(12.0))
                                    .text_color(with_alpha(theme.fg_muted, 0.6)),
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
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                );
            }

            if !supports_bot_events {
                peer_rows = peer_rows.child(inset_divider(false, theme)).child(
                    view().px(px(12.0)).py(px(7.0)).child(
                        text(locale.tr(
                            "Polling fallback active — upgrade peer for live event streaming.",
                            "当前处于轮询降级模式 — 升级远端以启用实时事件流。",
                            "目前處於輪詢降級模式 — 升級遠端以啟用即時事件流。",
                        ))
                        .text_size(px(10.5))
                        .text_color(theme.warning),
                    ),
                );
            }
        }

        col = col.child(inset_group(None, None, peer_rows, theme));
    }

    col
}
