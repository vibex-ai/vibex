//! Terminal, Browser, Computer, and Phone settings pages for the NSH Settings
//! surface. Strictly borderless tonal color-block design.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{BrowserCaptureQuality, ComputerApprovalPolicy};
use vibex_desktop_model::{
    BrowserLinkOpenMode, BrowserSearchEngine, BrowserStartPage, ComputerPanelMode,
    PhoneLivePreviewRoute, SpeechAcceleration, SpeechSttSource, TerminalOpenMode,
    TerminalWorkingDirectory,
};

use crate::{
    bridge::{
        ComputerReadinessKind, PairedPhoneDeviceRow, PhoneDeviceTone, PhoneDevicesStatus,
        SettingsBridge, SettingsCommand, SettingsLocale, SettingsSnapshot, SpeechModelRowSnapshot,
    },
    controls::{
        DropdownOption, SegmentItem, callout_banner, card_block, danger_btn, ghost_btn,
        icon_btn_with_tooltip, primary_btn, quiet_danger_btn, quiet_danger_icon_btn, secondary_btn,
        segmented_control, select_dropdown, setting_row, settings_card, status_badge, text_field,
        toggle_switch, toggle_switch_keyed,
    },
    icons,
    state::{ActiveSettingsModal, SettingsUiSignals},
    theme::SettingsTheme,
};

fn is_highlighted(signals: SettingsUiSignals, title: &str) -> bool {
    signals
        .highlighted_title
        .get()
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case(title))
}

// ---------------------------------------------------------------------------
// 8. Terminal
// ---------------------------------------------------------------------------

pub fn render_terminal_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let term = &snap.terminal;

    let open_idx = match term.open_mode {
        TerminalOpenMode::BottomPanel => 0,
        TerminalOpenMode::Composer => 1,
    };
    let b_open = bridge.clone();
    let term_title = locale.tr(
        "Terminal shell & behavior",
        "终端 Shell 与行为",
        "終端機 Shell 與行為",
    );
    let open_row = setting_row(
        locale.tr("Open terminal in", "终端打开位置", "終端機開啟位置"),
        Some(
            locale
                .tr(
                    "Open interactive terminals in the bottom panel or inline inside the Composer.",
                    "在底部面板中打开终端，或内联切换在输入框区域。",
                    "於底部面板開啟終端機，或內嵌切換於輸入框區域。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Bottom panel", "底部面板", "底部面板")),
                SegmentItem::text(locale.tr("Composer", "输入框区域", "輸入框區域")),
            ],
            open_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    TerminalOpenMode::BottomPanel
                } else {
                    TerminalOpenMode::Composer
                };
                b_open.send(SettingsCommand::SetTerminalOpenMode(mode));
            },
        ),
        stacked,
        is_highlighted(signals, term_title),
        theme,
    );

    let sys_label = locale.tr("System default", "系统默认", "系統預設");
    let mut shell_opts = vec![DropdownOption::new("", sys_label)];
    for (label, path) in snap.available_shells.iter() {
        shell_opts.push(DropdownOption {
            value: path.clone(),
            label: label.clone(),
            detail: Some(path.clone()),
        });
    }
    let current_shell = term.shell.as_deref().unwrap_or("");
    let current_shell_label = if current_shell.is_empty() {
        sys_label.to_string()
    } else {
        snap.available_shells
            .iter()
            .find(|(_, p)| p == current_shell)
            .map(|(l, _)| l.clone())
            .unwrap_or_else(|| current_shell.to_string())
    };
    let b_shell = bridge.clone();
    let cur_shell_for_modal = current_shell.to_string();
    let shell_row = setting_row(
        locale.tr("Default shell", "默认 Shell", "預設 Shell"),
        Some(
            locale
                .tr(
                    "Shell executable launched for new interactive terminals.",
                    "新建交互式终端时默认启动的 Shell 程序。",
                    "新增互動式終端機時預設啟動的 Shell 程式。",
                )
                .to_string(),
        ),
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(select_dropdown(
                "terminal-shell",
                current_shell_label,
                current_shell,
                shell_opts,
                false,
                false,
                190.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    b_shell.send(SettingsCommand::SetTerminalShell(
                        (!v.is_empty()).then_some(v),
                    ));
                },
            ))
            .child(secondary_btn(
                locale.tr("Custom", "自定义路径", "自訂路徑"),
                Some(icons::terminal()),
                false,
                true,
                32.0,
                theme,
                move || {
                    signals.custom_shell_draft.set(cur_shell_for_modal.clone());
                    signals.custom_shell_error.set(None);
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::CustomShell));
                },
            ))
            .into_element(),
        stacked,
        false,
        theme,
    );

    let wd_idx = match term.working_directory {
        TerminalWorkingDirectory::CurrentWorktree => 0,
        TerminalWorkingDirectory::ProjectRoot => 1,
        TerminalWorkingDirectory::CurrentFile => 2,
    };
    let b_wd = bridge.clone();
    let wd_row = setting_row(
        locale.tr("Working directory", "初始工作目录", "初始工作目錄"),
        Some(
            locale
                .tr(
                    "Directory new terminals start in when opened from a project.",
                    "从项目中新建终端时的默认起始目录。",
                    "從專案中新增終端機時的預設起始目錄。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Current worktree", "当前 Worktree", "目前 Worktree")),
                SegmentItem::text(locale.tr("Project root", "项目根目录", "專案根目錄")),
                SegmentItem::text(locale.tr("Current file", "当前文件目录", "目前檔案目錄")),
            ],
            wd_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let wd = match idx {
                    1 => TerminalWorkingDirectory::ProjectRoot,
                    2 => TerminalWorkingDirectory::CurrentFile,
                    _ => TerminalWorkingDirectory::CurrentWorktree,
                };
                b_wd.send(SettingsCommand::SetTerminalWorkingDirectory(wd));
            },
        ),
        stacked,
        false,
        theme,
    );

    settings_card(
        Some(locale.tr("Terminal", "终端", "終端機")),
        None,
        None,
        vec![open_row, shell_row, wd_row],
        theme,
    )
    .into_element()
}

// ---------------------------------------------------------------------------
// 9. Browser
// ---------------------------------------------------------------------------

pub fn render_browser_page(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    stacked_sig: Memo<bool>,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let start_is_custom =
        computed(move || snap_sig.get().browser.start_page == BrowserStartPage::Custom);
    let search_is_custom =
        computed(move || snap_sig.get().browser.search_engine == BrowserSearchEngine::Custom);

    let b_link_row = bridge.clone();
    let link_open_mode_row = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let link_idx = match snap.browser.link_open_mode {
            BrowserLinkOpenMode::EmbeddedBrowser => 0,
            BrowserLinkOpenMode::SystemDefault => 1,
        };
        let b_link = b_link_row.clone();
        let link_title = locale.tr("Open web links in", "网页链接打开方式", "網頁連結開啟方式");
        setting_row(
            link_title,
            Some(
                locale
                    .tr(
                        "Choose whether web links in conversations, previews, and terminals open in the embedded browser or your local default app.",
                        "设置对话、文档预览与终端中的网页链接使用内置浏览器打开，或交由本地默认应用打开。",
                        "設定對話、文件預覽與終端機中的網頁連結使用內建瀏覽器開啟，或交由本機預設應用程式開啟。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr(
                        "Embedded browser",
                        "内置浏览器",
                        "內建瀏覽器",
                    )),
                    SegmentItem::text(locale.tr(
                        "Local default app",
                        "本地默认应用",
                        "本機預設應用",
                    )),
                ],
                link_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let mode = if idx == 0 {
                        BrowserLinkOpenMode::EmbeddedBrowser
                    } else {
                        BrowserLinkOpenMode::SystemDefault
                    };
                    b_link.send(SettingsCommand::SetBrowserLinkOpenMode(mode));
                },
            ),
            stacked,
            is_highlighted(signals, link_title),
            theme,
        )
    })
    .into_element();

    let b_sp_row = bridge.clone();
    let start_page_row = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let br = &snap.browser;
        let start_opts = vec![
            DropdownOption::new("google", "Google"),
            DropdownOption::new("bing", "Bing"),
            DropdownOption::new("baidu", "Baidu"),
            DropdownOption::new("custom", locale.tr("Custom", "自定义", "自訂")),
        ];
        let start_label = match br.start_page {
            BrowserStartPage::Google => "Google",
            BrowserStartPage::Bing => "Bing",
            BrowserStartPage::Baidu => "Baidu",
            BrowserStartPage::Custom => locale.tr("Custom", "自定义", "自訂"),
        };
        let b_sp = b_sp_row.clone();
        let sp_title = locale.tr("Start page", "起始页", "起始頁");
        setting_row(
            sp_title,
            Some(
                locale
                    .tr(
                        "Default web page opened for every new embedded browser tab.",
                        "新建内置浏览器标签页时默认打开的网页。",
                        "新增內建瀏覽器分頁時預設開啟的網頁。",
                    )
                    .to_string(),
            ),
            select_dropdown(
                "browser-start-page",
                start_label,
                br.start_page.storage_value(),
                start_opts,
                false,
                false,
                170.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    if let Some(sp) = BrowserStartPage::from_storage_value(&v) {
                        b_sp.send(SettingsCommand::SetBrowserStartPage(sp));
                    }
                },
            ),
            stacked,
            is_highlighted(signals, sp_title),
            theme,
        )
    })
    .into_element();

    let b_sp_url_outer = bridge.clone();
    let start_custom_block = dynamic(move || {
        if !start_is_custom.get() {
            return view().into_element();
        }
        let b_sp_url = b_sp_url_outer.clone();
        let warning = dynamic(move || {
            let draft = signals.browser_start_url_draft.get();
            let valid = vibex_desktop_model::browser_start_page_is_usable(&draft);
            if !draft.trim().is_empty() && !valid {
                text(locale.tr(
                    "Enter a valid http:// or https:// URL; otherwise Google is used as fallback.",
                    "请输入有效的 http:// 或 https:// 地址，否则将回退到默认起始页。",
                    "請輸入有效的 http:// 或 https:// 網址，否則將回退至預設起始頁。",
                ))
                .text_size(px(11.0))
                .text_color(theme.warning)
                .into_element()
            } else {
                view().into_element()
            }
        });
        card_block(
            view()
                .flex_col()
                .w_full()
                .gap(px(6.0))
                .child(text_field(
                    move || signals.browser_start_url_draft.get(),
                    "https://example.com/",
                    true,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        signals.browser_start_url_draft.set(v.clone());
                        b_sp_url.send(SettingsCommand::SetBrowserStartPageUrl(v));
                    },
                ))
                .child(warning)
                .into_element(),
            false,
            theme,
        )
    })
    .into_element();

    let b_se_row = bridge.clone();
    let search_engine_row = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let br = &snap.browser;
        let engine_opts = vec![
            DropdownOption::new("google", "Google"),
            DropdownOption::new("bing", "Bing"),
            DropdownOption::new("baidu", "Baidu"),
            DropdownOption::new("duck_duck_go", "DuckDuckGo"),
            DropdownOption::new("custom", locale.tr("Custom", "自定义", "自訂")),
        ];
        let engine_label = match br.search_engine {
            BrowserSearchEngine::Google => "Google",
            BrowserSearchEngine::Bing => "Bing",
            BrowserSearchEngine::Baidu => "Baidu",
            BrowserSearchEngine::DuckDuckGo => "DuckDuckGo",
            BrowserSearchEngine::Custom => locale.tr("Custom", "自定义", "自訂"),
        };
        let b_se = b_se_row.clone();
        let se_title = locale.tr("Search engine", "搜索引擎", "搜尋引擎");
        setting_row(
            se_title,
            Some(
                locale
                    .tr(
                        "Search engine used when typing keywords into the address bar.",
                        "在浏览器地址栏输入关键词搜索时使用的引擎。",
                        "於瀏覽器網址列輸入關鍵字搜尋時使用的引擎。",
                    )
                    .to_string(),
            ),
            select_dropdown(
                "browser-search-engine",
                engine_label,
                br.search_engine.storage_value(),
                engine_opts,
                false,
                false,
                170.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    if let Some(se) = BrowserSearchEngine::from_storage_value(&v) {
                        b_se.send(SettingsCommand::SetBrowserSearchEngine(se));
                    }
                },
            ),
            stacked,
            is_highlighted(signals, se_title),
            theme,
        )
    })
    .into_element();

    let b_se_url_outer = bridge.clone();
    let search_custom_block = dynamic(move || {
        if !search_is_custom.get() {
            return view().into_element();
        }
        let b_se_url = b_se_url_outer.clone();
        let warning = dynamic(move || {
            let draft = signals.browser_search_url_draft.get();
            let valid = vibex_desktop_model::browser_search_url_is_usable(&draft);
            if !draft.trim().is_empty() && !valid {
                text(locale.tr(
                    "Custom search URL must be http(s):// and include `{query}`.",
                    "自定义搜索模板必须是 http(s):// 链接且包含 `{query}` 占位符。",
                    "自訂搜尋範本必須為 http(s):// 連結且包含 `{query}` 預留位置。",
                ))
                .text_size(px(11.0))
                .text_color(theme.warning)
                .into_element()
            } else {
                view().into_element()
            }
        });
        card_block(
            view()
                .flex_col()
                .w_full()
                .gap(px(6.0))
                .child(text_field(
                    move || signals.browser_search_url_draft.get(),
                    "https://example.com/search?q={query}",
                    true,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        signals.browser_search_url_draft.set(v.clone());
                        b_se_url.send(SettingsCommand::SetBrowserSearchEngineUrl(v));
                    },
                ))
                .child(warning)
                .into_element(),
            false,
            theme,
        )
    })
    .into_element();

    let nav_card = settings_card(
        Some(locale.tr("Navigation", "导航与搜索", "導覽與搜尋")),
        None,
        None,
        vec![
            link_open_mode_row,
            start_page_row,
            start_custom_block,
            search_engine_row,
            search_custom_block,
        ],
        theme,
    );

    let b_data = bridge.clone();
    let data_card = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let br = &snap.browser;
        let meta = &snap.browser_meta;

        let lossless = br.capture_quality == BrowserCaptureQuality::High;
        let b_lossless = b_data.clone();
        let downloads = br.downloads_enabled;
        let b_dl = b_data.clone();
        let b_scan = b_data.clone();
        let site_data_disabled = meta.remote_runtime_degraded || meta.importing || meta.clearing;

        let mut data_rows = vec![
            setting_row(
                locale.tr("Lossless frames", "无损画面传输", "無損畫面傳輸"),
                Some(
                    locale
                        .tr(
                            "Use lossless PNG frames when HD mode is enabled (higher bandwidth).",
                            "开启高清模式时使用无损画面帧（占用更多带宽）。",
                            "開啟高畫質模式時使用無損畫面幀（佔用較多頻寬）。",
                        )
                        .to_string(),
                ),
                toggle_switch(lossless, false, theme, move || {
                    let next = if lossless {
                        BrowserCaptureQuality::Standard
                    } else {
                        BrowserCaptureQuality::High
                    };
                    b_lossless.send(SettingsCommand::SetBrowserCaptureQuality(next));
                }),
                stacked,
                is_highlighted(
                    signals,
                    locale.tr("Lossless frames", "无损画面传输", "無損畫面傳輸"),
                ),
                theme,
            ),
            setting_row(
                locale.tr("Allow downloads", "允许网页下载", "允許網頁下載"),
                Some(
                    locale
                        .tr(
                            "Allow pages in the embedded browser to save files to the runtime download directory.",
                            "允许内置浏览器中的网页向运行时下载目录写入文件。",
                            "允許內建瀏覽器中的網頁向執行階段下載目錄寫入檔案。",
                        )
                        .to_string(),
                ),
                toggle_switch(downloads, false, theme, move || {
                    b_dl.send(SettingsCommand::SetBrowserDownloadsEnabled(!downloads));
                }),
                stacked,
                is_highlighted(
                    signals,
                    locale.tr("Allow downloads", "允许网页下载", "允許網頁下載"),
                ),
                theme,
            ),
        ];

        if meta.remote_runtime_degraded {
            data_rows.push(card_block(
                callout_banner(
                    icons::info(),
                    locale.tr(
                        "This remote runtime does not support Remote v2 browser streaming or remote profile import. Upgrade the remote instance to enable it.",
                        "当前远程运行时版本不支持 Remote v2 浏览器画面与配置导入。请升级远程实例以启用。",
                        "目前遠端執行階段版本不支援 Remote v2 瀏覽器畫面與設定匯入。請升級遠端執行個體以啟用。",
                    ),
                    theme.info,
                    None,
                    theme,
                ),
                false,
                theme,
            ));
        }

        let import_row_title = locale.tr(
            "Import browser login state",
            "导入浏览器登录态",
            "匯入瀏覽器登入狀態",
        );
        data_rows.push(setting_row(
            import_row_title,
            Some(
                locale
                    .tr(
                        "Copy cookies and site logins from a local Chrome, Edge, or Brave profile.",
                        "从本机 Chrome、Edge 或 Brave 配置文件导入 Cookie 与站点登录状态。",
                        "從本機 Chrome、Edge 或 Brave 設定檔匯入 Cookie 與網站登入狀態。",
                    )
                    .to_string(),
            ),
            secondary_btn(
                locale.tr("Import profile", "导入配置文件", "匯入設定檔"),
                Some(icons::download()),
                site_data_disabled,
                true,
                30.0,
                theme,
                move || {
                    signals.browser_import_choice.set(None);
                    b_scan.send(SettingsCommand::ScanBrowserProfiles);
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::BrowserProfileImport));
                },
            ),
            stacked,
            is_highlighted(signals, import_row_title)
                || is_highlighted(
                    signals,
                    locale.tr(
                        "Browser login state & data",
                        "浏览器登录态与数据",
                        "瀏覽器登入狀態與資料",
                    ),
                ),
            theme,
        ));

        let clear_row_title = locale.tr("Clear browser data", "清除浏览器数据", "清除瀏覽器資料");
        data_rows.push(setting_row(
            clear_row_title,
            Some(
                locale
                    .tr(
                        "Delete cookies, cache, and local storage stored by the embedded browser.",
                        "清除内置浏览器中保存的 Cookie、缓存与站点存储数据。",
                        "清除內建瀏覽器中儲存的 Cookie、快取與網站儲存資料。",
                    )
                    .to_string(),
            ),
            danger_btn(
                if meta.clearing {
                    locale.tr("Clearing", "清理中", "清理中")
                } else {
                    locale.tr("Clear data", "清除数据", "清除資料")
                },
                Some(icons::trash()),
                false,
                site_data_disabled,
                30.0,
                theme,
                move || {
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::ConfirmClearBrowserData));
                },
            ),
            stacked,
            is_highlighted(signals, clear_row_title),
            theme,
        ));

        if meta.importing || meta.clearing {
            data_rows.push(card_block(
                callout_banner(
                    icons::refresh(),
                    if meta.importing {
                        locale.tr(
                            "Importing login state. A large profile can take a few minutes, so keep this window open.",
                            "正在导入登录状态。配置较大时可能需要几分钟，请保持窗口打开。",
                            "正在匯入登入狀態。設定檔較大時可能需要幾分鐘，請保持視窗開啟。",
                        )
                    } else {
                        locale.tr(
                            "Clearing the browser profile…",
                            "正在清除浏览器配置…",
                            "正在清除瀏覽器設定…",
                        )
                    },
                    theme.info,
                    None,
                    theme,
                ),
                false,
                theme,
            ));
        }

        settings_card(
            Some(locale.tr("Capture & data", "渲染与数据", "渲染與資料")),
            None,
            None,
            data_rows,
            theme,
        )
    })
    .into_element();

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(nav_card)
        .child(data_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 10. Computer Use
// ---------------------------------------------------------------------------

pub fn render_computer_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let cu = &snap.computer;
    let meta = &snap.computer_meta;

    let badge_color = match meta.readiness {
        ComputerReadinessKind::Ready => theme.success,
        ComputerReadinessKind::Off => theme.fg_muted,
        ComputerReadinessKind::DriverMissing
        | ComputerReadinessKind::PermissionPending
        | ComputerReadinessKind::RemoteRuntime => theme.warning,
        ComputerReadinessKind::DriverUnresponsive | ComputerReadinessKind::Blocked => theme.danger,
    };

    let cu_title = locale.tr("Computer use", "电脑操作", "電腦操作");
    let enabled = cu.enabled;
    let b_en = bridge.clone();
    let vd = cu.virtual_desktop;
    let b_vd = bridge.clone();
    let driver_pinned = cu.driver_pinned;
    let b_pin = bridge.clone();
    let b_install = bridge.clone();
    let b_install_pinned = bridge.clone();
    let b_upgrade = bridge.clone();
    let b_rollback = bridge.clone();
    let b_recheck = bridge.clone();

    let driver_gate = matches!(
        meta.readiness,
        ComputerReadinessKind::DriverMissing | ComputerReadinessKind::DriverUnresponsive
    );
    let cu_switch = view()
        .opacity(if driver_gate { 0.48 } else { 1.0 })
        .child(toggle_switch(enabled, false, theme, move || {
            b_en.send(SettingsCommand::SetComputerEnabled(!enabled));
        }))
        .into_element();

    let mut status_rows = vec![
        setting_row(
            cu_title,
            Some(
                locale
                    .tr(
                        "Allow Agents to inspect the desktop screen and perform mouse/keyboard actions.",
                        "允许 Agent 查看桌面画面并执行鼠标与键盘操作。",
                        "允許 Agent 檢視桌面畫面並執行滑鼠與鍵盤操作。",
                    )
                    .to_string(),
            ),
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(status_badge(meta.readiness_badge.clone(), badge_color))
                .child(cu_switch)
                .into_element(),
            stacked,
            is_highlighted(signals, cu_title),
            theme,
        ),
        setting_row(
            locale.tr("Isolated virtual desktop", "隔离虚拟桌面", "隔離虛擬桌面"),
            Some(
                locale
                    .tr(
                        "Run Agent GUI applications inside an isolated virtual desktop so they never disturb your active workspace.",
                        "在隔离的虚拟桌面中运行 Agent 启动的应用，避免打扰当前桌面。",
                        "於隔離的虛擬桌面中執行 Agent 啟動的應用程式，避免干擾目前桌面。",
                    )
                    .to_string(),
            ),
            toggle_switch(vd, false, theme, move || {
                b_vd.send(SettingsCommand::SetComputerVirtualDesktop(!vd));
            }),
            stacked,
            false,
            theme,
        ),
        setting_row(
            locale.tr("Desktop driver", "桌面操作驱动", "桌面操作驅動"),
            Some(meta.readiness_note.clone()),
            {
                let is_remote = meta.readiness == ComputerReadinessKind::RemoteRuntime;
                let pinned_ver = meta.driver_pinned_version.clone();
                let on_pinned_ver = meta
                    .driver_installed_version
                    .as_deref()
                    .is_some_and(|installed| installed == pinned_ver);
                let mut actions = view().flex_row().items_center().gap(px(8.0));
                if !is_remote {
                    if !meta.driver_installed {
                        let label = if meta.driver_busy {
                            locale.tr("Installing", "安装中", "安裝中").to_string()
                        } else if !pinned_ver.is_empty() {
                            format!(
                                "{} v{pinned_ver}",
                                locale.tr("Install", "安装", "安裝")
                            )
                        } else {
                            locale.tr("Install driver", "安装驱动", "安裝驅動").to_string()
                        };
                        actions = actions.child(primary_btn(
                            label,
                            Some(icons::download()),
                            meta.driver_busy,
                            30.0,
                            theme,
                            move || b_install.send(SettingsCommand::InstallComputerDriver),
                        ));
                    } else if driver_pinned {
                        if !on_pinned_ver && !pinned_ver.is_empty() {
                            let label = if meta.driver_busy {
                                locale.tr("Switching", "切换中", "切換中").to_string()
                            } else {
                                format!(
                                    "{} v{pinned_ver}",
                                    locale.tr("Pin to", "切换到", "切換至")
                                )
                            };
                            actions = actions.child(primary_btn(
                                label,
                                Some(icons::download()),
                                meta.driver_busy,
                                30.0,
                                theme,
                                move || {
                                    b_install_pinned
                                        .send(SettingsCommand::InstallPinnedComputerDriver)
                                },
                            ));
                        }
                    } else if meta.driver_update_available {
                        let label = if meta.driver_busy {
                            locale.tr("Updating", "更新中", "更新中").to_string()
                        } else if let Some(latest) = meta.driver_latest_version.as_deref() {
                            format!(
                                "{} {latest}",
                                locale.tr("Update to", "更新到", "更新至")
                            )
                        } else {
                            locale.tr("Update driver", "更新驱动", "更新驅動").to_string()
                        };
                        actions = actions.child(primary_btn(
                            label,
                            Some(icons::download()),
                            meta.driver_busy,
                            30.0,
                            theme,
                            move || b_upgrade.send(SettingsCommand::UpgradeComputerDriver),
                        ));
                    } else {
                        actions = actions.child(secondary_btn(
                            if meta.driver_busy {
                                locale.tr("Updating", "更新中", "更新中")
                            } else {
                                locale.tr("Update driver", "更新驱动", "更新驅動")
                            },
                            Some(icons::download()),
                            meta.driver_busy,
                            true,
                            30.0,
                            theme,
                            move || b_upgrade.send(SettingsCommand::UpgradeComputerDriver),
                        ));
                    }
                    if meta.driver_installed
                        && let Some(rollback_ver) = meta.driver_rollback_version.as_deref()
                    {
                        let rollback_label = format!(
                            "{} v{rollback_ver}",
                            locale.tr("Rollback", "回滚", "回滾")
                        );
                        actions = actions.child(secondary_btn(
                            rollback_label,
                            Some(icons::rotate_ccw()),
                            meta.driver_busy,
                            true,
                            30.0,
                            theme,
                            move || b_rollback.send(SettingsCommand::RollbackComputerDriver),
                        ));
                    }
                }
                actions
                    .child(secondary_btn(
                        locale.tr("Check again", "重新检测", "重新偵測"),
                        Some(icons::refresh()),
                        meta.driver_busy || is_remote,
                        true,
                        30.0,
                        theme,
                        move || b_recheck.send(SettingsCommand::RecheckComputerDriver),
                    ))
                    .into_element()
            },
            stacked,
            false,
            theme,
        ),
        setting_row(
            locale.tr("Pin driver version", "锁定驱动版本", "鎖定驅動版本"),
            Some({
                let pinned_ver = if meta.driver_pinned_version.is_empty() {
                    "0.84.0"
                } else {
                    meta.driver_pinned_version.as_str()
                };
                format!(
                    "{} (v{pinned_ver})",
                    locale.tr(
                        "Pin cua-driver to Vibex's verified version and pause update prompts; one-click rollback remains available",
                        "锁定到 Vibex 已验证的 cua-driver 版本并暂停上游升级提示；随时可一键回滚",
                        "鎖定至 Vibex 已驗證的 cua-driver 版本並暫停上游升級提示；隨時可一鍵回滾",
                    )
                )
            }),
            toggle_switch(driver_pinned, meta.driver_busy, theme, move || {
                b_pin.send(SettingsCommand::SetComputerDriverPinned(!driver_pinned));
            }),
            stacked,
            false,
            theme,
        ),
    ];

    if let Some(perms) = &meta.permissions_summary {
        status_rows.push(card_block(
            callout_banner(icons::shield_alert(), perms, theme.info, None, theme),
            false,
            theme,
        ));
    }

    let core_card = settings_card(
        Some(locale.tr("Status & driver", "状态与驱动", "狀態與驅動")),
        None,
        None,
        status_rows,
        theme,
    );

    // -- Panel group (exact grouping verified by desktop tests: panel_row + auto_open_row) --
    let panel_idx = match cu.panel_mode {
        ComputerPanelMode::Window => 0,
        ComputerPanelMode::Floating => 1,
    };
    let b_pm = bridge.clone();
    let b_open_panel = bridge.clone();
    let auto_open = cu.auto_open_panel;
    let b_auto_open = bridge.clone();
    let auto_open_in_saygo = cu.auto_open_panel_in_saygo;
    let b_auto_open_saygo = bridge.clone();

    let panel_card = settings_card(
        Some(locale.tr("Panel", "面板", "面板")),
        None,
        Some(secondary_btn(
            locale.tr("Open panel", "打开面板", "開啟面板"),
            Some(icons::monitor()),
            false,
            false,
            26.0,
            theme,
            move || b_open_panel.send(SettingsCommand::OpenComputerPanel),
        )),
        vec![
            setting_row(
                locale.tr("Panel style", "面板窗口模式", "面板視窗模式"),
                Some(
                    locale
                        .tr(
                            "Open as a regular window or a compact floating overlay.",
                            "以标准窗口或悬浮置顶窗口形式显示监控面板。",
                            "以標準視窗或懸浮置頂視窗形式顯示監控面板。",
                        )
                        .to_string(),
                ),
                segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("Window", "窗口", "視窗")),
                        SegmentItem::text(locale.tr("Floating", "悬浮窗", "懸浮窗")),
                    ],
                    panel_idx,
                    true,
                    30.0,
                    false,
                    theme,
                    move |idx| {
                        let mode = if idx == 0 {
                            ComputerPanelMode::Window
                        } else {
                            ComputerPanelMode::Floating
                        };
                        b_pm.send(SettingsCommand::SetComputerPanelMode(mode));
                    },
                ),
                stacked,
                false,
                theme,
            ),
            setting_row(
                locale.tr("Open automatically", "自动打开面板", "自動開啟面板"),
                Some(
                    locale
                        .tr(
                            "Show the live panel automatically when an Agent starts computer use.",
                            "当 Agent 开始执行桌面操作时自动弹出监控与急停面板。",
                            "當 Agent 開始執行桌面操作時自動彈出監控與急停面板。",
                        )
                        .to_string(),
                ),
                toggle_switch(auto_open, false, theme, move || {
                    b_auto_open.send(SettingsCommand::SetComputerAutoOpenPanel(!auto_open));
                }),
                stacked,
                false,
                theme,
            ),
            setting_row(
                locale.tr(
                    "Auto-open during Bot SayGo",
                    "SayGo 时自动打开面板",
                    "SayGo 時自動開啟面板",
                ),
                Some(
                    locale
                        .tr(
                            "Also open the floating panel while Bot SayGo controls your real screen (virtual desktop always opens its viewport).",
                            "Bot SayGo 控制真实屏幕时也自动弹出电脑操作浮窗（关闭时仅保留顶部 Bot 胶囊，隔离虚拟桌面不受影响）。",
                            "Bot SayGo 控制真實螢幕時也自動彈出電腦操作浮窗（關閉時僅保留頂部 Bot 膠囊，隔離虛擬桌面不受影響）。",
                        )
                        .to_string(),
                ),
                view()
                    .opacity(if auto_open { 1.0 } else { 0.48 })
                    .child(toggle_switch(
                        auto_open_in_saygo,
                        !auto_open,
                        theme,
                        move || {
                            b_auto_open_saygo.send(
                                SettingsCommand::SetComputerAutoOpenPanelInSayGo(
                                    !auto_open_in_saygo,
                                ),
                            );
                        },
                    ))
                    .into_element(),
                stacked,
                false,
                theme,
            ),
        ],
        theme,
    );

    // -- Approval & Calls --
    let appr_idx = match cu.approval_policy {
        ComputerApprovalPolicy::Allow => 0,
        ComputerApprovalPolicy::Ask => 1,
        ComputerApprovalPolicy::Deny => 2,
    };
    let b_appr = bridge.clone();
    let self_target = cu.allow_self_target;
    let b_self = bridge.clone();
    let timeouts: [u64; 4] = [15_000, 30_000, 60_000, 120_000];
    let to_idx = timeouts
        .iter()
        .position(|t| *t == cu.call_timeout_ms)
        .unwrap_or(1);
    let b_to = bridge.clone();

    let safety_card = settings_card(
        Some(locale.tr("Approval & calls", "审批与调用", "審批與呼叫")),
        None,
        None,
        vec![
            setting_row(
                locale.tr("Approval policy", "操作审批策略", "操作審批策略"),
                Some(
                    locale
                        .tr(
                            "Decide whether desktop actions run automatically, require confirmation, or are blocked.",
                            "决定桌面操作是自动放行、每次询问还是全部拒绝。",
                            "決定桌面操作是自動放行、每次詢問或是全部拒絕。",
                        )
                        .to_string(),
                ),
                segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("Allow", "允许", "允許")),
                        SegmentItem::text(locale.tr("Ask", "询问", "詢問")),
                        SegmentItem::text(locale.tr("Deny", "拒绝", "拒絕")),
                    ],
                    appr_idx,
                    true,
                    30.0,
                    false,
                    theme,
                    move |idx| {
                        let pol = match idx {
                            0 => ComputerApprovalPolicy::Allow,
                            2 => ComputerApprovalPolicy::Deny,
                            _ => ComputerApprovalPolicy::Ask,
                        };
                        b_appr.send(SettingsCommand::SetComputerApprovalPolicy(pol));
                    },
                ),
                stacked,
                false,
                theme,
            ),
            setting_row(
                locale.tr("Vibex’s own windows", "允许操作 Vibex 自身窗口", "允許操作 Vibex 自身視窗"),
                Some(
                    locale
                        .tr(
                            "Keep disabled to prevent feedback loops where an Agent clicks its own controls.",
                            "建议保持关闭，防止 Agent 误操作 Vibex 自身界面造成循环。",
                            "建議保持關閉，防止 Agent 誤操作 Vibex 自身介面造成循環。",
                        )
                        .to_string(),
                ),
                toggle_switch(self_target, false, theme, move || {
                    b_self.send(SettingsCommand::SetComputerAllowSelfTarget(!self_target));
                }),
                stacked,
                false,
                theme,
            ),
            setting_row(
                locale.tr("Call timeout", "单次操作超时", "單次操作逾時"),
                None,
                segmented_control(
                    vec![
                        SegmentItem::text("15s"),
                        SegmentItem::text("30s"),
                        SegmentItem::text("60s"),
                        SegmentItem::text("120s"),
                    ],
                    to_idx,
                    true,
                    28.0,
                    false,
                    theme,
                    move |idx| {
                        let ms = timeouts.get(idx).copied().unwrap_or(30_000);
                        b_to.send(SettingsCommand::SetComputerCallTimeoutMs(ms));
                    },
                ),
                stacked,
                false,
                theme,
            ),
        ],
        theme,
    );

    // -- This platform & Capabilities --
    let mut plat_rows = Vec::new();
    if !meta.platform_note.is_empty() {
        plat_rows.push(card_block(
            text(meta.platform_note.clone())
                .text_size(px(12.0))
                .line_height(px(17.5))
                .text_color(theme.fg_secondary)
                .into_element(),
            false,
            theme,
        ));
    }
    if meta.show_wayland_setting {
        let wl_idx = match cu.wayland_opt_in {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        };
        let b_wl = bridge.clone();
        plat_rows.push(setting_row(
            locale.tr("Experimental Wayland backend", "实验性 Wayland 后端", "實驗性 Wayland 後端"),
            Some(meta.wayland_detail.clone().unwrap_or_else(|| {
                locale
                    .tr(
                        "Automatic enables Wayland capture when native Wayland windows are detected.",
                        "自动模式会在检测到原生 Wayland 窗口时自动启用。",
                        "自動模式會在偵測到原生 Wayland 視窗時自動啟用。",
                    )
                    .to_string()
            })),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Automatic", "自动", "自動")),
                    SegmentItem::text(locale.tr("On", "开启", "開啟")),
                    SegmentItem::text(locale.tr("Off", "关闭", "關閉")),
                ],
                wl_idx,
                true,
                28.0,
                false,
                theme,
                move |idx| {
                    let val = match idx {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    };
                    b_wl.send(SettingsCommand::SetComputerWaylandOptIn(val));
                },
            ),
            stacked,
            false,
            theme,
        ));
    }
    for cap in &meta.capabilities {
        plat_rows.push(setting_row(
            cap.name.clone(),
            Some(cap.detail.clone()),
            status_badge(
                if cap.available {
                    locale.tr("Available", "支持", "支援")
                } else {
                    locale.tr("Unavailable", "不支持", "不支援")
                },
                if cap.available {
                    theme.success
                } else {
                    theme.fg_muted
                },
            )
            .into_element(),
            stacked,
            false,
            theme,
        ));
    }

    let platform_card = settings_card(
        Some(locale.tr("This platform", "当前平台能力", "目前平台能力")),
        None,
        None,
        plat_rows,
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(core_card)
        .child(panel_card)
        .child(safety_card)
        .child(platform_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 11. Phone
// ---------------------------------------------------------------------------

pub fn render_phone_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let devices_card = render_paired_phones_card(snap, stacked, signals, theme, bridge.clone());
    let ph = &snap.phone;
    let live = ph.live_preview_enabled;
    let b_live = bridge.clone();
    let ph_title = locale.tr("Phone live preview", "手机实时预览", "手機即時預覽");

    let live_card = settings_card(
        Some(locale.tr("Live preview", "实时画面预览", "即時畫面預覽")),
        None,
        None,
        vec![setting_row(
            ph_title,
            Some(
                locale
                    .tr(
                        "Stream a live view of paired mobile devices while Agents interact with them.",
                        "在 Agent 操作已配对手机时实时预览手机屏幕。",
                        "於 Agent 操作已配對手機時即時預覽手機螢幕。",
                    )
                    .to_string(),
            ),
            toggle_switch(live, false, theme, move || {
                b_live.send(SettingsCommand::SetPhoneLivePreviewEnabled(!live));
            }),
            stacked,
            is_highlighted(signals, ph_title),
            theme,
        )],
        theme,
    );

    let route_idx = match ph.live_preview_route {
        PhoneLivePreviewRoute::AnyRoute => 0,
        PhoneLivePreviewRoute::DirectOnly | PhoneLivePreviewRoute::Off => 1,
    };
    let b_route = bridge.clone();

    let widths: [u32; 3] = [360, 480, 720];
    let w_idx = widths
        .iter()
        .position(|w| *w == ph.live_preview_max_width)
        .unwrap_or(1);
    let b_w = bridge.clone();

    let mut bw_rows = vec![
        setting_row(
            locale.tr("Relay live preview", "通过中继传输实时预览", "透過中繼傳輸即時預覽"),
            Some(
                locale
                    .tr(
                        "Direct only avoids sending continuous preview frames through a metered Relay.",
                        "选择“仅直连”可避免通过中继服务器持续传输预览画面。",
                        "選擇「僅直連」可避免透過中繼伺服器持續傳輸預覽畫面。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Any route", "任意链路", "任意鏈路")),
                    SegmentItem::text(locale.tr("Direct only", "仅直连", "僅直連")),
                ],
                route_idx,
                true,
                30.0,
                !live,
                theme,
                move |idx| {
                    let route = if idx == 0 {
                        PhoneLivePreviewRoute::AnyRoute
                    } else {
                        PhoneLivePreviewRoute::DirectOnly
                    };
                    b_route.send(SettingsCommand::SetPhoneLivePreviewRoute(route));
                },
            ),
            stacked,
            false,
            theme,
        ),
        setting_row(
            locale.tr("Preview size", "预览清晰度", "預覽解析度"),
            Some(
                locale
                    .tr(
                        "Longest edge of streamed preview frames in pixels.",
                        "实时预览画面的最长边像素尺寸。",
                        "即時預覽畫面的最長邊像素尺寸。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text("360 px"),
                    SegmentItem::text("480 px"),
                    SegmentItem::text("720 px"),
                ],
                w_idx,
                true,
                30.0,
                !live,
                theme,
                move |idx| {
                    let w = widths.get(idx).copied().unwrap_or(480);
                    b_w.send(SettingsCommand::SetPhoneLivePreviewMaxWidth(w));
                },
            ),
            stacked,
            false,
            theme,
        ),
    ];

    if !snap.relay_server_allows_live_preview {
        bw_rows.push(card_block(
            callout_banner(
                icons::alert_triangle(),
                locale.tr(
                    "The active Relay server currently disables live preview, so live preview only works over Direct connections even when set to Any route.",
                    "当前连接的中继服务器已禁用实时预览，即便选择「任意链路」也仅在直连时可用。",
                    "目前連線的中繼伺服器已停用即時預覽，即使選擇「任意鏈路」也僅在直連時可用。",
                ),
                theme.warning,
                None,
                theme,
            ),
            false,
            theme,
        ));
    } else if live && ph.live_preview_route == PhoneLivePreviewRoute::DirectOnly {
        bw_rows.push(card_block(
            callout_banner(
                icons::info(),
                locale.tr(
                    "Live preview will stay paused over Relay connections; step snapshots still appear in the timeline.",
                    "通过中继连接时实时预览将保持暂停，时间线仍会保留每一步的静态截图。",
                    "透過中繼連線時即時預覽將保持暫停，時間軸仍會保留每一步的靜態截圖。",
                ),
                theme.info,
                None,
                theme,
            ),
            false,
            theme,
        ));
    }

    let bw_card = settings_card(
        Some(locale.tr("Bandwidth", "带宽与画质", "頻寬與畫質")),
        None,
        None,
        bw_rows,
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(live_card)
        .child(bw_card)
        .child(devices_card)
        .into_element()
}

fn phone_device_tone_color(tone: PhoneDeviceTone, theme: SettingsTheme) -> Hsla {
    match tone {
        PhoneDeviceTone::Muted => theme.fg_muted,
        PhoneDeviceTone::Info => theme.info,
        PhoneDeviceTone::Success => theme.success,
        PhoneDeviceTone::Warning => theme.warning,
        PhoneDeviceTone::Danger => theme.danger,
    }
}

fn render_paired_phones_card(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> View {
    let locale = snap.locale;
    let pd = &snap.phone_devices;
    let card_title = locale.tr("Paired phones", "已配对手机", "已配對手機");
    let card_desc = locale.tr(
        "Allow Agents to control paired phones on an isolated virtual screen.",
        "开启后，Agent 可在虚拟副屏中操作对应手机。",
        "開啟後，Agent 可於虛擬副屏中操作對應手機。",
    );
    let card_highlighted = is_highlighted(signals, card_title);

    let trailing = if pd.status == PhoneDevicesStatus::Unavailable {
        None
    } else {
        let b_pair = bridge.clone();
        let b_refresh = bridge.clone();
        let is_loading = pd.status == PhoneDevicesStatus::Loading;
        Some(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(secondary_btn(
                    locale.tr("Connect a device", "连接设备", "連接裝置"),
                    Some(icons::smartphone()),
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_pair.send(SettingsCommand::OpenPhonePairing),
                ))
                .child(ghost_btn(
                    locale.tr("Refresh", "刷新", "重新整理"),
                    Some(icons::refresh()),
                    false,
                    is_loading,
                    26.0,
                    theme,
                    move || b_refresh.send(SettingsCommand::RefreshPhoneDevices),
                ))
                .into_element(),
        )
    };

    let mut rows: Vec<AnyElement> = Vec::new();
    match pd.status {
        PhoneDevicesStatus::Loading => {
            rows.push(setting_row(
                card_title,
                None,
                status_badge(locale.tr("Loading", "加载中", "載入中"), theme.fg_muted)
                    .into_element(),
                stacked,
                card_highlighted,
                theme,
            ));
        }
        PhoneDevicesStatus::Unavailable => {
            rows.push(card_block(
                callout_banner(
                    icons::info(),
                    locale.tr(
                        "Paired phone control is not available on this runtime. Upgrade the remote instance or check device permissions.",
                        "当前运行时未开放已配对手机控制。请升级远程实例版本或检查设备权限。",
                        "目前執行階段未開放已配對手機控制。請升級遠端執行個體版本或檢查裝置權限。",
                    ),
                    theme.info,
                    None,
                    theme,
                ),
                card_highlighted,
                theme,
            ));
        }
        PhoneDevicesStatus::Ready => {
            if pd.devices.is_empty() {
                rows.push(card_block(
                    callout_banner(
                        icons::smartphone(),
                        locale.tr(
                            "No paired phones yet. Connect a phone to enable phone control.",
                            "暂无已配对手机。请先连接并配对手机后再开启手机控制。",
                            "尚無已配對手機。請先連接並配對手機後再開啟手機控制。",
                        ),
                        theme.info,
                        None,
                        theme,
                    ),
                    card_highlighted,
                    theme,
                ));
            } else {
                for (ix, dev) in pd.devices.iter().enumerate() {
                    let busy = pd.busy_ids.contains(&dev.device_id);
                    let row_highlighted =
                        (card_highlighted && ix == 0) || is_highlighted(signals, &dev.name);
                    rows.push(render_paired_phone_row(
                        dev,
                        busy,
                        stacked,
                        row_highlighted,
                        locale,
                        signals,
                        theme,
                        bridge.clone(),
                    ));
                }
            }
        }
    }

    if let Some(error) = pd.error.as_deref() {
        rows.push(card_block(
            callout_banner(icons::x_circle(), error, theme.danger, None, theme),
            false,
            theme,
        ));
    }

    settings_card(Some(card_title), Some(card_desc), trailing, rows, theme)
}

#[allow(clippy::too_many_arguments)]
fn render_paired_phone_row(
    dev: &PairedPhoneDeviceRow,
    busy: bool,
    stacked: bool,
    highlighted: bool,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let icon_color = if dev.online && !dev.revoked {
        theme.primary
    } else {
        theme.fg_muted
    };

    let mut title_line = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .child(
            text(dev.name.clone())
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if dev.revoked {
                    theme.fg_muted
                } else {
                    theme.fg
                })
                .truncate(),
        );

    if dev.online && !dev.revoked {
        title_line = title_line.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .flex_shrink_0()
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(theme.success),
                )
                .child(
                    text(locale.tr("Online", "在线", "上線"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                ),
        );
    } else if dev.revoked {
        title_line = title_line.child(
            text(locale.tr("Revoked", "已撤销", "已撤銷"))
                .flex_shrink_0()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.danger),
        );
    }

    let meta_text = match (
        dev.permission_label.trim().is_empty(),
        dev.activity_label.trim().is_empty(),
    ) {
        (false, false) => format!("{} · {}", dev.permission_label, dev.activity_label),
        (false, true) => dev.permission_label.clone(),
        (true, false) => dev.activity_label.clone(),
        (true, true) => String::new(),
    };

    let mut meta_line = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .min_w(px(0.0));

    if !meta_text.is_empty() {
        meta_line = meta_line.child(
            text(meta_text)
                .min_w(px(0.0))
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    if !dev.revoked
        && let Some((pill_label, pill_tone)) = dev.vscreen_pill.as_ref()
    {
        meta_line = meta_line.child(status_badge(
            pill_label.clone(),
            phone_device_tone_color(*pill_tone, theme),
        ));
    }

    let mut identity = view()
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .min_w(px(0.0))
        .child(
            svg(icons::smartphone())
                .size(px(16.0))
                .flex_shrink_0()
                .opacity(if dev.revoked { 0.55 } else { 1.0 })
                .text_color(icon_color),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.5))
                .child(title_line)
                .child(meta_line),
        );

    if !stacked {
        identity = identity.flex_1();
    }

    let mut controls = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0();
    if stacked {
        controls = controls.flex_wrap().justify_end();
    }

    if dev.phone_control_present && !dev.revoked {
        let did = dev.device_id.clone();
        let allowed = dev.phone_control_allowed;
        let b_toggle = bridge;
        controls = controls.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .pr(px(8.0))
                .child(
                    text(locale.tr("Phone control", "手机控制", "手機控制"))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                )
                .child(toggle_switch_keyed(
                    &dev.device_id,
                    allowed,
                    busy,
                    theme,
                    move || {
                        b_toggle.send(SettingsCommand::SetPhoneDeviceAllowed {
                            device_id: did.clone(),
                            allowed: !allowed,
                        });
                    },
                )),
        );
    }

    let did_ren = dev.device_id.clone();
    let name_ren = dev.name.clone();
    let did_rev = dev.device_id.clone();
    let name_rev = dev.name.clone();
    let did_del = dev.device_id.clone();
    let name_del = dev.name.clone();
    let is_revoked = dev.revoked;

    let rename_tip = locale.tr("Rename", "重命名", "重新命名");
    let delete_tip = locale.tr("Delete record", "删除记录", "刪除記錄");

    controls = controls.child(icon_btn_with_tooltip(
        icons::pencil(),
        26.0,
        13.5,
        theme.fg_muted,
        busy,
        Some(rename_tip),
        theme,
        move || {
            signals.phone_rename_draft.set(name_ren.clone());
            signals
                .active_modal
                .set(Some(ActiveSettingsModal::PhoneRenameDevice {
                    device_id: did_ren.clone(),
                }));
        },
    ));

    if dev.revoked {
        controls = controls.child(ghost_btn(
            locale.tr("Restore", "恢复", "恢復"),
            Some(icons::rotate_ccw()),
            false,
            busy,
            26.0,
            theme,
            move || {
                signals
                    .active_modal
                    .set(Some(ActiveSettingsModal::PhoneConfirmRestoreDevice {
                        device_id: did_rev.clone(),
                        name: name_rev.clone(),
                    }));
            },
        ));
    } else {
        controls = controls.child(quiet_danger_btn(
            locale.tr("Revoke", "撤销", "撤銷"),
            None,
            busy,
            26.0,
            theme,
            move || {
                signals
                    .active_modal
                    .set(Some(ActiveSettingsModal::PhoneConfirmRevokeDevice {
                        device_id: did_rev.clone(),
                        name: name_rev.clone(),
                    }));
            },
        ));
    }

    controls = controls.child(quiet_danger_icon_btn(
        icons::trash(),
        26.0,
        13.5,
        busy,
        Some(delete_tip),
        theme,
        move || {
            signals
                .active_modal
                .set(Some(ActiveSettingsModal::PhoneConfirmDeleteDevice {
                    device_id: did_del.clone(),
                    name: name_del.clone(),
                    revoked: is_revoked,
                }));
        },
    ));

    let inner = if stacked {
        view()
            .w_full()
            .flex_col()
            .items_stretch()
            .gap(px(10.0))
            .child(identity)
            .child(controls)
    } else {
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(identity)
            .child(controls)
    };

    card_block(inner.into_element(), highlighted, theme)
}

// ---------------------------------------------------------------------------
// 12. Speech
// ---------------------------------------------------------------------------

fn format_speech_size_mb(bytes: u64) -> String {
    let mb = (bytes as f64) / 1_000_000.0;
    if mb >= 100.0 {
        format!("{:.0} MB", mb)
    } else {
        format!("{:.1} MB", mb)
    }
}

fn render_speech_model_row(
    row: &SpeechModelRowSnapshot,
    is_selected: bool,
    any_downloading: bool,
    stacked: bool,
    locale: SettingsLocale,
    theme: SettingsTheme,
    bridge: &Arc<SettingsBridge>,
) -> AnyElement {
    let desc = match locale {
        SettingsLocale::ZhCn | SettingsLocale::ZhTw => row.description_zh.clone(),
        _ => row.description_en.clone(),
    };
    let size_text = format_speech_size_mb(row.size_bytes);

    let mut badges = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            text(row.name.clone())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );

    if row.recommended {
        badges = badges.child(status_badge(
            locale.tr("Recommended", "推荐", "推薦"),
            theme.primary,
        ));
    }
    if is_selected {
        badges = badges.child(status_badge(
            locale.tr("Default", "默认", "預設"),
            theme.success,
        ));
    }
    if row.loaded {
        badges = badges.child(status_badge(
            locale.tr("Loaded", "已加载", "已載入"),
            theme.success,
        ));
    } else if row.linked_source.is_some() {
        badges = badges.child(status_badge(
            locale.tr("Linked", "本地链接", "本機連結"),
            theme.fg_secondary,
        ));
    } else if row.installed {
        badges = badges.child(status_badge(
            locale.tr("Installed", "已下载", "已下載"),
            theme.fg_secondary,
        ));
    }

    let mut meta_col = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(3.0))
        .child(badges)
        .child(
            text(format!("{desc} · {size_text} · {}", row.license))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );

    if let Some(src) = row.linked_source.as_ref() {
        meta_col = meta_col.child(
            text(format!(
                "{}: {src}",
                locale.tr("Source", "源文件", "來源檔案")
            ))
            .text_size(px(10.5))
            .text_color(theme.fg_muted)
            .truncate(),
        );
    }

    let mut actions = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(6.0));

    if row.downloading {
        let b_cancel = bridge.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Cancel", "取消下载", "取消下載"),
            Some(icons::x_mark()),
            false,
            true,
            28.0,
            theme,
            move || {
                b_cancel.send(SettingsCommand::CancelSpeechDownload);
            },
        ));
    } else if row.installed {
        if !is_selected {
            let b_sel = bridge.clone();
            let mid = row.id.clone();
            actions = actions.child(secondary_btn(
                locale.tr("Use model", "设为默认", "設為預設"),
                Some(icons::check()),
                false,
                true,
                28.0,
                theme,
                move || {
                    b_sel.send(SettingsCommand::SetSpeechBuiltinModel(mid.clone()));
                },
            ));
        }
        let b_del = bridge.clone();
        let mid_del = row.id.clone();
        let del_label = if row.linked_source.is_some() {
            locale.tr("Unlink", "取消链接", "取消連結")
        } else {
            locale.tr("Delete", "删除", "刪除")
        };
        actions = actions.child(quiet_danger_btn(
            del_label,
            Some(icons::trash()),
            false,
            28.0,
            theme,
            move || {
                b_del.send(SettingsCommand::DeleteSpeechModel(mid_del.clone()));
            },
        ));
    } else {
        let b_dl = bridge.clone();
        let mid_dl = row.id.clone();
        actions = actions.child(primary_btn(
            locale.tr("Download", "下载", "下載"),
            Some(icons::download()),
            any_downloading,
            28.0,
            theme,
            move || {
                b_dl.send(SettingsCommand::DownloadSpeechModel(mid_dl.clone()));
            },
        ));
        let b_link = bridge.clone();
        let mid_link = row.id.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Link file", "链接本地", "連結本機"),
            Some(icons::link()),
            any_downloading,
            true,
            28.0,
            theme,
            move || {
                b_link.send(SettingsCommand::LinkSpeechLocalModel(mid_link.clone()));
            },
        ));
    }

    let inner = if stacked {
        view()
            .w_full()
            .flex_col()
            .items_stretch()
            .gap(px(10.0))
            .child(meta_col)
            .child(actions)
    } else {
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(meta_col)
            .child(actions)
    };

    card_block(inner.into_element(), false, theme)
}

pub fn render_speech_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let speech = &snap.speech;
    let meta = &snap.speech_meta;
    let speech_title = locale.tr("Speech input", "语音输入", "語音輸入");

    let selected_model_row = meta
        .models
        .iter()
        .find(|m| m.id == speech.builtin_model_id)
        .or_else(|| meta.models.first());
    let builtin_ready = meta.runtime_installed && selected_model_row.is_some_and(|m| m.installed);

    let status_chip = if let Some(dl) = meta.download.as_ref() {
        let pct = dl
            .downloaded_bytes
            .saturating_mul(100)
            .checked_div(dl.total_bytes)
            .unwrap_or(0)
            .min(100);
        status_badge(
            format!("{} {pct}%", locale.tr("Downloading", "下载中", "下載中")),
            theme.primary,
        )
    } else if !speech.enabled || speech.stt_source == SpeechSttSource::Off {
        status_badge(locale.tr("Text only", "仅文字", "僅文字"), theme.fg_muted)
    } else if speech.stt_source == SpeechSttSource::Builtin && !builtin_ready {
        status_badge(
            locale.tr("Model needed", "待下载模型", "待下載模型"),
            theme.warning,
        )
    } else {
        status_badge(locale.tr("Ready", "已就绪", "已就緒"), theme.success)
    };

    let speech_enabled = speech.enabled;
    let b_en = bridge.clone();
    let enabled_row = setting_row(
        locale.tr("Voice input", "启用语音输入", "啟用語音輸入"),
        Some(
            locale
                .tr(
                    "Share one speech-to-text configuration across Project Chat, Bot Chat, and Vibex Bot SayGo.",
                    "为项目会话听写、Bot 会话听写与 Vibex Bot SayGo 统一提供语音转文字能力。",
                    "為專案對話聽寫、Bot 對話聽寫與 Vibex Bot SayGo 統一提供語音轉文字能力。",
                )
                .to_string(),
        ),
        view()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(status_chip)
            .child(toggle_switch(speech_enabled, false, theme, move || {
                b_en.send(SettingsCommand::SetSpeechEnabled(!speech_enabled));
            }))
            .into_element(),
        stacked,
        is_highlighted(signals, speech_title),
        theme,
    );

    let source_idx = match speech.stt_source {
        SpeechSttSource::Builtin => 0,
        SpeechSttSource::LocalLoopback => 1,
        SpeechSttSource::Provider => 2,
        SpeechSttSource::Off => 3,
    };
    let b_src = bridge.clone();
    let source_row = setting_row(
        locale.tr("Recognition engine", "识别引擎", "辨識引擎"),
        Some(
            locale
                .tr(
                    "Use Vibex's built-in offline GGUF engine (zero external service), connect a local Whisper server, or reuse a saved Provider Profile.",
                    "推荐使用内置离线模型（无需外部服务），也可连接本机 Whisper 服务或复用已保存的服务商配置。",
                    "推薦使用內建離線模型（無需外部服務），亦可連接本機 Whisper 服務或重複使用已儲存的服務商設定。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Built-in offline", "内置离线", "內建離線")),
                SegmentItem::text(locale.tr("Local Whisper", "本机 Whisper", "本機 Whisper")),
                SegmentItem::text(locale.tr("Provider STT", "服务商 STT", "服務商 STT")),
                SegmentItem::text(locale.tr("Off", "关闭", "關閉")),
            ],
            source_idx,
            true,
            30.0,
            !speech.enabled,
            theme,
            move |idx| {
                let next = match idx {
                    0 => SpeechSttSource::Builtin,
                    1 => SpeechSttSource::LocalLoopback,
                    2 => SpeechSttSource::Provider,
                    _ => SpeechSttSource::Off,
                };
                b_src.send(SettingsCommand::SetSpeechSttSource(next));
            },
        ),
        stacked,
        false,
        theme,
    );

    let mut rows: Vec<AnyElement> = vec![enabled_row, source_row];

    if speech.enabled && speech.stt_source == SpeechSttSource::Builtin {
        let model_opts: Vec<DropdownOption> = meta
            .models
            .iter()
            .map(|m| DropdownOption {
                value: m.id.clone(),
                label: m.name.clone(),
                detail: Some(format_speech_size_mb(m.size_bytes)),
            })
            .collect();
        let current_model_label = selected_model_row
            .map(|m| m.name.clone())
            .unwrap_or_else(|| speech.builtin_model_id.clone());
        let b_model_sel = bridge.clone();
        let selected_id = speech.builtin_model_id.clone();
        let active_dl_for_selected = meta
            .download
            .as_ref()
            .is_some_and(|d| d.model_id == selected_id);

        let mut model_controls =
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(select_dropdown(
                    "speech-builtin-model",
                    current_model_label,
                    selected_id.as_str(),
                    model_opts,
                    false,
                    meta.models.is_empty(),
                    210.0,
                    signals.open_dropdown,
                    signals.dropdown_search,
                    locale,
                    theme,
                    move |v| {
                        if !v.is_empty() {
                            b_model_sel.send(SettingsCommand::SetSpeechBuiltinModel(v));
                        }
                    },
                ));

        if active_dl_for_selected {
            let b_cancel = bridge.clone();
            model_controls = model_controls.child(secondary_btn(
                locale.tr("Cancel download", "取消下载", "取消下載"),
                Some(icons::x_mark()),
                false,
                true,
                32.0,
                theme,
                move || {
                    b_cancel.send(SettingsCommand::CancelSpeechDownload);
                },
            ));
        } else if !builtin_ready {
            let b_dl = bridge.clone();
            let dl_id = selected_id.clone();
            model_controls = model_controls.child(primary_btn(
                locale.tr("Download model", "下载模型", "下載模型"),
                Some(icons::download()),
                meta.download.is_some() || !meta.runtime_supported,
                32.0,
                theme,
                move || {
                    b_dl.send(SettingsCommand::DownloadSpeechModel(dl_id.clone()));
                },
            ));
        }

        rows.push(setting_row(
            locale.tr("Offline model", "离线语音模型", "離線語音模型"),
            Some(
                locale
                    .tr(
                        "Single-file GGUF model downloaded on demand into Vibex data directory with SHA-256 verification.",
                        "单文件 GGUF 权重按需下载并经 SHA-256 校验，音频完全留在本地。",
                        "單檔 GGUF 權重按需下載並經 SHA-256 校驗，音訊完全留在本機。",
                    )
                    .to_string(),
            ),
            model_controls.into_element(),
            stacked,
            false,
            theme,
        ));
    } else if speech.enabled && speech.stt_source == SpeechSttSource::LocalLoopback {
        let url_draft = signals.speech_local_url_draft.get();
        let dirty = url_draft.trim() != speech.local_base_url.trim();
        let b_url = bridge.clone();
        rows.push(setting_row(
            locale.tr("Local Whisper URL", "本机 Whisper 地址", "本機 Whisper 位址"),
            Some(
                locale
                    .tr(
                        "Loopback OpenAI-compatible transcription server (127.0.0.1 or localhost only).",
                        "本机 OpenAI 兼容语音转写服务地址（仅限 127.0.0.1 或 localhost）。",
                        "本機 OpenAI 相容語音轉寫服務位址（僅限 127.0.0.1 或 localhost）。",
                    )
                    .to_string(),
            ),
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(text_field(
                    signals.speech_local_url_draft,
                    "http://127.0.0.1:8178",
                    true,
                    false,
                    true,
                    Some(220.0),
                    theme,
                    move |v| signals.speech_local_url_draft.set(v),
                ))
                .child(primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    Some(icons::check()),
                    !dirty,
                    32.0,
                    theme,
                    move || {
                        let next = signals.speech_local_url_draft.get().trim().to_string();
                        b_url.send(SettingsCommand::SetSpeechLocalBaseUrl(next));
                    },
                ))
                .into_element(),
            stacked,
            false,
            theme,
        ));
    } else if speech.enabled && speech.stt_source == SpeechSttSource::Provider {
        let current_pid = speech.provider_profile_id.as_deref().unwrap_or("");
        let none_label = locale.tr("Select provider", "选择服务商", "選擇服務商");
        let mut provider_opts = vec![DropdownOption::new("", none_label)];
        for (pid, pname) in snap.speech_provider_profiles.iter() {
            provider_opts.push(DropdownOption::new(pid.clone(), pname.clone()));
        }
        let current_provider_label = if current_pid.is_empty() {
            none_label.to_string()
        } else {
            snap.speech_provider_profiles
                .iter()
                .find(|(pid, _)| pid == current_pid)
                .map(|(_, pname)| pname.clone())
                .unwrap_or_else(|| current_pid.to_string())
        };
        let b_prov = bridge.clone();
        let cur_model_for_select = speech.provider_model.clone();
        rows.push(setting_row(
            locale.tr("STT provider", "转写服务商", "轉寫服務商"),
            Some(
                locale
                    .tr(
                        "Reuse an OpenAI-compatible Provider Profile for /v1/audio/transcriptions.",
                        "复用支持 /v1/audio/transcriptions 的 OpenAI 兼容服务商配置。",
                        "重複使用支援 /v1/audio/transcriptions 的 OpenAI 相容服務商設定。",
                    )
                    .to_string(),
            ),
            select_dropdown(
                "speech-provider",
                current_provider_label,
                current_pid,
                provider_opts,
                false,
                snap.speech_provider_profiles.is_empty(),
                210.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    b_prov.send(SettingsCommand::SetSpeechProvider {
                        profile_id: (!v.is_empty()).then_some(v),
                        model: cur_model_for_select.clone(),
                    });
                },
            ),
            stacked,
            false,
            theme,
        ));

        let model_draft = signals.speech_provider_model_draft.get();
        let dirty = model_draft.trim() != speech.provider_model.trim();
        let b_model = bridge.clone();
        let cur_pid_for_save = speech.provider_profile_id.clone();
        rows.push(setting_row(
            locale.tr("STT model", "转写模型", "轉寫模型"),
            Some(
                locale
                    .tr(
                        "Transcription model identifier sent to the provider (default whisper-1).",
                        "发送给服务商的语音转写模型标识（默认 whisper-1）。",
                        "傳送給服務商的語音轉寫模型識別碼（預設 whisper-1）。",
                    )
                    .to_string(),
            ),
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(text_field(
                    signals.speech_provider_model_draft,
                    "whisper-1",
                    true,
                    false,
                    true,
                    Some(180.0),
                    theme,
                    move |v| signals.speech_provider_model_draft.set(v),
                ))
                .child(primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    Some(icons::check()),
                    !dirty,
                    32.0,
                    theme,
                    move || {
                        let next_model =
                            signals.speech_provider_model_draft.get().trim().to_string();
                        b_model.send(SettingsCommand::SetSpeechProvider {
                            profile_id: cur_pid_for_save.clone(),
                            model: next_model,
                        });
                    },
                ))
                .into_element(),
            stacked,
            false,
            theme,
        ));
    }

    let current_lang = speech.language.as_deref().unwrap_or("");
    let lang_opts = vec![
        DropdownOption::new("", locale.tr("Auto detect", "自动识别", "自動辨識")),
        DropdownOption::new("zh", locale.tr("Chinese (zh)", "中文 (zh)", "中文 (zh)")),
        DropdownOption::new("en", "English (en)"),
        DropdownOption::new("ja", "日本語 (ja)"),
    ];
    let current_lang_label = match current_lang {
        "zh" => locale
            .tr("Chinese (zh)", "中文 (zh)", "中文 (zh)")
            .to_string(),
        "en" => "English (en)".to_string(),
        "ja" => "日本語 (ja)".to_string(),
        "" => locale.tr("Auto detect", "自动识别", "自動辨識").to_string(),
        other => other.to_string(),
    };
    let b_lang = bridge.clone();
    rows.push(setting_row(
        locale.tr("Language hint", "识别语言", "辨識語言"),
        Some(
            locale
                .tr(
                    "Optional language hint passed to the speech-to-text engine.",
                    "传递给语音识别引擎的可选语言提示，留空则自动识别。",
                    "傳遞給語音辨識引擎的可選語言提示，留空則自動辨識。",
                )
                .to_string(),
        ),
        select_dropdown(
            "speech-language",
            current_lang_label,
            current_lang,
            lang_opts,
            false,
            !speech.enabled || speech.stt_source == SpeechSttSource::Off,
            170.0,
            signals.open_dropdown,
            signals.dropdown_search,
            locale,
            theme,
            move |v| {
                b_lang.send(SettingsCommand::SetSpeechLanguage(
                    (!v.is_empty()).then_some(v),
                ));
            },
        ),
        stacked,
        false,
        theme,
    ));

    // Active download progress banner inside the main card
    if let Some(dl) = meta.download.as_ref() {
        let ratio = if dl.total_bytes > 0 {
            ((dl.downloaded_bytes as f32) / (dl.total_bytes as f32)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let stage_label = match dl.stage.as_str() {
            "runtime" => locale.tr(
                "Downloading transcribe.cpp runtime",
                "正在下载 transcribe.cpp 推理引擎",
                "正在下載 transcribe.cpp 推理引擎",
            ),
            "vad" => locale.tr(
                "Downloading Silero VAD",
                "正在下载 Silero VAD 静音检测模型",
                "正在下載 Silero VAD 靜音偵測模型",
            ),
            _ => locale.tr(
                "Downloading GGUF speech model",
                "正在下载 GGUF 语音模型",
                "正在下載 GGUF 語音模型",
            ),
        };
        let progress_panel = view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(theme.surface_elevated)
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(format!("{stage_label} ({})", dl.model_id))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(format!(
                            "{} / {}",
                            format_speech_size_mb(dl.downloaded_bytes),
                            format_speech_size_mb(dl.total_bytes),
                        ))
                        .text_size(px(11.5))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .h(px(6.0))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .overflow_hidden()
                    .child(
                        view()
                            .h_full()
                            .w(relative(ratio.max(0.02)))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            .into_element();
        rows.push(progress_panel);
    }

    if let Some(err) = meta.last_error.as_ref().filter(|s| !s.trim().is_empty()) {
        rows.push(callout_banner(
            icons::alert_triangle(),
            err.clone(),
            theme.warning,
            None,
            theme,
        ));
    }

    let main_card = settings_card(Some(speech_title), None, None, rows, theme);

    // Card 2: Offline engine runtime, acceleration, idle auto-unload, and curated model list
    let mic_summary = match meta.default_input_device_name.as_deref() {
        Some(name) if meta.cpal_input_available => format!("cpal · {name}"),
        _ if meta.cpal_input_available => "cpal".to_string(),
        _ => locale
            .tr(
                "No default microphone detected",
                "未检测到默认麦克风设备",
                "未偵測到預設麥克風裝置",
            )
            .to_string(),
    };

    let rt_summary = if meta.runtime_installed {
        let vad_note = if meta.vad_installed {
            "Silero VAD v6.2"
        } else {
            locale.tr("VAD pending", "VAD 待下载", "VAD 待下載")
        };
        format!(
            "transcribe.cpp v{} · {vad_note} · {mic_summary}",
            meta.runtime_version
        )
    } else {
        format!(
            "{} · {mic_summary}",
            locale.tr(
                "transcribe.cpp runtime downloads automatically on first use",
                "首次使用或下载模型时将自动拉取 transcribe.cpp 推理引擎与 Silero VAD",
                "首次使用或下載模型時將自動拉取 transcribe.cpp 推理引擎與 Silero VAD",
            )
        )
    };

    let mut worker_controls = view().flex_row().items_center().gap(px(8.0));
    if let Some(loaded_id) = meta.loaded_model_id.as_ref() {
        let backend_tag = meta.loaded_backend.as_deref().unwrap_or("cpu");
        worker_controls = worker_controls.child(status_badge(
            format!("{loaded_id} · {backend_tag}"),
            theme.success,
        ));
        let b_unload = bridge.clone();
        worker_controls = worker_controls.child(secondary_btn(
            locale.tr("Unload now", "立即卸载", "立即卸載"),
            None,
            false,
            true,
            28.0,
            theme,
            move || {
                b_unload.send(SettingsCommand::UnloadSpeechWorker);
            },
        ));
    } else {
        worker_controls = worker_controls.child(status_badge(
            locale.tr("Worker idle", "未驻留内存", "未駐留記憶體"),
            theme.fg_muted,
        ));
    }
    let b_refresh = bridge.clone();
    worker_controls = worker_controls.child(ghost_btn(
        locale.tr("Refresh", "刷新", "重新整理"),
        Some(icons::refresh()),
        false,
        false,
        28.0,
        theme,
        move || {
            b_refresh.send(SettingsCommand::RefreshSpeechStatus);
        },
    ));

    let runtime_row = setting_row(
        locale.tr("Offline runtime", "离线推理引擎", "離線推理引擎"),
        Some(rt_summary),
        worker_controls.into_element(),
        stacked,
        false,
        theme,
    );

    let accel_idx = match speech.acceleration {
        SpeechAcceleration::Auto => 0,
        SpeechAcceleration::Cpu => 1,
    };
    let b_accel = bridge.clone();
    let accel_row = setting_row(
        locale.tr("Hardware acceleration", "硬件加速", "硬體加速"),
        Some(
            locale
                .tr(
                    "Auto prefers Metal or Vulkan and falls back to CPU automatically if GPU init fails.",
                    "自动模式优先使用 Metal / Vulkan，初始化失败时自动回退至 CPU。",
                    "自動模式優先使用 Metal / Vulkan，初始化失敗時自動回退至 CPU。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Auto (GPU/CPU)", "自动 (GPU/CPU)", "自動 (GPU/CPU)")),
                SegmentItem::text(locale.tr("CPU only", "仅 CPU", "僅 CPU")),
            ],
            accel_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let next = if idx == 1 {
                    SpeechAcceleration::Cpu
                } else {
                    SpeechAcceleration::Auto
                };
                b_accel.send(SettingsCommand::SetSpeechAcceleration(next));
            },
        ),
        stacked,
        false,
        theme,
    );

    let unload_val = match speech.idle_unload_secs {
        Some(0) => "0",
        Some(120) => "120",
        Some(300) => "300",
        Some(900) => "900",
        Some(3600) => "3600",
        None => "never",
        Some(_) => "900",
    };
    let unload_opts = vec![
        DropdownOption::new("0", locale.tr("Immediately", "用完即卸载", "用完即卸載")),
        DropdownOption::new("120", locale.tr("2 minutes", "2 分钟", "2 分鐘")),
        DropdownOption::new("300", locale.tr("5 minutes", "5 分钟", "5 分鐘")),
        DropdownOption::new("900", locale.tr("15 minutes", "15 分钟", "15 分鐘")),
        DropdownOption::new("3600", locale.tr("1 hour", "1 小时", "1 小時")),
        DropdownOption::new("never", locale.tr("Never", "从不卸载", "永不卸載")),
    ];
    let unload_label = unload_opts
        .iter()
        .find(|o| o.value == unload_val)
        .map(|o| o.label.clone())
        .unwrap_or_else(|| locale.tr("15 minutes", "15 分钟", "15 分鐘").to_string());
    let b_unload_cfg = bridge.clone();
    let unload_row = setting_row(
        locale.tr("Idle auto-unload", "空闲自动卸载", "閒置自動卸載"),
        Some(
            locale
                .tr(
                    "Automatically terminates the isolated speech worker process after inactivity to reclaim memory.",
                    "无语音活动超过设定时间后自动结束隔离推理进程以释放内存。",
                    "無語音活動超過設定時間後自動結束隔離推理程序以釋放記憶體。",
                )
                .to_string(),
        ),
        select_dropdown(
            "speech-idle-unload",
            unload_label,
            unload_val,
            unload_opts,
            false,
            false,
            170.0,
            signals.open_dropdown,
            signals.dropdown_search,
            locale,
            theme,
            move |v| {
                let secs = match v.as_str() {
                    "0" => Some(0),
                    "120" => Some(120),
                    "300" => Some(300),
                    "900" => Some(900),
                    "3600" => Some(3600),
                    "never" => None,
                    _ => Some(900),
                };
                b_unload_cfg.send(SettingsCommand::SetSpeechIdleUnloadSecs(secs));
            },
        ),
        stacked,
        false,
        theme,
    );

    let mut engine_rows: Vec<AnyElement> = vec![runtime_row, accel_row, unload_row];
    let any_downloading = meta.download.is_some();
    for model_row in &meta.models {
        engine_rows.push(render_speech_model_row(
            model_row,
            model_row.id == speech.builtin_model_id,
            any_downloading,
            stacked,
            locale,
            theme,
            &bridge,
        ));
    }

    let offline_card = settings_card(
        Some(locale.tr(
            "Offline engine & models",
            "内置离线引擎与模型",
            "內建離線引擎與模型",
        )),
        None,
        None,
        engine_rows,
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(main_card)
        .child(offline_card)
        .into_element()
}
