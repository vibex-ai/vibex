//! Data & Diagnostics, Developer, and About section renderers.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_desktop_model::UpdateChannelPreference;

use crate::bridge::{
    AboutUpdatePhase, SettingsBridge, SettingsCommand, SettingsSnapshot, StorageUsageSnapshot,
};
use crate::controls::{
    SegmentItem, callout_banner, card_block, danger_btn, format_bytes, ghost_btn,
    inline_confirm_strip, markdown_view, muted_pill, secondary_btn, segmented_control, setting_row,
    settings_card, status_badge, toggle_switch,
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

    let storage_body = match &snap.storage_usage {
        StorageUsageSnapshot::Unloaded | StorageUsageSnapshot::Loading => text(loc.tr(
            "Calculating local storage usage…",
            "正在统计本地存储占用…",
            "正在統計本機儲存空間占用…",
        ))
        .text_size(px(12.0))
        .text_color(theme.fg_muted)
        .into_element(),
        StorageUsageSnapshot::Unavailable => callout_banner(
            icons::alert_triangle(),
            loc.tr(
                "Local storage breakdown is currently unavailable.",
                "当前无法读取本地存储空间统计。",
                "目前無法讀取本機儲存空間統計。",
            ),
            theme.warning,
            None,
            theme,
        ),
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

    stack = stack.child(settings_card(
        Some(loc.tr("Storage usage", "存储空间占用", "儲存空間占用")),
        Some(loc.tr(
            "Local disk space used by Vibex databases, sessions, terminal logs, attachments, and diagnostics.",
            "Vibex 数据库、会话记录、终端日志、附件和诊断文件在本地占用的磁盘空间。",
            "Vibex 資料庫、工作階段記錄、終端機日誌、附件與診斷檔案在本機占用的磁碟空間。",
        )),
        Some(refresh_btn),
        vec![card_block(
            storage_body,
            is_highlighted(
                loc.tr("Storage & data cleanup", "存储与数据清理", "儲存與資料清理"),
                signals,
            ) || is_highlighted(loc.tr("Storage usage", "存储空间占用", "儲存空間占用"), signals),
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
        data_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Remove stored session history and uploaded attachments from this device.",
                    "清除本机保存的会话历史与上传的附件文件。",
                    "清除本機儲存的工作階段歷史與上傳的附件檔案。",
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
            is_highlighted(title, signals)
                || is_highlighted(
                    loc.tr("Experimental features", "实验性功能", "實驗性功能"),
                    signals,
                ),
            theme,
        ));
    }
    {
        let title = loc.tr("Vibex Bot (Beta)", "Vibex Bot（Beta）", "Vibex Bot（Beta）");
        let cur = dev.vibex_bot_beta;
        let b = bridge.clone();
        exp_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Enable the experimental autonomous Vibex Bot workspace.",
                    "启用实验性自主助手 Vibex Bot 工作区。",
                    "啟用實驗性自主助手 Vibex Bot 工作區。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetVibexBotBeta(!cur));
            }),
            false,
            is_highlighted(title, signals),
            theme,
        ));
    }
    {
        let title = loc.tr("Repo Hub (Beta)", "仓库中心（Beta）", "倉庫中心（Beta）");
        let cur = dev.repo_hub_beta;
        let b = bridge.clone();
        exp_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Enable the experimental Repo Hub entry on desktop and mobile.",
                    "启用实验性仓库中心，在桌面端与移动端显示入口。",
                    "啟用實驗性倉庫中心，在桌面端與行動端顯示入口。",
                )
                .to_string(),
            ),
            toggle_switch(cur, false, theme, move || {
                b.send(SettingsCommand::SetRepoHubBeta(!cur));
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
    // Group 2: Contact & feedback
    // -----------------------------------------------------------------------
    let mut contact_rows: Vec<AnyElement> = Vec::new();
    {
        let title = loc.tr("Issues & feedback", "问题与反馈", "問題與意見回饋");
        let b = bridge.clone();
        let issues_url = about.issues_url.clone();
        contact_rows.push(setting_row(
            title,
            Some(
                loc.tr(
                    "Report bugs, request features, or browse open issues on GitHub.",
                    "提交 Bug、提出功能建议，或在 GitHub Issues 中查看已知问题。",
                    "回報錯誤、提出功能建議，或在 GitHub Issues 中查看已知問題。",
                )
                .to_string(),
            ),
            secondary_btn(
                "GitHub Issues",
                Some(icons::external_link()),
                false,
                true,
                28.0,
                theme,
                move || b.send(SettingsCommand::OpenExternalUrl(issues_url.clone())),
            ),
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
