//! Data & Diagnostics, Developer, and About section renderers.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{AgentAutoUpdateMode, AgentUpdateCheckInterval};
use vibex_desktop_model::UpdateChannelPreference;

use crate::bridge::{
    AboutUpdatePhase, SettingsBridge, SettingsCommand, SettingsLocale, SettingsSnapshot,
    StorageUsageSnapshot,
};
use crate::controls::{
    DropdownOption, SegmentItem, callout_banner, card_block, danger_btn, format_bytes, ghost_btn,
    inline_confirm_strip, markdown_view, muted_pill, secondary_btn, segmented_control,
    select_dropdown, setting_row, settings_card, status_badge, toggle_switch,
};
use crate::icons;
use crate::state::{ActiveSettingsModal, SettingsUiSignals};
use crate::theme::SettingsTheme;

fn is_highlighted(title: &str, signals: SettingsUiSignals) -> bool {
    signals.highlighted_title.get().is_some_and(|h| h == title)
}

// ===========================================================================
// Data & Diagnostics
// ===========================================================================

pub fn render_data_section(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let mut stack = view().w_full().flex_col().gap(px(16.0));

    // 1. Storage usage card
    let b_ref = bridge.clone();
    let refresh_btn = secondary_btn(
        loc.tr("Refresh", "刷新", "重新整理"),
        Some(icons::refresh()),
        matches!(snap.storage_usage, StorageUsageSnapshot::Loading),
        false,
        26.0,
        theme,
        move || b_ref.send(SettingsCommand::RefreshStorageUsage),
    );

    let remote_host = snap.remote_authority_label.as_deref();
    let storage_body = match &snap.storage_usage {
        StorageUsageSnapshot::Unloaded | StorageUsageSnapshot::Loading => {
            let loading_msg = match remote_host {
                Some(host) => match loc {
                    SettingsLocale::ZhCn => format!("正在统计 {host} 的存储占用…"),
                    SettingsLocale::ZhTw => format!("正在統計 {host} 的儲存空間占用…"),
                    _ => format!("Calculating storage usage on {host}…"),
                },
                None => loc
                    .tr(
                        "Calculating local storage usage…",
                        "正在统计本地存储占用…",
                        "正在統計本機儲存空間占用…",
                    )
                    .to_string(),
            };
            text(loading_msg)
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .into_element()
        }
        StorageUsageSnapshot::Unavailable => {
            let unavailable_msg = match remote_host {
                Some(host) => match loc {
                    SettingsLocale::ZhCn => format!("当前无法读取 {host} 的存储空间统计。"),
                    SettingsLocale::ZhTw => format!("目前無法讀取 {host} 的儲存空間統計。"),
                    _ => format!("Storage breakdown on {host} is currently unavailable."),
                },
                None => loc
                    .tr(
                        "Local storage breakdown is currently unavailable.",
                        "当前无法读取本地存储空间统计。",
                        "目前無法讀取本機儲存空間統計。",
                    )
                    .to_string(),
            };
            callout_banner(
                icons::alert_triangle(),
                unavailable_msg,
                theme.warning,
                None,
                theme,
            )
        }
        StorageUsageSnapshot::Ready(s) => {
            let tiles: [(&str, u64); 7] = [
                (loc.tr("Total", "总计", "總計"), s.total_bytes),
                (loc.tr("Database", "数据库", "資料庫"), s.database_bytes),
                (
                    loc.tr("Sessions", "会话数据", "工作階段資料"),
                    s.sessions_bytes,
                ),
                (
                    loc.tr("Terminals", "终端日志", "終端機日誌"),
                    s.terminals_bytes,
                ),
                (
                    loc.tr("Attachments", "附件缓存", "附件快取"),
                    s.attachments_bytes,
                ),
                (
                    loc.tr("Diagnostics", "诊断日志", "診斷日誌"),
                    s.diagnostics_bytes,
                ),
                (
                    loc.tr("Agent runtimes", "Agent 安装包", "Agent 安裝檔"),
                    s.agent_installations_bytes,
                ),
            ];
            let mut grid = view().w_full().flex_row().flex_wrap().gap(px(8.0));
            for (idx, (label, bytes)) in tiles.into_iter().enumerate() {
                let tile_bg = if idx == 0 {
                    theme.tinted_surface(theme.primary)
                } else {
                    theme.nested_tile_bg()
                };
                grid = grid.child(
                    view()
                        .min_w(px(140.0))
                        .flex_1()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(tile_bg)
                        .flex_col()
                        .gap(px(3.0))
                        .child(text(label).text_size(px(11.0)).text_color(theme.fg_muted))
                        .child(
                            text(format_bytes(bytes))
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(theme.fg),
                        ),
                );
            }
            grid.into_element()
        }
    };

    let storage_subtitle = match remote_host {
        Some(host) => match loc {
            SettingsLocale::ZhCn => {
                format!("Vibex 数据库、会话记录、终端日志、附件和诊断文件在 {host} 占用的磁盘空间。")
            }
            SettingsLocale::ZhTw => {
                format!("Vibex 資料庫、工作階段記錄、終端機日誌、附件與診斷檔案在 {host} 占用的磁碟空間。")
            }
            _ => format!(
                "Disk space used on {host} by Vibex databases, sessions, terminal logs, attachments, and diagnostics."
            ),
        },
        None => loc
            .tr(
                "Local disk space used by Vibex databases, sessions, terminal logs, attachments, and diagnostics.",
                "Vibex 数据库、会话记录、终端日志、附件和诊断文件在本地占用的磁盘空间。",
                "Vibex 資料庫、工作階段記錄、終端機日誌、附件與診斷檔案在本機占用的磁碟空間。",
            )
            .to_string(),
    };
    stack = stack.child(settings_card(
        Some(loc.tr("Storage usage", "存储空间占用", "儲存空間占用")),
        Some(storage_subtitle.as_str()),
        Some(refresh_btn),
        vec![card_block(
            storage_body,
            is_highlighted(
                loc.tr("Storage & data cleanup", "存储与数据清理", "儲存與資料清理"),
                signals,
            ) || is_highlighted(
                loc.tr("Storage usage", "存储空间占用", "儲存空間占用"),
                signals,
            ),
            theme,
        )],
        theme,
    ));

    // 2. Cleanup & Data management card
    let mut data_rows: Vec<AnyElement> = Vec::new();
    let cleanup_disabled =
        snap.storage_pending || !matches!(snap.storage_usage, StorageUsageSnapshot::Ready(_));

    {
        let title = loc.tr(
            "Clear sessions & attachments",
            "清理会话与附件",
            "清除工作階段與附件",
        );
        let desc = match remote_host {
            Some(host) => match loc {
                SettingsLocale::ZhCn => format!("清除 {host} 上保存的会话历史与上传的附件文件。"),
                SettingsLocale::ZhTw => {
                    format!("清除 {host} 上儲存的工作階段歷史與上傳的附件檔案。")
                }
                _ => format!("Remove stored session history and uploaded attachments from {host}."),
            },
            None => loc
                .tr(
                    "Remove stored session history and uploaded attachments from this device.",
                    "清除本机保存的会话历史与上传的附件文件。",
                    "清除本機儲存的工作階段歷史與上傳的附件檔案。",
                )
                .to_string(),
        };
        data_rows.push(setting_row(
            title,
            Some(desc),
            danger_btn(
                loc.tr("Clear", "清理", "清除"),
                Some(icons::trash()),
                false,
                cleanup_disabled,
                28.0,
                theme,
                move || {
                    signals.active_modal.set(Some(
                        ActiveSettingsModal::ConfirmClearSessionsAndAttachments,
                    ));
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    {
        let title = loc.tr("Clear terminal data", "清理终端数据", "清除終端機資料");
        data_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Remove persisted terminal scrollback logs and saved session buffers.",
                    "清除已持久化的终端回滚日志与缓存。",
                    "清除已持久化的終端機捲動日誌與快取。",
                )
                .to_string(),
            ),
            danger_btn(
                loc.tr("Clear", "清理", "清除"),
                Some(icons::trash()),
                false,
                cleanup_disabled,
                28.0,
                theme,
                move || {
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::ConfirmClearTerminalData));
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    {
        let title = loc.tr("Clear diagnostic data", "清理诊断数据", "清除診斷資料");
        data_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Delete crash dumps, diagnostic bundles, and rotated log files.",
                    "删除崩溃转储、诊断包和历史日志文件。",
                    "刪除當機傾印、診斷套件與歷史日誌檔案。",
                )
                .to_string(),
            ),
            danger_btn(
                loc.tr("Clear", "清理", "清除"),
                Some(icons::trash()),
                false,
                cleanup_disabled,
                28.0,
                theme,
                move || {
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::ConfirmClearDiagnosticData));
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    {
        let title = loc.tr("Data directory", "数据目录", "資料目錄");
        let b = bridge.clone();
        data_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Reveal the local Vibex data directory in your file manager.",
                    "在文件管理器中打开本地 Vibex 数据目录。",
                    "在檔案總管中開啟本機 Vibex 資料目錄。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Open folder", "打开目录", "開啟資料夾"),
                Some(icons::folder()),
                !snap.has_data_dir,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenDataDirectory),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    if snap.rc_import_available {
        let title = loc.tr("Import RC data", "导入 RC 版本数据", "匯入 RC 版本資料");
        data_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Migrate sessions and settings from a previous Vibex RC installation.",
                    "从先前的 Vibex RC 安装目录迁移会话与配置。",
                    "從先前的 Vibex RC 安裝目錄移轉工作階段與設定。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Import", "导入", "匯入"),
                Some(icons::upload()),
                false,
                true,
                28.0,
                theme,
                move || {
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::ConfirmImportRcData));
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Cleanup & files", "清理与文件", "清理與檔案")),
        None,
        None,
        data_rows,
        theme,
    ));

    // 3. Tools & recovery card
    let mut tool_rows: Vec<AnyElement> = Vec::new();
    {
        let title = loc.tr("Usage statistics", "用量统计", "用量統計");
        let b = bridge.clone();
        tool_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Inspect token usage, cache hit rates, and activity trends.",
                    "查看 Token 消耗、缓存命中率与使用趋势。",
                    "檢視 Token 用量、快取命中率與使用趨勢。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Open", "打开", "開啟"),
                Some(icons::external_link()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenUsageStatistics),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Diagnostics & recovery", "诊断与恢复", "診斷與復原");
        let b = bridge.clone();
        tool_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Export diagnostic logs, inspect runtime health, and manage backups.",
                    "导出诊断日志、查看运行时健康状态及管理备份。",
                    "匯出診斷日誌、檢視執行階段健康狀態及管理備份。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Open", "打开", "開啟"),
                Some(icons::external_link()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenDiagnosticsManagement),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Reset workbench layout", "重置工作台布局", "重設工作台版面");
        let b = bridge.clone();
        tool_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Restore panel sizes, sidebar visibility, and split docks to defaults.",
                    "将面板尺寸、侧边栏和分屏布局恢复默认。",
                    "將面板大小、側邊欄與分割版面恢復預設。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Reset", "重置", "重設"),
                Some(icons::rotate_ccw()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::ResetWorkbenchLayout),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Diagnostics & tools", "诊断与工具", "診斷與工具")),
        None,
        None,
        tool_rows,
        theme,
    ));

    stack.into_element()
}

// ===========================================================================
// Developer
// ===========================================================================

pub fn render_developer_section(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let dev = &snap.developer;
    let mut stack = view().w_full().flex_col().gap(px(16.0));

    // Performance diagnostics
    {
        let title = loc.tr("FPS monitor", "帧率监控 (FPS)", "影格率監控 (FPS)");
        let cur = dev.show_fps_monitor;
        let b = bridge.clone();
        stack = stack.child(settings_card(
            Some(loc.tr("Performance", "性能诊断", "效能診斷")),
            None,
            None,
            vec![setting_row(
                title,
                Some(
                    loc.tr(
                        "Overlay live frame rate and frame timing metrics in the corner of the window.",
                        "在窗口角落叠加显示实时帧率与渲染耗时。",
                        "在視窗角落疊加顯示即時影格率與繪製耗時。",
                    )
                    .to_string(),
                ),
                toggle_switch(cur, false, theme, move || {
                    b.send(SettingsCommand::SetShowFpsMonitor(!cur));
                }),
                false,
                is_highlighted(title, signals),
                theme,
            )],
            theme,
        ));
    }

    // Experimental features
    let mut exp_rows: Vec<AnyElement> = Vec::new();
    {
        let title = loc.tr("IM Channels (Beta)", "消息渠道（Beta）", "訊息管道（Beta）");
        let cur = dev.im_channels_beta;
        let b = bridge.clone();
        exp_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Enable Telegram bot channel management and remote conversation bindings.",
                    "启用 Telegram 机器人渠道管理与远程会话绑定。",
                    "啟用 Telegram 機器人管道管理與遠端工作階段綁定。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetImChannelsBeta(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Workflows (Beta)", "工作流（Beta）", "工作流（Beta）");
        let cur = dev.workflows_beta;
        let b = bridge.clone();
        exp_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Enable multi-agent visual workflows across desktop, mobile, and TUI.",
                    "启用多 Agent 可视化工作流，在桌面端、移动端与终端显示入口。",
                    "啟用多 Agent 視覺化工作流，在桌面端、行動端與終端顯示入口。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetWorkflowsBeta(!cur));
            }),
            false,
            is_highlighted(title, signals)
                || is_highlighted(
                    loc.tr("Experimental features", "实验性功能", "實驗性功能"),
                    signals,
                ),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Experimental features", "实验性功能", "實驗性功能")),
        Some(loc.tr(
            "Preview features still in active development. Behavior may change between releases.",
            "仍在积极迭代的预览功能，行为可能会随版本更新调整。",
            "仍在積極迭代的預覽功能，行為可能會隨版本更新調整。",
        )),
        None,
        exp_rows,
        theme,
    ));

    stack.into_element()
}

// ===========================================================================
// About
// ===========================================================================

pub fn render_about_section(
    snap: &SettingsSnapshot,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let loc = snap.locale;
    let about = &snap.about;
    let raw_version = if about.raw_version.is_empty() {
        about
            .app_version
            .split_whitespace()
            .next()
            .unwrap_or(&about.app_version)
            .trim_start_matches('v')
            .to_string()
    } else {
        about.raw_version.clone()
    };
    let channel_label = if about.channel_label.is_empty() {
        loc.tr("Stable", "稳定版", "穩定版").to_string()
    } else {
        about.channel_label.clone()
    };

    let mut stack = view().w_full().flex_col().gap(px(18.0));

    // Centered Vibex brand hero lockup directly above groups (no card wrapper)
    let wordmark = view()
        .flex_row()
        .items_center()
        .gap(px(1.0))
        .child(
            svg(icons::vibex_mark())
                .w(px(46.0))
                .h(px(45.0))
                .mt(px(2.0))
                .relative()
                .top(px(-6.0))
                .flex_shrink_0()
                .text_color(theme.fg),
        )
        .child(
            text("ibex")
                .text_size(px(42.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );

    let brand_hero = view()
        .w_full()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .pt(px(8.0))
        .pb(px(6.0))
        .child(wordmark)
        .child(
            view().max_w(px(520.0)).px(px(8.0)).child(
                text(loc.tr(
                    "Your Agents, your workspace, your control — from prompt to commit, desktop to mobile",
                    "你的 Agent, 你的工作区, 你来掌控——从提示词到提交, 从桌面到移动端",
                    "你的 Agent，你的工作區，你來掌控——從提示詞到提交，從桌面到行動端",
                ))
                .text_size(px(12.0))
                .line_height(px(17.5))
                .text_color(theme.fg_muted),
            ),
        )
        .child(
            view()
                .mt(px(4.0))
                .rounded_full()
                .bg(theme.surface_card)
                .px(px(12.0))
                .py(px(3.5))
                .child(
                    text(format!(
                        "{} {}",
                        loc.tr("Version", "版本", "版本"),
                        raw_version
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .tabular_nums()
                    .text_color(theme.fg_muted),
                ),
        );

    stack = stack.child(brand_hero);

    // -----------------------------------------------------------------------
    // Group 1: Software update
    // -----------------------------------------------------------------------
    let update_title = loc.tr("Software update", "软件更新", "軟體更新");
    let badge_color = match about.update_phase {
        AboutUpdatePhase::UpToDate | AboutUpdatePhase::ReadyToInstall => theme.success,
        AboutUpdatePhase::Available
        | AboutUpdatePhase::Downloading
        | AboutUpdatePhase::Verifying
        | AboutUpdatePhase::Installing
        | AboutUpdatePhase::Checking => theme.primary,
        AboutUpdatePhase::ExternalManaged => theme.warning,
        AboutUpdatePhase::Error => theme.danger,
        AboutUpdatePhase::Idle => theme.fg_muted,
    };

    let mut update_rows: Vec<AnyElement> = Vec::new();
    let mut update_card_body = view().w_full().flex_col().gap(px(12.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(12.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(3.0))
                    .flex_1()
                    .min_w(px(200.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                text(update_title)
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(status_badge(about.update_badge.clone(), badge_color)),
                    )
                    .child(
                        text(about.update_description.clone())
                            .text_size(px(11.5))
                            .line_height(px(16.5))
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(if let Some(action_label) = &about.update_action_label {
                let b = bridge.clone();
                let icon = match about.update_phase {
                    AboutUpdatePhase::Available => Some(icons::download()),
                    AboutUpdatePhase::ExternalManaged => Some(icons::external_link()),
                    _ => None,
                };
                secondary_btn(
                    action_label.clone(),
                    icon,
                    about.update_action_busy,
                    true,
                    28.0,
                    theme,
                    move || b.send(SettingsCommand::AboutTriggerUpdateAction),
                )
            } else {
                view().into_element()
            }),
    );

    // 3-column release facts grid (Latest version / Published / Download size)
    let mut facts: Vec<(&str, String)> = Vec::new();
    if let Some(tag) = &about.update_tag {
        facts.push((
            loc.tr("Latest version", "最新版本", "最新版本"),
            tag.trim_start_matches('v').to_string(),
        ));
    }
    if let Some(pub_at) = &about.update_published_at {
        facts.push((loc.tr("Published", "发布时间", "發佈時間"), pub_at.clone()));
    }
    if let Some(size) = &about.update_size_label {
        facts.push((
            loc.tr("Download size", "下载大小", "下載大小"),
            size.clone(),
        ));
    }
    if !facts.is_empty() {
        let mut facts_row = view().w_full().flex_row().items_start().gap(px(24.0));
        for (label, value) in facts {
            facts_row = facts_row.child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(2.0))
                    .child(text(label).text_size(px(11.5)).text_color(theme.fg_muted))
                    .child(
                        text(value)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(theme.fg),
                    ),
            );
        }
        update_card_body = update_card_body.child(facts_row);
    }

    // Download progress bar
    if let Some(pct) = about.update_progress_pct {
        let clamped = pct.min(100) as f32;
        update_card_body = update_card_body.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(theme.segmented_track(true))
                        .child(
                            view()
                                .h_full()
                                .w(relative(clamped / 100.0))
                                .rounded_full()
                                .bg(theme.primary),
                        ),
                )
                .child(
                    text(format!("{pct}%"))
                        .text_size(px(11.0))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }

    // Localized release notes + GitHub link
    let notes_version = about
        .update_tag
        .as_deref()
        .map(|t| t.trim_start_matches('v').to_string())
        .unwrap_or_else(|| raw_version.clone());
    let notes_url = about.update_release_url.clone().unwrap_or_else(|| {
        format!("https://github.com/vibex-ai/vibex/releases/tag/v{raw_version}")
    });

    if let Some(md) = &about.release_notes_md {
        let b_link = bridge.clone();
        let b_gh = bridge.clone();
        let gh_url = notes_url.clone();
        update_card_body = update_card_body.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(
                    text(format!(
                        "{} {notes_version}",
                        loc.tr("What's new in Vibex", "Vibex 更新内容", "Vibex 更新內容")
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(320.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.canvas_bg)
                        .child(markdown_view(
                            md.to_string(),
                            loc.tr("No release notes.", "暂无更新说明。", "暫無更新說明。"),
                            theme,
                            move |url| b_link.send(SettingsCommand::OpenExternalUrl(url)),
                        )),
                )
                .child(view().w_full().flex_row().justify_end().child(ghost_btn(
                    loc.tr("Open on GitHub", "在 GitHub 查看", "在 GitHub 檢視"),
                    Some(icons::external_link()),
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_gh.send(SettingsCommand::OpenExternalUrl(gh_url.clone())),
                ))),
        );
    } else if about.update_tag.is_some() {
        let b_gh = bridge.clone();
        update_card_body =
            update_card_body.child(view().w_full().flex_row().justify_end().child(ghost_btn(
                loc.tr("View release page", "查看发行页面", "檢視發行頁面"),
                Some(icons::external_link()),
                false,
                false,
                26.0,
                theme,
                move || b_gh.send(SettingsCommand::OpenExternalUrl(notes_url.clone())),
            )));
    }

    update_rows.push(card_block(
        update_card_body.into_element(),
        is_highlighted(update_title, signals),
        theme,
    ));

    // Update channel row (when stable build)
    if about.is_stable_build {
        let chan_title = loc.tr("Update channel", "更新通道", "更新通道");
        if let Some(ext_note) = &about.external_package_note {
            update_rows.push(setting_row(
                chan_title,
                Some(ext_note.clone()),
                text(if about.running_nightly {
                    loc.tr("Nightly", "每日构建", "每日建置")
                } else {
                    loc.tr("Stable", "稳定版", "穩定版")
                })
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .into_element(),
                false,
                is_highlighted(chan_title, signals),
                theme,
            ));
        } else {
            let cur_pref =
                snap.desktop_behavior
                    .update_channel
                    .unwrap_or(if about.running_nightly {
                        UpdateChannelPreference::Nightly
                    } else {
                        UpdateChannelPreference::Stable
                    });
            let cur_idx = match cur_pref {
                UpdateChannelPreference::Stable => 0,
                UpdateChannelPreference::Nightly => 1,
            };
            let chan_desc = if about.running_nightly
                && snap.desktop_behavior.update_channel == Some(UpdateChannelPreference::Stable)
            {
                loc.tr(
                    "Staying on Nightly until the next Stable release is newer than this build. Switching channels will not downgrade.",
                    "已切回稳定版通道；下一个高于当前版本的正式版发布后将自动切换，不会降级。",
                    "已切回穩定版通道；下一個高於目前版本的正式版發布後將自動切換，不會降級。",
                )
            } else if cur_idx == 1 {
                loc.tr(
                    "Daily builds from main. May contain unfinished work and breaking changes.",
                    "来自主分支的每日构建，可能包含未完成的功能或破坏性变更。",
                    "來自主分支的每日建置，可能包含未完成的功能或破壞性變更。",
                )
            } else {
                loc.tr(
                    "Recommended signed releases.",
                    "推荐的已签名稳定发行版。",
                    "推薦的已簽署穩定發行版。",
                )
            };

            let b_chan = bridge.clone();
            let nightly_confirm = signals.nightly_confirm_open.get();

            let mut chan_block = view().w_full().flex_col().gap(px(10.0)).child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.5))
                            .flex_1()
                            .min_w(px(180.0))
                            .child(
                                text(chan_title)
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(
                                text(chan_desc)
                                    .text_size(px(11.5))
                                    .line_height(px(16.5))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(segmented_control(
                        vec![
                            SegmentItem::text(loc.tr("Stable", "稳定版", "穩定版")),
                            SegmentItem::text(loc.tr("Nightly", "每日构建", "每日建置")),
                        ],
                        cur_idx,
                        true,
                        30.0,
                        false,
                        theme,
                        move |idx| {
                            if idx == 1 {
                                if cur_idx != 1 {
                                    signals.nightly_confirm_open.set(true);
                                }
                            } else {
                                signals.nightly_confirm_open.set(false);
                                b_chan.send(SettingsCommand::SetUpdateChannel(
                                    UpdateChannelPreference::Stable,
                                ));
                            }
                        },
                    )),
            );

            if nightly_confirm {
                let b_yes = bridge.clone();
                chan_block = chan_block.child(inline_confirm_strip(
                    loc.tr(
                        "Nightly builds ship daily from main and may change the local database schema. Vibex backs up your SQLite database before upgrading, and returning to Stable waits for a newer Stable release.",
                        "Nightly 为主分支每日构建，可能引入本地数据库结构变更。升级前 Vibex 会自动备份 SQLite 数据库；之后切回稳定版时，会等待版本号高于当前构建的正式版发布后再切换。",
                        "Nightly 為主分支每日建置，可能引入本機資料庫結構變更。升級前 Vibex 會自動備份 SQLite 資料庫；之後切回穩定版時，會等待版本號高於目前建置的正式版發布後再切換。",
                    ),
                    loc.tr("Switch to Nightly", "确认切换到 Nightly", "確認切換到 Nightly"),
                    loc.tr("Cancel", "取消", "取消"),
                    false,
                    theme,
                    move || {
                        signals.nightly_confirm_open.set(false);
                        b_yes.send(SettingsCommand::SetUpdateChannel(
                            UpdateChannelPreference::Nightly,
                        ));
                    },
                    move || signals.nightly_confirm_open.set(false),
                ));
            }

            update_rows.push(card_block(
                chan_block.into_element(),
                is_highlighted(chan_title, signals),
                theme,
            ));
        }
    }

    // Automatic updates
    {
        let title = loc.tr("Automatic updates", "自动更新", "自動更新");
        let cur = snap.desktop_behavior.auto_update;
        let b = bridge.clone();
        update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Download a signed release as soon as it is found. Install it now, or let Vibex install it when you quit.",
                    "发现已签名的新版本后立即下载；可立即安装，或在退出应用时自动安装。",
                    "發現已簽署的新版本後立即下載；可立即安裝，或在結束應用程式時自動安裝。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetAutoUpdate(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // Update prompts
    {
        let title = loc.tr("Update prompts", "更新提示", "更新提示");
        let cur = snap.desktop_behavior.show_update_prompts;
        let b = bridge.clone();
        update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Show the title-bar update button and update panel. Background security checks remain enabled.",
                    "显示标题栏更新按钮和更新浮层；后台安全检查始终保持启用。",
                    "顯示標題列更新按鈕與更新浮層；背景安全檢查始終保持啟用。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetShowUpdatePrompts(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // What's new after updates
    {
        let title = loc.tr(
            "What's new after updates",
            "更新后显示新功能提示",
            "更新後顯示新功能提示",
        );
        let cur = about.show_whats_new_after_update;
        let b = bridge.clone();
        update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Show a concise highlight summary on first launch after stable updates.",
                    "在稳定版更新后首次打开时展示精简新功能亮点与使用提示。",
                    "在穩定版更新後首次開啟時顯示精簡新功能亮點與使用提示。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetShowWhatsNewAfterUpdate(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // What's new highlights (in-app dialog)
    if about.has_whats_new_entries {
        let title = loc.tr("What's new", "更新亮点", "更新亮點");
        let b = bridge.clone();
        update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Review bundled feature highlights and tips for recent releases.",
                    "随时回顾近期版本的内置新功能亮点与提示。",
                    "隨時回顧近期版本的內建新功能亮點與提示。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("View", "查看", "檢視"),
                Some(icons::sparkles()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenWhatsNew),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // Release notes
    {
        let title = loc.tr("Release notes", "发行说明", "發行說明");
        let b = bridge.clone();
        let url = about.release_notes_url.clone();
        update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Review changes for published releases.",
                    "查看已发布版本的变更。",
                    "檢視已發行版本的變更。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Open", "打开", "開啟"),
                Some(icons::external_link()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenExternalUrl(url.clone())),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Software update", "软件更新", "軟體更新")),
        None,
        None,
        update_rows,
        theme,
    ));

    // -----------------------------------------------------------------------
    // Group 1b: Managed Agent updates (Desktop-only)
    // -----------------------------------------------------------------------
    let agent_cfg = &snap.desktop_behavior.agent_updates;
    let agent_card_title = loc.tr("Agent updates", "Agent 更新", "Agent 更新");
    let mut agent_update_rows: Vec<AnyElement> = Vec::new();

    {
        let (agent_badge_label, agent_badge_color) = if !about.agent_updates_local_available {
            (
                loc.tr("Unavailable", "不可用", "不可用").to_string(),
                theme.fg_muted,
            )
        } else if about.agent_updates_checking {
            (
                loc.tr("Checking", "正在检查", "正在檢查").to_string(),
                theme.primary,
            )
        } else if about.agent_updates_actionable_count > 0 {
            let count = about.agent_updates_actionable_count;
            let label = match loc {
                SettingsLocale::ZhCn => format!("{count} 个可更新"),
                SettingsLocale::ZhTw => format!("{count} 個可更新"),
                _ => format!("{count} available"),
            };
            (label, theme.success)
        } else if about.agent_updates_managed_count == 0 {
            (
                loc.tr("No managed Agents", "暂无托管 Agent", "暫無託管 Agent")
                    .to_string(),
                theme.fg_muted,
            )
        } else {
            (
                loc.tr("Up to date", "已是最新", "已是最新").to_string(),
                theme.fg_muted,
            )
        };

        let last_checked_text =
            format_relative_checked_at(about.agent_updates_last_checked_at_ms, snap.now_ms, loc);
        let scope_note = if !about.agent_updates_local_available {
            loc.tr(
                "Managed Agent update checks are unavailable on this runtime.",
                "当前运行时暂不支持托管 Agent 更新检查。",
                "目前執行階段暫不支援託管 Agent 更新檢查。",
            )
            .to_string()
        } else if let Some(host) = snap.remote_authority_label.as_deref() {
            if about.agent_updates_managed_count > 0 {
                let count = about.agent_updates_managed_count;
                match loc {
                    SettingsLocale::ZhCn => {
                        format!("{last_checked_text} · {host} 上 {count} 个 Vibex 托管 Agent")
                    }
                    SettingsLocale::ZhTw => {
                        format!("{last_checked_text} · {host} 上 {count} 個 Vibex 託管 Agent")
                    }
                    _ => {
                        format!("{last_checked_text} · {count} Vibex-managed on {host}")
                    }
                }
            } else {
                match loc {
                    SettingsLocale::ZhCn => {
                        format!("{last_checked_text} · 仅检查 {host} 上 Vibex 托管安装的 Agent")
                    }
                    SettingsLocale::ZhTw => {
                        format!("{last_checked_text} · 僅檢查 {host} 上 Vibex 託管安裝的 Agent")
                    }
                    _ => {
                        format!("{last_checked_text} · Vibex-managed Agents on {host} only")
                    }
                }
            }
        } else if about.agent_updates_managed_count > 0 {
            let count = about.agent_updates_managed_count;
            match loc {
                SettingsLocale::ZhCn => {
                    format!("{last_checked_text} · 仅检查 {count} 个 Vibex 托管 Agent")
                }
                SettingsLocale::ZhTw => {
                    format!("{last_checked_text} · 僅檢查 {count} 個 Vibex 託管 Agent")
                }
                _ => {
                    format!("{last_checked_text} · {count} Vibex-managed only")
                }
            }
        } else {
            match loc {
                SettingsLocale::ZhCn => {
                    format!("{last_checked_text} · 仅检查 Vibex 托管安装的 Agent")
                }
                SettingsLocale::ZhTw => {
                    format!("{last_checked_text} · 僅檢查 Vibex 託管安裝的 Agent")
                }
                _ => {
                    format!("{last_checked_text} · Vibex-managed Agents only")
                }
            }
        };

        let b_check = bridge.clone();
        let summary_block = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(12.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(3.0))
                    .flex_1()
                    .min_w(px(200.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                text(agent_card_title)
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(status_badge(agent_badge_label, agent_badge_color)),
                    )
                    .child(
                        text(scope_note)
                            .text_size(px(11.5))
                            .line_height(px(16.5))
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(secondary_btn(
                loc.tr("Check now", "立即检查", "立即檢查"),
                Some(icons::refresh()),
                !about.agent_updates_local_available || about.agent_updates_checking,
                false,
                28.0,
                theme,
                move || b_check.send(SettingsCommand::CheckAgentUpdatesNow),
            ));

        agent_update_rows.push(card_block(
            summary_block.into_element(),
            is_highlighted(agent_card_title, signals),
            theme,
        ));
    }

    // Automatic update checks
    {
        let title = loc.tr("Automatic update checks", "自动检查更新", "自動檢查更新");
        let cur = agent_cfg.auto_check_enabled;
        let b = bridge.clone();
        agent_update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Periodically check Vibex-managed Agents in the background. Externally installed CLIs on PATH are never modified.",
                    "定期在后台检查 Vibex 托管安装的 Agent 更新，不会改动本机 PATH 中的外部 CLI。",
                    "定期在背景檢查 Vibex 託管安裝的 Agent 更新，不會更動本機 PATH 中的外部 CLI。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetAgentUpdatesAutoCheck(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // Check frequency
    {
        let title = loc.tr("Check frequency", "检查频率", "檢查頻率");
        let cur = agent_cfg.check_interval;
        let selected_label = agent_check_interval_label(cur, loc);
        let options = AgentUpdateCheckInterval::ALL
            .into_iter()
            .map(|interval| {
                DropdownOption::new(interval.as_str(), agent_check_interval_label(interval, loc))
            })
            .collect::<Vec<_>>();
        let b = bridge.clone();
        agent_update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "How often Vibex checks the ACP Registry and release channels for managed Agents.",
                    "设置检查托管 Agent 新版本的时间间隔。",
                    "設定檢查託管 Agent 新版本的時間間隔。",
                )
                .to_string(),
            ),
            select_dropdown(
                "agent-update-check-interval",
                selected_label,
                cur.as_str(),
                options,
                false,
                !agent_cfg.auto_check_enabled,
                168.0,
                signals.open_dropdown,
                signals.dropdown_search,
                loc,
                theme,
                move |key| {
                    b.send(SettingsCommand::SetAgentUpdatesCheckInterval(
                        AgentUpdateCheckInterval::from_key(&key),
                    ));
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // Update prompts
    {
        let title = loc.tr("Update prompts", "更新提示", "更新提示");
        let cur = agent_cfg.show_update_prompts;
        let b = bridge.clone();
        agent_update_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Show pending managed Agent updates in the title-bar update panel and sidebar badge.",
                    "在标题栏更新面板和侧边栏角标中显示可用的托管 Agent 更新。",
                    "在標題列更新面板與側邊欄角標中顯示可用的託管 Agent 更新。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetAgentUpdatesShowPrompts(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // System notifications
    {
        let title = loc.tr("System notifications", "系统通知", "系統通知");
        let global_notifications = snap.desktop_behavior.notifications_enabled;
        let cur = agent_cfg.notify_os_enabled;
        let b = bridge.clone();
        let desc = if global_notifications {
            loc.tr(
                "Send one aggregated desktop notification when Vibex is in the background and new managed Agent versions are found.",
                "当 Vibex 处于后台且发现新的托管 Agent 版本时，发送一条聚合系统通知。",
                "當 Vibex 處於背景且發現新的託管 Agent 版本時，發送一則彙總系統通知。",
            )
        } else {
            loc.tr(
                "Turn on System notifications in General to receive background desktop alerts for Agent updates.",
                "请先在「通用」中开启系统通知，以在后台接收托管 Agent 更新提醒。",
                "請先在「一般」中開啟系統通知，以在背景接收託管 Agent 更新提醒。",
            )
        };
        agent_update_rows.push(setting_row(
            title,
            Some(desc.to_string()),
            toggle_switch(
                cur && global_notifications,
                !global_notifications,
                theme,
                move || {
                    b.send(SettingsCommand::SetAgentUpdatesNotifyOs(!cur));
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    // Automatic updates policy
    {
        let title = loc.tr("Agent automatic updates", "自动更新策略", "自動更新策略");
        let cur_mode = agent_cfg.auto_update_mode;
        let cur_idx = match cur_mode {
            AgentAutoUpdateMode::Off => 0,
            AgentAutoUpdateMode::VerifiedOnly => 1,
            AgentAutoUpdateMode::Latest => 2,
        };
        let mode_desc = match cur_mode {
            AgentAutoUpdateMode::Off => loc.tr(
                "Notify only. Managed Agents are updated only when you click Update.",
                "仅通知提醒，仅在你手动点击「更新」时安装托管 Agent 新版本。",
                "僅通知提醒，僅在你手動點擊「更新」時安裝託管 Agent 新版本。",
            ),
            AgentAutoUpdateMode::VerifiedOnly => loc.tr(
                "Automatically upgrade idle managed Agents up to Vibex's verified version pin. Active sessions are never interrupted.",
                "当托管 Agent 无活跃会话时自动升级到 Vibex 已验证兼容版本；运行中的会话不会被中断。",
                "當託管 Agent 無使用中工作階段時自動升級到 Vibex 已驗證相容版本；執行中的工作階段不會被中斷。",
            ),
            AgentAutoUpdateMode::Latest => loc.tr(
                "Automatically upgrade idle managed Agents to the latest upstream release. Active sessions are never interrupted and rollback stays available.",
                "当托管 Agent 无活跃会话时自动升级到上游最新版；运行中的会话不会被中断，随时可一键回滚到已验证版本。",
                "當託管 Agent 無使用中工作階段時自動升級到上游最新版；執行中的工作階段不會被中斷，隨時可一鍵還原到已驗證版本。",
            ),
        };
        let b = bridge.clone();
        let mode_block = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(12.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(2.5))
                    .flex_1()
                    .min_w(px(180.0))
                    .child(
                        text(title)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(mode_desc)
                            .text_size(px(11.5))
                            .line_height(px(16.5))
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(segmented_control(
                vec![
                    SegmentItem::text(loc.tr("Notify only", "仅通知", "僅通知")),
                    SegmentItem::text(loc.tr("Verified", "已验证", "已驗證")),
                    SegmentItem::text(loc.tr("Latest", "最新版", "最新版")),
                ],
                cur_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let next = match idx {
                        1 => AgentAutoUpdateMode::VerifiedOnly,
                        2 => AgentAutoUpdateMode::Latest,
                        _ => AgentAutoUpdateMode::Off,
                    };
                    b.send(SettingsCommand::SetAgentUpdatesAutoMode(next));
                },
            ));
        agent_update_rows.push(card_block(
            mode_block.into_element(),
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(agent_card_title),
        None,
        None,
        agent_update_rows,
        theme,
    ));

    // -----------------------------------------------------------------------
    // Group 2: Contact & feedback
    // -----------------------------------------------------------------------
    let mut contact_rows: Vec<AnyElement> = Vec::new();
    {
        let title = loc.tr("Issues & feedback", "问题与反馈", "問題與意見回饋");
        let b_issue = bridge.clone();
        let issues_url = about.issues_url.clone();
        let b_feature = bridge.clone();
        let feature_request_url = about.feature_request_url.clone();
        contact_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Report bugs on GitHub Issues or share feature requests in GitHub Discussions.",
                    "在 GitHub Issues 报告问题，或在社区讨论中提出功能建议。",
                    "在 GitHub Issues 回報問題，或在社群討論中提出功能建議。",
                )
                .to_string(),
            ),
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(secondary_btn(
                    loc.tr("Report issue", "报告问题", "回報問題"),
                    Some(icons::external_link()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || b_issue.send(SettingsCommand::OpenExternalUrl(issues_url.clone())),
                ))
                .child(secondary_btn(
                    loc.tr("Feature request", "功能建议", "功能建議"),
                    Some(icons::external_link()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || {
                        b_feature.send(SettingsCommand::OpenExternalUrl(
                            feature_request_url.clone(),
                        ))
                    },
                ))
                .into_element(),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Contact us", "联系我们", "聯絡我們");
        let b_disc = bridge.clone();
        let disc_url = about.discussions_url.clone();
        let b_web = bridge.clone();
        let web_url = about.website_url.clone();
        let b_docs = bridge.clone();
        let docs_url = about.docs_url.clone();

        contact_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Reach the Vibex team and community through GitHub Discussions, the website, or docs.",
                    "通过社区讨论、官网或文档联系 Vibex 团队并获取帮助。",
                    "透過社群討論、官網或文件聯絡 Vibex 團隊並取得協助。",
                )
                .to_string(),
            ),
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(secondary_btn(
                    loc.tr("Discussions", "社区讨论", "社群討論"),
                    Some(icons::external_link()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || b_disc.send(SettingsCommand::OpenExternalUrl(disc_url.clone())),
                ))
                .child(secondary_btn(
                    loc.tr("Website", "官网", "官網"),
                    Some(icons::globe()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || b_web.send(SettingsCommand::OpenExternalUrl(web_url.clone())),
                ))
                .child(secondary_btn(
                    loc.tr("Docs", "文档", "文件"),
                    Some(icons::book_open()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || b_docs.send(SettingsCommand::OpenExternalUrl(docs_url.clone())),
                ))
                .into_element(),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Contact & feedback", "联系与反馈", "聯絡與意見回饋")),
        None,
        None,
        contact_rows,
        theme,
    ));

    // -----------------------------------------------------------------------
    // Group 3: Version information
    // -----------------------------------------------------------------------
    let mut version_rows: Vec<AnyElement> = Vec::new();
    {
        let title = loc.tr("Version", "版本", "版本");
        version_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Installed Vibex desktop version and release channel.",
                    "已安装的 Vibex 桌面版本和发布通道。",
                    "已安裝的 Vibex 桌面版本與發行通道。",
                )
                .to_string(),
            ),
            muted_pill(format!("{raw_version} · {channel_label}"), true, theme).into_element(),
            false,
            is_highlighted(title, signals)
                || is_highlighted(
                    loc.tr("About & feedback", "关于与反馈", "關於與回饋"),
                    signals,
                ),
            theme,
        ));
    }
    {
        let title = loc.tr("Platform", "平台", "平台");
        version_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Current operating system and architecture.",
                    "当前操作系统和架构。",
                    "目前作業系統與架構。",
                )
                .to_string(),
            ),
            muted_pill(about.platform_summary.clone(), true, theme).into_element(),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Environment summary", "环境摘要", "環境摘要");
        let b = bridge.clone();
        let env_copy = about.environment_summary.clone();
        let notice = loc
            .tr("Environment copied", "已复制环境摘要", "已複製環境摘要")
            .to_string();
        version_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Copy a non-secret summary for support.",
                    "复制不包含密钥的支持摘要。",
                    "複製不包含密鑰的支援摘要。",
                )
                .to_string(),
            ),
            secondary_btn(
                loc.tr("Copy", "复制", "複製"),
                Some(icons::copy()),
                false,
                true,
                28.0,
                theme,
                move || {
                    b.send(SettingsCommand::CopyToClipboard {
                        text: env_copy.clone(),
                        notice: Some(notice.clone()),
                    });
                },
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Version information", "版本信息", "版本資訊")),
        None,
        None,
        version_rows,
        theme,
    ));

    // -----------------------------------------------------------------------
    // Group 4: Open source
    // -----------------------------------------------------------------------
    let mut oss_rows: Vec<AnyElement> = Vec::new();
    {
        let title = loc.tr("License", "许可证", "授權條款");
        let b = bridge.clone();
        let lic_url = about.license_url.clone();
        oss_rows.push(setting_row(
            title,
            Some("AGPL-3.0-or-later".to_string()),
            secondary_btn(
                loc.tr("Open", "打开", "開啟"),
                Some(icons::external_link()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenExternalUrl(lic_url.clone())),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Source code", "源代码", "原始碼");
        let b = bridge.clone();
        let src_url = about.source_url.clone();
        oss_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Vibex is open source.",
                    "Vibex 是开源项目。",
                    "Vibex 是開源專案。",
                )
                .to_string(),
            ),
            secondary_btn(
                "GitHub",
                Some(icons::external_link()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenExternalUrl(src_url.clone())),
            ),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }

    stack = stack.child(settings_card(
        Some(loc.tr("Open source", "开源", "開源")),
        None,
        None,
        oss_rows,
        theme,
    ));

    stack.into_element()
}

fn agent_check_interval_label(
    interval: AgentUpdateCheckInterval,
    loc: SettingsLocale,
) -> &'static str {
    match interval {
        AgentUpdateCheckInterval::Every6Hours => loc.tr("Every 6 hours", "每 6 小时", "每 6 小時"),
        AgentUpdateCheckInterval::Every12Hours => {
            loc.tr("Every 12 hours", "每 12 小时", "每 12 小時")
        }
        AgentUpdateCheckInterval::Daily => loc.tr("Daily", "每天", "每天"),
        AgentUpdateCheckInterval::Weekly => loc.tr("Weekly", "每周", "每週"),
    }
}

fn format_relative_checked_at(
    last_checked_at_ms: Option<i64>,
    now_ms: i64,
    loc: SettingsLocale,
) -> String {
    let Some(checked_ms) = last_checked_at_ms else {
        return loc.tr("Never checked", "尚未检查", "尚未檢查").to_string();
    };
    let elapsed_secs = now_ms.saturating_sub(checked_ms).max(0) / 1_000;
    if elapsed_secs < 60 {
        return loc
            .tr("Checked just now", "刚刚检查", "剛才檢查")
            .to_string();
    }
    let elapsed_mins = elapsed_secs / 60;
    if elapsed_mins < 60 {
        return match loc {
            SettingsLocale::ZhCn => format!("上次检查：{elapsed_mins} 分钟前"),
            SettingsLocale::ZhTw => format!("上次檢查：{elapsed_mins} 分鐘前"),
            _ => format!("Last checked {elapsed_mins}m ago"),
        };
    }
    let elapsed_hours = elapsed_mins / 60;
    if elapsed_hours < 24 {
        return match loc {
            SettingsLocale::ZhCn => format!("上次检查：{elapsed_hours} 小时前"),
            SettingsLocale::ZhTw => format!("上次檢查：{elapsed_hours} 小時前"),
            _ => format!("Last checked {elapsed_hours}h ago"),
        };
    }
    let elapsed_days = elapsed_hours / 24;
    match loc {
        SettingsLocale::ZhCn => format!("上次检查：{elapsed_days} 天前"),
        SettingsLocale::ZhTw => format!("上次檢查：{elapsed_days} 天前"),
        _ => format!("Last checked {elapsed_days}d ago"),
    }
}
