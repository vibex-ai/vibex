//! General, Appearance, Workbench, and Shortcuts settings pages for the NSH
//! Settings surface. Strictly borderless tonal color-block design.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_desktop_model::{
    BACKGROUND_IMAGE_MAX_DIM_PERCENT, BackgroundImageFit, CloseBehavior, EditorAutosaveMode,
    LocaleMode, MAX_EDITOR_AUTOSAVE_DELAY_MS, NetworkProxyMode, NewSessionLocation,
    PreviewWindowMode, RepoHubDefaultTab, SidebarHierarchyMode, StartupDestination, ThemeMode,
    WorkspaceStateScope,
};

use crate::{
    bridge::{
        LocalClientsStatusSnapshot, SettingsBridge, SettingsCommand, SettingsLocale,
        SettingsSnapshot, ShortcutCategory, ThemeSwatchColors,
    },
    controls::{
        DropdownOption, SegmentItem, callout_banner, card_block, ghost_btn, muted_pill,
        number_stepper, secondary_btn, segmented_control, select_dropdown, setting_row,
        settings_card, slider_control, status_badge, text_field, toggle_switch,
    },
    icons,
    state::{ActiveSettingsModal, SettingsUiSignals},
    theme::{SettingsTheme, mix_hsla, to_hsla, with_alpha},
};

fn is_highlighted(signals: SettingsUiSignals, title: &str) -> bool {
    signals
        .highlighted_title
        .get()
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case(title))
}

fn locale_options(locale: SettingsLocale) -> Vec<(LocaleMode, &'static str)> {
    vec![
        (
            LocaleMode::System,
            locale.tr("System default", "跟随系统", "跟隨系統"),
        ),
        (LocaleMode::En, "English"),
        (LocaleMode::ZhCn, "简体中文"),
        (LocaleMode::ZhTw, "繁體中文"),
        (LocaleMode::Ja, "日本語"),
        (LocaleMode::Ko, "한국어"),
        (LocaleMode::De, "Deutsch"),
        (LocaleMode::Fr, "Français"),
        (LocaleMode::Es, "Español"),
        (LocaleMode::PtBr, "Português (Brasil)"),
        (LocaleMode::Ru, "Русский"),
    ]
}

fn locale_mode_key(mode: LocaleMode) -> &'static str {
    match mode {
        LocaleMode::System => "system",
        LocaleMode::En => "en",
        LocaleMode::ZhCn => "zh-CN",
        LocaleMode::ZhTw => "zh-TW",
        LocaleMode::Ja => "ja",
        LocaleMode::Ko => "ko",
        LocaleMode::De => "de",
        LocaleMode::Fr => "fr",
        LocaleMode::Es => "es",
        LocaleMode::PtBr => "pt-BR",
        LocaleMode::Ru => "ru",
    }
}

fn locale_mode_from_key(key: &str) -> LocaleMode {
    match key {
        "en" => LocaleMode::En,
        "zh-CN" => LocaleMode::ZhCn,
        "zh-TW" => LocaleMode::ZhTw,
        "ja" => LocaleMode::Ja,
        "ko" => LocaleMode::Ko,
        "de" => LocaleMode::De,
        "fr" => LocaleMode::Fr,
        "es" => LocaleMode::Es,
        "pt-BR" => LocaleMode::PtBr,
        "ru" => LocaleMode::Ru,
        _ => LocaleMode::System,
    }
}

// ---------------------------------------------------------------------------
// 1. General
// ---------------------------------------------------------------------------

fn proxy_url_is_valid(raw: &str) -> bool {
    const MAX_PROXY_URL_CHARS: usize = 2_048;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_PROXY_URL_CHARS
        || trimmed.chars().any(char::is_whitespace)
    {
        return false;
    }
    let after_scheme = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "socks5" | "socks5h"
        ) {
            return false;
        }
        rest
    } else {
        trimmed
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty() {
        return false;
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() {
        return false;
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return false;
        };
        if ipv6.is_empty() {
            return false;
        }
        if tail.is_empty() {
            true
        } else if let Some(port) = tail.strip_prefix(':') {
            !port.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0)
        } else {
            false
        }
    } else if let Some((host, port)) = host_port.rsplit_once(':') {
        !host.is_empty() && !port.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0)
    } else {
        true
    }
}

fn proxy_url_validation_error(raw: &str, locale: SettingsLocale) -> Option<&'static str> {
    if raw.trim().is_empty() {
        Some(locale.tr(
            "Enter a proxy address to use a custom proxy.",
            "使用自定义代理前请输入代理地址。",
            "使用自訂代理前請輸入代理位址。",
        ))
    } else if !proxy_url_is_valid(raw) {
        Some(locale.tr(
            "Enter a valid http(s) or socks5 proxy address.",
            "请输入有效的 http(s) 或 socks5 代理地址。",
            "請輸入有效的 http(s) 或 socks5 代理位址。",
        ))
    } else {
        None
    }
}

pub fn render_general_page(
    snap_sig: Signal<SettingsSnapshot>,
    stacked_sig: Memo<bool>,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let proxy_is_custom =
        computed(move || snap_sig.get().network_proxy.mode == NetworkProxyMode::Custom);

    // -- Basics & Notifications cards (reactive to snapshot) --
    let b_top = bridge.clone();
    let top_cards = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let behavior = &snap.desktop_behavior;

        let lang_opts = locale_options(locale);
        let current_lang_label = lang_opts
            .iter()
            .find(|(m, _)| *m == snap.appearance.locale)
            .map(|(_, l)| *l)
            .unwrap_or("English");
        let lang_dropdown_opts: Vec<DropdownOption> = lang_opts
            .iter()
            .map(|(m, l)| DropdownOption::new(locale_mode_key(*m), *l))
            .collect();
        let b_lang = b_top.clone();
        let lang_title = locale.tr("Language", "语言", "語言");
        let lang_row = setting_row(
            lang_title,
            Some(
                locale
                    .tr(
                        "Display language used across menus, settings, and prompts.",
                        "菜单、设置与提示使用的界面语言。",
                        "選單、設定與提示使用的介面語言。",
                    )
                    .to_string(),
            ),
            select_dropdown(
                "general-language",
                current_lang_label,
                locale_mode_key(snap.appearance.locale),
                lang_dropdown_opts,
                false,
                false,
                190.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |val| b_lang.send(SettingsCommand::SetLocale(locale_mode_from_key(&val))),
            ),
            stacked,
            is_highlighted(signals, lang_title),
            theme,
        );

        let close_idx = match behavior.close_behavior {
            CloseBehavior::RunInBackground => 0,
            CloseBehavior::Quit => 1,
        };
        let b_close = b_top.clone();
        let close_title = locale.tr("When closing the window", "关闭窗口时", "關閉視窗時");
        let close_row = setting_row(
            close_title,
            Some(
                locale
                    .tr(
                        "Keep Vibex running in the system tray or quit the application.",
                        "让 Vibex 保留在系统托盘后台运行，或直接退出应用。",
                        "讓 Vibex 保留在系統匣背景執行，或直接結束應用程式。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Run in background", "后台运行", "背景執行")),
                    SegmentItem::text(locale.tr("Quit Vibex", "退出 Vibex", "結束 Vibex")),
                ],
                close_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let next = if idx == 0 {
                        CloseBehavior::RunInBackground
                    } else {
                        CloseBehavior::Quit
                    };
                    b_close.send(SettingsCommand::SetCloseBehavior(next));
                },
            ),
            stacked,
            is_highlighted(signals, close_title),
            theme,
        );

        let startup_idx = match behavior.startup_destination {
            StartupDestination::RestoreWorkbench => 0,
            StartupDestination::NewSession => 1,
        };
        let b_startup = b_top.clone();
        let startup_title = locale.tr("On startup", "启动时", "啟動時");
        let startup_row = setting_row(
            startup_title,
            Some(
                locale
                    .tr(
                        "Choose whether Vibex restores your previous workspace or opens a fresh session.",
                        "选择启动时恢复上次工作区还是打开新建会话页。",
                        "選擇啟動時還原上次工作區或是開啟新工作階段頁。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Restore workspace", "恢复工作区", "還原工作區")),
                    SegmentItem::text(locale.tr("New session", "新建会话", "新增工作階段")),
                ],
                startup_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let next = if idx == 0 {
                        StartupDestination::RestoreWorkbench
                    } else {
                        StartupDestination::NewSession
                    };
                    b_startup.send(SettingsCommand::SetStartupDestination(next));
                },
            ),
            stacked,
            is_highlighted(signals, startup_title),
            theme,
        );

        let b_login = b_top.clone();
        let launch_login = behavior.launch_at_login;
        let login_title = locale.tr("Launch at login", "开机自动启动", "登入時自動啟動");
        let login_row = setting_row(
            login_title,
            Some(
                locale
                    .tr(
                        "Start Vibex automatically when you sign in to your computer.",
                        "登录系统时自动启动 Vibex。",
                        "登入系統時自動啟動 Vibex。",
                    )
                    .to_string(),
            ),
            toggle_switch(launch_login, false, theme, move || {
                b_login.send(SettingsCommand::SetLaunchAtLogin(!launch_login));
            }),
            stacked,
            is_highlighted(signals, login_title),
            theme,
        );

        let b_onboard = b_top.clone();
        let guide_title = locale.tr("Setup guide", "新手引导", "設定指南");
        let guide_row = setting_row(
            guide_title,
            Some(
                locale
                    .tr(
                        "Revisit the first-launch walkthrough for themes, agents, and providers.",
                        "重新查看外观、Agent 与模型供应商初始化引导。",
                        "重新檢視外觀、Agent 與模型供應商初始化引導。",
                    )
                    .to_string(),
            ),
            secondary_btn(
                locale.tr("Open guide", "打开引导", "開啟引導"),
                Some(icons::external_link()),
                false,
                true,
                30.0,
                theme,
                move || b_onboard.send(SettingsCommand::OpenOnboarding),
            ),
            stacked,
            is_highlighted(signals, guide_title),
            theme,
        );

        let basics_card = settings_card(
            Some(locale.tr("Application", "应用基础", "應用程式基礎")),
            None,
            None,
            vec![lang_row, close_row, startup_row, login_row, guide_row],
            theme,
        );

        let b_notif = b_top.clone();
        let notif_enabled = behavior.notifications_enabled;
        let notif_title = locale.tr("System notifications", "系统通知", "系統通知");
        let notif_card = settings_card(
            Some(locale.tr("Notifications", "通知", "通知")),
            None,
            None,
            vec![setting_row(
                notif_title,
                Some(
                    locale
                        .tr(
                            "Master switch for desktop notifications. Fine-grained Agent alerts live in Session.",
                            "桌面通知总开关。具体的 Agent 事件提醒可在“会话”中分别配置。",
                            "桌面通知總開關。細部 Agent 事件提醒可在「工作階段」中個別設定。",
                        )
                        .to_string(),
                ),
                toggle_switch(notif_enabled, false, theme, move || {
                    b_notif.send(SettingsCommand::SetNotificationsEnabled(!notif_enabled));
                }),
                stacked,
                is_highlighted(signals, notif_title),
                theme,
            )],
            theme,
        );

        view()
            .flex_col()
            .w_full()
            .gap(px(20.0))
            .child(basics_card)
            .child(notif_card)
            .into_element()
    })
    .into_element();

    // -- Network proxy card (stably mounted custom URL & bypass inputs) --
    let b_proxy_row = bridge.clone();
    let proxy_mode_row = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let proxy_idx = match snap.network_proxy.mode {
            NetworkProxyMode::System => 0,
            NetworkProxyMode::Direct => 1,
            NetworkProxyMode::Custom => 2,
        };
        let b_proxy_mode = b_proxy_row.clone();
        let proxy_title = locale.tr("Network proxy", "网络代理", "網路代理");
        setting_row(
            proxy_title,
            Some(
                locale
                    .tr(
                        "Outbound proxy used by the desktop runtime and Agent HTTP traffic.",
                        "桌面运行时与 Agent 出站 HTTP 请求使用的网络代理。",
                        "桌面執行階段與 Agent 出站 HTTP 請求使用的網路代理。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("System", "系统", "系統")),
                    SegmentItem::text(locale.tr("Direct", "直连", "直連")),
                    SegmentItem::text(locale.tr("Custom", "自定义", "自訂")),
                ],
                proxy_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let mode = match idx {
                        1 => NetworkProxyMode::Direct,
                        2 => NetworkProxyMode::Custom,
                        _ => NetworkProxyMode::System,
                    };
                    b_proxy_mode.send(SettingsCommand::SetNetworkProxyMode(mode));
                },
            ),
            stacked,
            is_highlighted(signals, proxy_title),
            theme,
        )
    })
    .into_element();

    let b_proxy_custom = bridge.clone();
    let proxy_custom_block = dynamic(move || {
        if !proxy_is_custom.get() {
            return view().into_element();
        }
        let b_url = b_proxy_custom.clone();
        let b_bypass = b_proxy_custom.clone();
        let b_test_outer = b_proxy_custom.clone();

        let test_btn = dynamic(move || {
            let testing = snap_sig.get().proxy_testing;
            let draft = signals.proxy_url_draft.get();
            let invalid = proxy_url_validation_error(&draft, locale).is_some();
            let b_test = b_test_outer.clone();
            secondary_btn(
                if testing {
                    locale.tr("Testing", "测试中", "測試中")
                } else {
                    locale.tr("Test", "测试", "測試")
                },
                Some(icons::plug()),
                testing || invalid,
                true,
                32.0,
                theme,
                move || b_test.send(SettingsCommand::TestNetworkProxy),
            )
        });

        let validation_msg = dynamic(move || {
            let draft = signals.proxy_url_draft.get();
            if let Some(err) = proxy_url_validation_error(&draft, locale) {
                text(err)
                    .text_size(px(11.0))
                    .text_color(theme.danger)
                    .into_element()
            } else {
                view().into_element()
            }
        });

        let custom_form = view()
            .flex_col()
            .w_full()
            .gap(px(10.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr("Proxy URL", "代理地址", "代理網址"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(view().flex_1().min_w(px(0.0)).child(text_field(
                                move || signals.proxy_url_draft.get(),
                                "http://127.0.0.1:7890",
                                true,
                                false,
                                false,
                                None,
                                theme,
                                move |v| {
                                    signals.proxy_url_draft.set(v.clone());
                                    b_url.send(SettingsCommand::SetNetworkProxyUrl(v));
                                },
                            )))
                            .child(test_btn),
                    )
                    .child(validation_msg),
            )
            .child(
                view()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr("Bypass hosts", "绕过列表", "繞過清單"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(text_field(
                        move || signals.proxy_bypass_draft.get(),
                        "localhost,127.0.0.1,::1,<local>",
                        true,
                        false,
                        false,
                        None,
                        theme,
                        move |v| {
                            signals.proxy_bypass_draft.set(v.clone());
                            b_bypass.send(SettingsCommand::SetNetworkProxyBypass(v));
                        },
                    )),
            )
            .into_element();
        card_block(custom_form, false, theme)
    })
    .into_element();

    let proxy_card = settings_card(
        Some(locale.tr("Network", "网络", "網路")),
        None,
        None,
        vec![proxy_mode_row, proxy_custom_block],
        theme,
    );

    // -- Vibex TUI local clients card --
    let b_tui_card = bridge.clone();
    let tui_card = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let tui_title = locale.tr(
            "Vibex TUI local clients",
            "Vibex TUI 本地客户端",
            "Vibex TUI 本地用戶端",
        );
        let b_tui_refresh = b_tui_card.clone();
        let mut tui_rows = Vec::new();
        match &snap.local_clients {
            LocalClientsStatusSnapshot::Loading => {
                tui_rows.push(setting_row(
                    tui_title,
                    Some(
                        locale
                            .tr(
                                "Checking local TUI listener status…",
                                "正在读取本地 TUI 监听状态…",
                                "正在讀取本地 TUI 監聽狀態…",
                            )
                            .to_string(),
                    ),
                    status_badge(locale.tr("Checking", "检查中", "檢查中"), theme.fg_muted)
                        .into_element(),
                    stacked,
                    is_highlighted(signals, tui_title),
                    theme,
                ));
            }
            LocalClientsStatusSnapshot::Unavailable => {
                tui_rows.push(setting_row(
                    tui_title,
                    Some(
                        locale
                            .tr(
                                "Local TUI client listener is unavailable in this runtime mode.",
                                "当前运行时模式下本地 TUI 监听不可用。",
                                "目前執行階段模式下本地 TUI 監聽不可用。",
                            )
                            .to_string(),
                    ),
                    status_badge(locale.tr("Unavailable", "不可用", "不可用"), theme.fg_muted)
                        .into_element(),
                    stacked,
                    is_highlighted(signals, tui_title),
                    theme,
                ));
            }
            LocalClientsStatusSnapshot::Ready {
                enabled,
                running,
                busy,
                address,
                port_conflict,
                error,
            } => {
                let is_enabled = *enabled;
                let is_busy = *busy;
                let b_toggle = b_tui_card.clone();
                let status_el = if *running {
                    let label = address
                        .as_deref()
                        .map(|a| format!("{} · {a}", locale.tr("Listening", "监听中", "監聽中")))
                        .unwrap_or_else(|| locale.tr("Listening", "监听中", "監聽中").to_string());
                    status_badge(label, theme.success).into_element()
                } else if is_enabled {
                    status_badge(locale.tr("Stopped", "未运行", "未執行"), theme.warning)
                        .into_element()
                } else {
                    status_badge(locale.tr("Off", "已关闭", "已關閉"), theme.fg_muted)
                        .into_element()
                };

                tui_rows.push(setting_row(
                    tui_title,
                    Some(
                        locale
                            .tr(
                                "Allow `vibex-tui` running on this machine to attach to the desktop runtime over loopback.",
                                "允许本机运行的 `vibex-tui` 通过回环地址连接到桌面运行时。",
                                "允許本機執行的 `vibex-tui` 透過本機回環位址連線至桌面執行階段。",
                            )
                            .to_string(),
                    ),
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(status_el)
                        .child(toggle_switch(is_enabled, is_busy, theme, move || {
                            b_toggle.send(SettingsCommand::SetLocalClientsEnabled(!is_enabled));
                        }))
                        .into_element(),
                    stacked,
                    is_highlighted(signals, tui_title),
                    theme,
                ));

                if let Some(conflict) = port_conflict {
                    tui_rows.push(card_block(
                        callout_banner(
                            icons::alert_triangle(),
                            conflict,
                            theme.warning,
                            None,
                            theme,
                        ),
                        false,
                        theme,
                    ));
                }
                if let Some(err) = error {
                    tui_rows.push(card_block(
                        callout_banner(icons::x_circle(), err, theme.danger, None, theme),
                        false,
                        theme,
                    ));
                }
            }
        }

        settings_card(
            Some(locale.tr("Local clients", "本地客户端", "本地用戶端")),
            None,
            Some(ghost_btn(
                locale.tr("Refresh", "刷新", "重新整理"),
                Some(icons::refresh()),
                false,
                false,
                26.0,
                theme,
                move || b_tui_refresh.send(SettingsCommand::RefreshLocalClients),
            )),
            tui_rows,
            theme,
        )
    })
    .into_element();

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(top_cards)
        .child(proxy_card)
        .child(tui_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 2. Appearance (Visual mode preview cards + 36-theme grid + wallpaper + fonts)
// ---------------------------------------------------------------------------

fn pct(v: f32) -> DefiniteLength {
    relative(v / 100.0)
}

fn render_mini_workbench_face(sw: ThemeSwatchColors) -> View {
    let bg = to_hsla(sw.background);
    let sidebar = to_hsla(sw.sidebar);
    let sidebar_accent = to_hsla(sw.sidebar_accent);
    let card = to_hsla(sw.card);
    let primary = to_hsla(sw.primary);
    let line = with_alpha(to_hsla(sw.muted_line), 0.42);
    let line_soft = with_alpha(to_hsla(sw.muted_line), 0.28);

    view()
        .size_full()
        .flex_row()
        .bg(bg)
        .overflow_hidden()
        .child(
            view()
                .w(px(34.0))
                .h_full()
                .flex_shrink_0()
                .flex_col()
                .gap(px(4.0))
                .p(px(6.0))
                .bg(sidebar)
                .child(
                    view()
                        .w_full()
                        .h(px(6.0))
                        .rounded(px(2.0))
                        .bg(sidebar_accent),
                )
                .child(view().w(pct(82.0)).h(px(3.0)).rounded_full().bg(line))
                .child(view().w(pct(64.0)).h(px(3.0)).rounded_full().bg(line_soft))
                .child(view().w(pct(76.0)).h(px(3.0)).rounded_full().bg(line_soft)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_col()
                .justify_between()
                .p(px(6.0))
                .gap(px(5.0))
                .child(
                    view()
                        .w_full()
                        .flex_1()
                        .rounded(px(4.0))
                        .bg(card)
                        .p(px(5.0))
                        .flex_col()
                        .gap(px(3.5))
                        .child(view().w(pct(70.0)).h(px(3.0)).rounded_full().bg(line))
                        .child(view().w(pct(48.0)).h(px(3.0)).rounded_full().bg(line_soft)),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(14.0))
                        .rounded(px(4.0))
                        .bg(card)
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(view().w(pct(55.0)).h(px(3.0)).rounded_full().bg(line_soft))
                        .child(view().w(px(14.0)).h(px(6.0)).rounded_full().bg(primary)),
                ),
        )
}

fn render_mode_preview_card(
    label: &'static str,
    mode: ThemeMode,
    active: bool,
    light_sw: ThemeSwatchColors,
    dark_sw: ThemeSwatchColors,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let preview = match mode {
        ThemeMode::Light => render_mini_workbench_face(light_sw),
        ThemeMode::Dark => render_mini_workbench_face(dark_sw),
        ThemeMode::System => view()
            .size_full()
            .flex_row()
            .overflow_hidden()
            .child(
                view()
                    .w(pct(50.0))
                    .h_full()
                    .overflow_hidden()
                    .child(render_mini_workbench_face(light_sw)),
            )
            .child(
                view()
                    .w(pct(50.0))
                    .h_full()
                    .overflow_hidden()
                    .child(render_mini_workbench_face(dark_sw)),
            ),
    };

    let card_bg = if active {
        theme.tinted_surface(theme.primary)
    } else {
        theme.nested_tile_bg()
    };
    let hover_bg = if active {
        card_bg
    } else {
        mix_hsla(card_bg, theme.fg, if theme.dark { 0.06 } else { 0.04 })
    };

    button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(8.0))
        .p(px(8.0))
        .rounded(px(11.0))
        .bg(card_bg)
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(
            view()
                .w_full()
                .h(px(82.0))
                .rounded(px(7.0))
                .overflow_hidden()
                .child(preview),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(2.0))
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { theme.primary } else { theme.fg }),
                )
                .children(active.then(|| {
                    svg(icons::check())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.primary)
                })),
        )
        .into_element()
}

fn render_theme_swatch_tile(
    sw: ThemeSwatchColors,
    is_dark_variant: bool,
    active: bool,
    theme: SettingsTheme,
    on_select: impl Fn() + 'static,
) -> AnyElement {
    let bg = to_hsla(sw.background);
    let sidebar = to_hsla(sw.sidebar);
    let sidebar_accent = to_hsla(sw.sidebar_accent);
    let card = to_hsla(sw.card);
    let primary = to_hsla(sw.primary);
    let line = with_alpha(to_hsla(sw.muted_line), 0.45);
    let badge_bg = if active {
        theme.primary
    } else {
        with_alpha(card, 0.92)
    };
    let badge_fg = if active {
        theme.primary_fg
    } else {
        with_alpha(to_hsla(sw.muted_line), 0.9)
    };

    button()
        .on_press(on_select)
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h(px(46.0))
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(bg)
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(|s| s.opacity(0.92))
        .child(
            view()
                .size_full()
                .flex_row()
                .child(
                    view()
                        .w(pct(28.0))
                        .h_full()
                        .flex_shrink_0()
                        .flex_col()
                        .gap(px(3.0))
                        .p(px(4.0))
                        .bg(sidebar)
                        .child(view().w_full().h(px(3.0)).rounded_full().bg(sidebar_accent))
                        .child(view().w(pct(75.0)).h(px(2.0)).rounded_full().bg(line))
                        .child(view().w(pct(55.0)).h(px(2.0)).rounded_full().bg(line)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .flex_col()
                        .justify_between()
                        .p(px(5.0))
                        .child(
                            view()
                                .w_full()
                                .h(px(16.0))
                                .rounded(px(3.0))
                                .bg(card)
                                .p(px(3.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(view().w(pct(65.0)).h(px(2.0)).rounded_full().bg(line))
                                .child(view().w(pct(45.0)).h(px(2.0)).rounded_full().bg(line)),
                        )
                        .child(view().w(px(14.0)).h(px(4.0)).rounded_full().bg(primary)),
                ),
        )
        .child(
            view()
                .absolute()
                .right(px(4.0))
                .bottom(px(4.0))
                .size(px(18.0))
                .rounded(px(5.0))
                .bg(badge_bg)
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    svg(if is_dark_variant {
                        icons::moon()
                    } else {
                        icons::sun()
                    })
                    .size(px(10.0))
                    .flex_shrink_0()
                    .text_color(badge_fg),
                ),
        )
        .into_element()
}

pub fn render_appearance_page(
    snap: &SettingsSnapshot,
    page_width: f32,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let app = &snap.appearance;

    // -- 1. Color scheme visual preview cards --
    let scheme_title = locale.tr("Color scheme", "配色模式", "配色模式");
    let b_sys = bridge.clone();
    let b_light = bridge.clone();
    let b_dark = bridge.clone();
    let mode_cards = view()
        .flex_row()
        .w_full()
        .gap(px(10.0))
        .child(render_mode_preview_card(
            locale.tr("System", "跟随系统", "跟隨系統"),
            ThemeMode::System,
            app.theme == ThemeMode::System,
            snap.active_light_swatch,
            snap.active_dark_swatch,
            theme,
            move || b_sys.send(SettingsCommand::SetThemeMode(ThemeMode::System)),
        ))
        .child(render_mode_preview_card(
            locale.tr("Light", "浅色", "淺色"),
            ThemeMode::Light,
            app.theme == ThemeMode::Light,
            snap.active_light_swatch,
            snap.active_dark_swatch,
            theme,
            move || b_light.send(SettingsCommand::SetThemeMode(ThemeMode::Light)),
        ))
        .child(render_mode_preview_card(
            locale.tr("Dark", "深色", "深色"),
            ThemeMode::Dark,
            app.theme == ThemeMode::Dark,
            snap.active_light_swatch,
            snap.active_dark_swatch,
            theme,
            move || b_dark.send(SettingsCommand::SetThemeMode(ThemeMode::Dark)),
        ))
        .into_element();

    let scheme_card = settings_card(
        Some(scheme_title),
        Some(locale.tr(
            "Choose light, dark, or automatic system appearance.",
            "选择浅色、深色或随系统自动切换的外观。",
            "選擇淺色、深色或隨系統自動切換的外觀。",
        )),
        None,
        vec![card_block(
            mode_cards,
            is_highlighted(signals, scheme_title),
            theme,
        )],
        theme,
    );

    // -- 2. Themes palette grid --
    let themes_title = locale.tr("Themes", "主题配色", "主題配色");
    let cols = if page_width >= 560.0 {
        3
    } else if page_width >= 340.0 {
        2
    } else {
        1
    };
    let expanded = signals.themes_expanded.get();
    let total_cards = snap.theme_palette_cards.len();
    let visible_count = if expanded {
        total_cards
    } else {
        total_cards.min(cols * 2)
    };

    let mut grid_rows = view().flex_col().w_full().gap(px(10.0));
    let visible_slice = &snap.theme_palette_cards[..visible_count];
    for chunk in visible_slice.chunks(cols) {
        let mut row_el = view().flex_row().w_full().gap(px(10.0));
        for card in chunk {
            let light_active = card
                .light
                .as_ref()
                .is_some_and(|v| v.id == snap.active_light_theme_id);
            let dark_active = card
                .dark
                .as_ref()
                .is_some_and(|v| v.id == snap.active_dark_theme_id);
            let any_active = light_active || dark_active;

            let card_bg = if any_active {
                theme.tinted_surface(theme.primary)
            } else {
                theme.nested_tile_bg()
            };
            let card_hover = mix_hsla(card_bg, theme.fg, if theme.dark { 0.06 } else { 0.04 });

            let pair_light = card.light.as_ref().map(|v| v.id.clone());
            let pair_dark = card.dark.as_ref().map(|v| v.id.clone());
            let b_pair = bridge.clone();

            let mut swatches = view().flex_row().w_full().gap(px(6.0));
            if let Some(lv) = &card.light {
                let lid = lv.id.clone();
                let b_l = bridge.clone();
                swatches = swatches.child(render_theme_swatch_tile(
                    lv.colors,
                    false,
                    light_active,
                    theme,
                    move || {
                        b_l.send(SettingsCommand::SetThemeVariant {
                            is_dark: false,
                            theme_id: lid.clone(),
                        });
                    },
                ));
            }
            if let Some(dv) = &card.dark {
                let did = dv.id.clone();
                let b_d = bridge.clone();
                swatches = swatches.child(render_theme_swatch_tile(
                    dv.colors,
                    true,
                    dark_active,
                    theme,
                    move || {
                        b_d.send(SettingsCommand::SetThemeVariant {
                            is_dark: true,
                            theme_id: did.clone(),
                        });
                    },
                ));
            }

            let tile = button()
                .on_press(move || {
                    b_pair.send(SettingsCommand::SetThemePair {
                        light_id: pair_light.clone(),
                        dark_id: pair_dark.clone(),
                    });
                })
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(8.0))
                .p(px(9.0))
                .rounded(px(10.0))
                .bg(card_bg)
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(card_hover))
                .child(swatches)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(card.family_name.clone())
                                .text_size(px(12.0))
                                .font_weight(if any_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if any_active { theme.primary } else { theme.fg })
                                .truncate(),
                        )
                        .children(any_active.then(|| {
                            svg(icons::check())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(theme.primary)
                        })),
                );
            row_el = row_el.child(tile);
        }
        // Pad incomplete final row to preserve uniform card widths
        for _ in chunk.len()..cols {
            row_el = row_el.child(view().flex_1().min_w(px(0.0)));
        }
        grid_rows = grid_rows.child(row_el);
    }

    let expand_btn = (total_cards > cols * 2).then(|| {
        ghost_btn(
            if expanded {
                locale.tr("Show less", "收起主题", "收合主題")
            } else {
                locale.tr("Show all themes", "展开全部主题", "展開全部主題")
            },
            Some(if expanded {
                icons::chevron_up()
            } else {
                icons::chevron_down()
            }),
            false,
            false,
            26.0,
            theme,
            move || signals.themes_expanded.set(!expanded),
        )
    });

    let themes_card = settings_card(
        Some(themes_title),
        Some(locale.tr(
            "Click a theme card to apply the pair, or click a light/dark tile to mix palettes.",
            "点击主题卡片应用配对主题，或单独点击浅色/深色色块自由混搭。",
            "點擊主題卡片套用配對主題，或單獨點擊淺色/深色色塊自由混搭。",
        )),
        expand_btn,
        vec![card_block(
            grid_rows.into_element(),
            is_highlighted(signals, themes_title),
            theme,
        )],
        theme,
    );

    // -- 3. Background image --
    let bg_title = locale.tr("Background image", "背景图片", "背景圖片");
    let has_bg = snap.appearance.background_image.is_configured();
    let thumb = if let Some(path) = &snap.background_image_resolved_path {
        view()
            .size(px(36.0))
            .rounded(px(8.0))
            .overflow_hidden()
            .flex_shrink_0()
            .bg(theme.nested_tile_bg())
            .child(image(ImageSrc::from(path.clone())).size(px(36.0)))
            .into_element()
    } else {
        view()
            .size(px(36.0))
            .rounded(px(8.0))
            .flex_shrink_0()
            .bg(theme.segmented_track(true))
            .flex_row()
            .items_center()
            .justify_center()
            .child(
                svg(icons::palette())
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            )
            .into_element()
    };

    let b_pick_bg = bridge.clone();
    let b_clear_bg = bridge.clone();
    let mut bg_controls = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(thumb)
        .child(secondary_btn(
            if has_bg {
                locale.tr("Replace", "更换图片", "更換圖片")
            } else {
                locale.tr("Choose image", "选择图片", "選擇圖片")
            },
            Some(icons::upload()),
            false,
            true,
            30.0,
            theme,
            move || b_pick_bg.send(SettingsCommand::PickBackgroundImage),
        ));
    if has_bg {
        bg_controls = bg_controls.child(ghost_btn(
            locale.tr("Clear", "清除", "清除"),
            Some(icons::x_mark()),
            false,
            false,
            30.0,
            theme,
            move || b_clear_bg.send(SettingsCommand::ClearBackgroundImage),
        ));
    }

    let mut bg_rows = vec![setting_row(
        bg_title,
        Some(
            locale
                .tr(
                    "Paint a custom image or animated GIF/WebP behind the workbench.",
                    "在工作台背景显示自定义图片或动态 GIF/WebP。",
                    "在工作台背景顯示自訂圖片或動態 GIF/WebP。",
                )
                .to_string(),
        ),
        bg_controls.into_element(),
        stacked,
        is_highlighted(signals, bg_title),
        theme,
    )];

    if has_bg {
        let fit_idx = match app.background_image.fit {
            BackgroundImageFit::Cover => 0,
            BackgroundImageFit::Contain => 1,
            BackgroundImageFit::Fill => 2,
        };
        let b_fit = bridge.clone();
        bg_rows.push(setting_row(
            locale.tr("Image fit", "图片填充", "圖片填滿"),
            None,
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Cover", "铺满", "鋪滿")),
                    SegmentItem::text(locale.tr("Contain", "完整", "完整")),
                    SegmentItem::text(locale.tr("Fill", "拉伸", "拉伸")),
                ],
                fit_idx,
                true,
                28.0,
                false,
                theme,
                move |idx| {
                    let fit = match idx {
                        1 => BackgroundImageFit::Contain,
                        2 => BackgroundImageFit::Fill,
                        _ => BackgroundImageFit::Cover,
                    };
                    b_fit.send(SettingsCommand::SetBackgroundImageFit(fit));
                },
            ),
            stacked,
            false,
            theme,
        ));

        let max_dim = f32::from(BACKGROUND_IMAGE_MAX_DIM_PERCENT);
        let dim = app
            .background_image
            .dim_percent
            .min(BACKGROUND_IMAGE_MAX_DIM_PERCENT);
        let b_dim = bridge.clone();
        bg_rows.push(setting_row(
            locale.tr("Image veil", "背景遮罩", "背景遮罩"),
            Some(
                locale
                    .tr(
                        "Blend the theme page color over the image to keep text legible.",
                        "在图片上叠加主题背景遮罩，保证文字清晰可读。",
                        "在圖片上疊加主題背景遮罩，確保文字清晰可讀。",
                    )
                    .to_string(),
            ),
            slider_control(
                f32::from(dim),
                0.0,
                max_dim,
                5.0,
                format!("{dim}%"),
                false,
                theme,
                move |v| {
                    b_dim.send(SettingsCommand::SetBackgroundImageDimPercent(
                        v.round().clamp(0.0, max_dim) as u8,
                    ));
                },
            ),
            stacked,
            false,
            theme,
        ));
    }

    let bg_card = settings_card(
        Some(locale.tr("Wallpaper", "背景壁纸", "背景桌布")),
        None,
        None,
        bg_rows,
        theme,
    );

    // -- 4. Display --
    let scale = app.window_scale_percent;
    let b_scale = bridge.clone();
    let scale_title = locale.tr("Window scale", "窗口缩放", "視窗縮放");
    let scale_row = setting_row(
        scale_title,
        Some(
            locale
                .tr(
                    "Adjust global interface density (75% – 200%).",
                    "调整全局界面缩放比例（75% – 200%）。",
                    "調整全域介面縮放比例（75% – 200%）。",
                )
                .to_string(),
        ),
        slider_control(
            f32::from(scale),
            75.0,
            200.0,
            5.0,
            format!("{scale}%"),
            false,
            theme,
            move |v| {
                b_scale.send(SettingsCommand::SetWindowScalePercent(
                    v.round().clamp(75.0, 200.0) as u16,
                ));
            },
        ),
        stacked,
        is_highlighted(signals, scale_title),
        theme,
    );

    let reduced = app.reduced_motion;
    let b_reduced = bridge.clone();
    let reduced_title = locale.tr("Reduced motion", "减弱动态效果", "減少動態效果");
    let reduced_row = setting_row(
        reduced_title,
        Some(
            locale
                .tr(
                    "Disable non-essential animations and transitions.",
                    "关闭非必要的界面过渡与动画效果。",
                    "關閉非必要的介面過場與動畫效果。",
                )
                .to_string(),
        ),
        toggle_switch(reduced, false, theme, move || {
            b_reduced.send(SettingsCommand::SetReducedMotion(!reduced));
        }),
        stacked,
        is_highlighted(signals, reduced_title),
        theme,
    );

    let arena = app.show_home_arena;
    let b_arena = bridge.clone();
    let arena_title = locale.tr("Home arena", "首页竞技场", "首頁競技場");
    let arena_row = setting_row(
        arena_title,
        Some(
            locale
                .tr(
                    "Render the ambient arena backdrop on the new-session home.",
                    "在新建会话首页显示轻量氛围竞技场背景。",
                    "在新增工作階段首頁顯示氛圍競技場背景。",
                )
                .to_string(),
        ),
        toggle_switch(arena, false, theme, move || {
            b_arena.send(SettingsCommand::SetShowHomeArena(!arena));
        }),
        stacked,
        is_highlighted(signals, arena_title),
        theme,
    );

    let pause_inactive = app.pause_inactive_animation;
    let b_pause = bridge.clone();
    let pause_title = locale.tr(
        "Pause animation when inactive",
        "窗口失焦时暂停动画",
        "視窗非使用中時暫停動畫",
    );
    let pause_row = setting_row(
        pause_title,
        Some(
            locale
                .tr(
                    "Stop driving background repaints while Vibex is not the active window.",
                    "当 Vibex 处于后台时停止动画重绘以节省电量。",
                    "當 Vibex 處於背景時停止動畫重繪以節省電量。",
                )
                .to_string(),
        ),
        toggle_switch(pause_inactive, false, theme, move || {
            b_pause.send(SettingsCommand::SetPauseInactiveAnimation(!pause_inactive));
        }),
        stacked,
        is_highlighted(signals, pause_title),
        theme,
    );

    let hc = app.high_contrast;
    let b_hc = bridge.clone();
    let hc_title = locale.tr("High contrast", "高对比度", "高對比度");
    let hc_row = setting_row(
        hc_title,
        Some(
            locale
                .tr(
                    "Increase foreground and control contrast across surfaces.",
                    "提升文字与控件在界面上的视觉对比度。",
                    "提升文字與控制項在介面上的視覺對比度。",
                )
                .to_string(),
        ),
        toggle_switch(hc, false, theme, move || {
            b_hc.send(SettingsCommand::SetHighContrast(!hc));
        }),
        stacked,
        is_highlighted(signals, hc_title),
        theme,
    );

    let display_card = settings_card(
        Some(locale.tr("Display", "显示", "顯示")),
        None,
        None,
        vec![scale_row, reduced_row, arena_row, pause_row, hc_row],
        theme,
    );

    // -- 5. Fonts & Terminal visuals --
    let system_font_label = locale.tr("System default", "系统默认", "系統預設");
    let mut font_opts = Vec::with_capacity(snap.available_font_families.len() + 1);
    font_opts.push(DropdownOption::new("", system_font_label));
    for f in snap.available_font_families.iter() {
        font_opts.push(DropdownOption::new(f.clone(), f.clone()));
    }

    let iface_family = app.interface_font.family.as_deref().unwrap_or("");
    let iface_label = if iface_family.is_empty() {
        system_font_label
    } else {
        iface_family
    };
    let iface_size = app.interface_font.size;
    let iface_weight = app.interface_font.weight;
    let b_if_fam = bridge.clone();
    let b_if_sz_d = bridge.clone();
    let b_if_sz_i = bridge.clone();
    let b_if_wt_d = bridge.clone();
    let b_if_wt_i = bridge.clone();
    let iface_title = locale.tr("Interface font", "界面字体", "介面字型");
    let iface_row = setting_row(
        iface_title,
        Some(
            locale
                .tr(
                    "Family, size (12–24 px), and weight (100–900) for UI chrome.",
                    "界面的字体族、字号（12–24 px）与字重（100–900）。",
                    "介面的字型、字級（12–24 px）與字重（100–900）。",
                )
                .to_string(),
        ),
        view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(select_dropdown(
                "appearance-iface-font",
                iface_label,
                iface_family,
                font_opts.clone(),
                true,
                false,
                190.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    b_if_fam.send(SettingsCommand::SetInterfaceFontFamily(
                        (!v.is_empty()).then_some(v),
                    ));
                },
            ))
            .child(number_stepper(
                format!("{iface_size} px"),
                iface_size > 12,
                iface_size < 24,
                theme,
                move || {
                    b_if_sz_d.send(SettingsCommand::SetInterfaceFontSize(
                        iface_size.saturating_sub(1).max(12),
                    ));
                },
                move || {
                    b_if_sz_i.send(SettingsCommand::SetInterfaceFontSize(
                        (iface_size + 1).min(24),
                    ));
                },
            ))
            .child(number_stepper(
                format!("{iface_weight}"),
                iface_weight > 100,
                iface_weight < 900,
                theme,
                move || {
                    b_if_wt_d.send(SettingsCommand::SetInterfaceFontWeight(
                        iface_weight.saturating_sub(100).max(100),
                    ));
                },
                move || {
                    b_if_wt_i.send(SettingsCommand::SetInterfaceFontWeight(
                        (iface_weight + 100).min(900),
                    ));
                },
            ))
            .into_element(),
        stacked,
        is_highlighted(signals, iface_title),
        theme,
    );

    let code_family = app.code_font.family.as_deref().unwrap_or("");
    let code_label = if code_family.is_empty() {
        system_font_label
    } else {
        code_family
    };
    let code_size = app.code_font.size;
    let code_weight = app.code_font.weight;
    let b_cf_fam = bridge.clone();
    let b_cf_sz_d = bridge.clone();
    let b_cf_sz_i = bridge.clone();
    let b_cf_wt_d = bridge.clone();
    let b_cf_wt_i = bridge.clone();
    let code_title = locale.tr("Code font", "代码字体", "程式碼字型");
    let code_row = setting_row(
        code_title,
        Some(
            locale
                .tr(
                    "Monospace font for editors, diffs, code blocks, and terminals.",
                    "编辑器、Diff、代码块与终端使用的等宽字体。",
                    "編輯器、Diff、程式碼區塊與終端機使用的等寬字型。",
                )
                .to_string(),
        ),
        view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(select_dropdown(
                "appearance-code-font",
                code_label,
                code_family,
                font_opts,
                true,
                false,
                190.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    b_cf_fam.send(SettingsCommand::SetCodeFontFamily(
                        (!v.is_empty()).then_some(v),
                    ));
                },
            ))
            .child(number_stepper(
                format!("{code_size} px"),
                code_size > 10,
                code_size < 24,
                theme,
                move || {
                    b_cf_sz_d.send(SettingsCommand::SetCodeFontSize(
                        code_size.saturating_sub(1).max(10),
                    ));
                },
                move || {
                    b_cf_sz_i.send(SettingsCommand::SetCodeFontSize((code_size + 1).min(24)));
                },
            ))
            .child(number_stepper(
                format!("{code_weight}"),
                code_weight > 100,
                code_weight < 900,
                theme,
                move || {
                    b_cf_wt_d.send(SettingsCommand::SetCodeFontWeight(
                        code_weight.saturating_sub(100).max(100),
                    ));
                },
                move || {
                    b_cf_wt_i.send(SettingsCommand::SetCodeFontWeight(
                        (code_weight + 100).min(900),
                    ));
                },
            ))
            .into_element(),
        stacked,
        is_highlighted(signals, code_title),
        theme,
    );

    let ligatures = app.terminal_ligatures;
    let b_lig = bridge.clone();
    let lig_title = locale.tr("Terminal ligatures", "终端连字", "終端機連字");
    let lig_row = setting_row(
        lig_title,
        Some(
            locale
                .tr(
                    "Render programming font ligatures inside terminal grids.",
                    "在终端界面中启用代码字体的编程连字渲染。",
                    "在終端機介面中啟用程式碼字型的程式連字渲染。",
                )
                .to_string(),
        ),
        toggle_switch(ligatures, false, theme, move || {
            b_lig.send(SettingsCommand::SetTerminalLigatures(!ligatures));
        }),
        stacked,
        is_highlighted(signals, lig_title),
        theme,
    );

    let term_op = app.terminal_opacity_percent;
    let b_op = bridge.clone();
    let op_title = locale.tr("Terminal opacity", "终端不透明度", "終端機不透明度");
    let op_row = setting_row(
        op_title,
        Some(
            locale
                .tr(
                    "Lower opacity to let the workbench background show through terminals.",
                    "调低不透明度可让背景壁纸透过终端表面显示。",
                    "調低不透明度可讓背景桌布透過終端機表面顯示。",
                )
                .to_string(),
        ),
        slider_control(
            f32::from(term_op),
            60.0,
            100.0,
            5.0,
            format!("{term_op}%"),
            false,
            theme,
            move |v| {
                b_op.send(SettingsCommand::SetTerminalOpacityPercent(
                    v.round().clamp(60.0, 100.0) as u16,
                ));
            },
        ),
        stacked,
        is_highlighted(signals, op_title),
        theme,
    );

    let fonts_card = settings_card(
        Some(locale.tr("Typography", "字体与排版", "字型與排版")),
        None,
        None,
        vec![iface_row, code_row, lig_row, op_row],
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(scheme_card)
        .child(themes_card)
        .child(bg_card)
        .child(display_card)
        .child(fonts_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 3. Workbench
// ---------------------------------------------------------------------------

pub fn render_workbench_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let wb = &snap.workbench;

    // Sidebar group
    let hier_idx = match snap.sidebar_hierarchy {
        SidebarHierarchyMode::Compact => 0,
        SidebarHierarchyMode::Detailed => 1,
    };
    let b_hier = bridge.clone();
    let hier_title = locale.tr("Sidebar hierarchy", "侧栏层级样式", "側邊欄層級樣式");
    let hier_row = setting_row(
        hier_title,
        Some(
            locale
                .tr(
                    "Compact keeps projects and sessions tight; Detailed adds branch and status lines.",
                    "紧凑模式保持列表精炼；详细模式显示更多分支与状态信息。",
                    "緊湊模式保持清單精簡；詳細模式顯示更多分支與狀態資訊。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Session view", "会话视图", "會話視圖")),
                SegmentItem::text(locale.tr("Workspace view", "工作区视图", "工作區視圖")),
            ],
            hier_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    SidebarHierarchyMode::Compact
                } else {
                    SidebarHierarchyMode::Detailed
                };
                b_hier.send(SettingsCommand::SetSidebarHierarchy(mode));
            },
        ),
        stacked,
        is_highlighted(signals, hier_title),
        theme,
    );

    let show_git = wb.show_git_change_count;
    let b_git = bridge.clone();
    let git_title = locale.tr(
        "Show Git change count",
        "显示 Git 变更计数",
        "顯示 Git 變更計數",
    );
    let git_row = setting_row(
        git_title,
        Some(
            locale
                .tr(
                    "Display modified file counts alongside projects in the sidebar.",
                    "在侧栏项目旁显示未提交的修改文件计数。",
                    "在側邊欄專案旁顯示未提交的修改檔案計數。",
                )
                .to_string(),
        ),
        toggle_switch(show_git, false, theme, move || {
            b_git.send(SettingsCommand::SetShowGitChangeCount(!show_git));
        }),
        stacked,
        is_highlighted(signals, git_title),
        theme,
    );

    let loc_idx = match wb.default_new_session_location {
        NewSessionLocation::CurrentCheckout => 0,
        NewSessionLocation::NewWorktree => 1,
    };
    let b_loc = bridge.clone();
    let loc_title = locale.tr(
        "Default new-session location",
        "新建会话默认位置",
        "新增工作階段預設位置",
    );
    let loc_row = setting_row(
        loc_title,
        Some(
            locale
                .tr(
                    "Start new sessions in the current checkout or an isolated Git worktree.",
                    "默认在当前工作目录还是独立 Git Worktree 中启动新会话。",
                    "預設於目前工作目錄或獨立 Git Worktree 中啟動新工作階段。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Current checkout", "当前目录", "目前目錄")),
                SegmentItem::text(locale.tr("New worktree", "新建 Worktree", "新增 Worktree")),
            ],
            loc_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let loc = if idx == 0 {
                    NewSessionLocation::CurrentCheckout
                } else {
                    NewSessionLocation::NewWorktree
                };
                b_loc.send(SettingsCommand::SetDefaultNewSessionLocation(loc));
            },
        ),
        stacked,
        is_highlighted(signals, loc_title),
        theme,
    );

    let override_count = snap.project_location_override_count;
    let b_clear_ov = bridge.clone();
    let ov_row = setting_row(
        locale.tr(
            "Project location overrides",
            "项目级默认位置覆盖",
            "專案層級預設位置覆蓋",
        ),
        Some(locale.tr_fmt(
            "{count} project(s) currently have a custom default location.",
            "当前有 {count} 个项目设置了独立的默认会话位置。",
            "目前有 {count} 個專案設定了獨立的預設工作階段位置。",
            &[("count", override_count.to_string())],
        )),
        secondary_btn(
            locale.tr("Clear overrides", "清除覆盖", "清除覆蓋"),
            None,
            override_count == 0,
            true,
            30.0,
            theme,
            move || b_clear_ov.send(SettingsCommand::ClearProjectLocationOverrides),
        ),
        stacked,
        false,
        theme,
    );

    let top_nav_customized = snap.sidebar_top_nav_customized;
    let b_reset_nav = bridge.clone();
    let top_nav_title = locale.tr("Top navigation order", "顶部功能区排序", "頂部功能區排序");
    let top_nav_row = setting_row(
        top_nav_title,
        Some(
            locale
                .tr(
                    "Drag rows below the instance switcher or right-click them to reorder.",
                    "可在左侧栏按住拖动实例切换行下方的入口，或右键调整顺序。",
                    "可在左側邊欄按住拖曳執行個體切換列下方的入口，或右鍵調整順序。",
                )
                .to_string(),
        ),
        secondary_btn(
            locale.tr("Reset order", "恢复默认", "還原預設"),
            Some(icons::rotate_ccw()),
            !top_nav_customized,
            true,
            30.0,
            theme,
            move || b_reset_nav.send(SettingsCommand::ResetSidebarTopNavOrder),
        ),
        stacked,
        is_highlighted(signals, top_nav_title),
        theme,
    );

    let sidebar_card = settings_card(
        Some(locale.tr(
            "Sidebar & sessions",
            "侧栏与新建会话",
            "側邊欄與新增工作階段",
        )),
        None,
        None,
        vec![hier_row, top_nav_row, git_row, loc_row, ov_row],
        theme,
    );

    // Layout & Editor card
    let win_idx = match wb.preview_window_mode {
        PreviewWindowMode::Inline => 0,
        PreviewWindowMode::Window => 1,
    };
    let b_win = bridge.clone();
    let win_title = locale.tr("Editor window", "编辑器窗口模式", "編輯器視窗模式");
    let win_row = setting_row(
        win_title,
        Some(
            locale
                .tr(
                    "Open files and diffs inline inside the workbench or in a separate window.",
                    "在工作台主窗口内联打开文件与 Diff，或使用独立编辑器窗口。",
                    "於工作台主視窗內嵌開啟檔案與 Diff，或使用獨立編輯器視窗。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Inline", "内联", "內嵌")),
                SegmentItem::text(locale.tr("Window", "独立窗口", "獨立視窗")),
            ],
            win_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    PreviewWindowMode::Inline
                } else {
                    PreviewWindowMode::Window
                };
                b_win.send(SettingsCommand::SetPreviewWindowMode(mode));
            },
        ),
        stacked,
        is_highlighted(signals, win_title),
        theme,
    );

    let scope_idx = match wb.workspace_state_scope {
        WorkspaceStateScope::Project => 0,
        WorkspaceStateScope::Session => 1,
        WorkspaceStateScope::Group => 2,
    };
    let b_scope = bridge.clone();
    let scope_title = locale.tr(
        "Workspace state scope",
        "工作区状态作用域",
        "工作區狀態作用範圍",
    );
    let scope_row = setting_row(
        scope_title,
        Some(
            locale
                .tr(
                    "Keep open editor tabs and layout per project, per session, or per group.",
                    "按项目、按单个会话或按会话组分别记住打开的编辑器标签页与布局。",
                    "依專案、依單一工作階段或依群組分別記住開啟的編輯器分頁與版面。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Project", "项目", "專案")),
                SegmentItem::text(locale.tr("Session", "会话", "工作階段")),
                SegmentItem::text(locale.tr("Group", "会话组", "群組")),
            ],
            scope_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let sc = match idx {
                    1 => WorkspaceStateScope::Session,
                    2 => WorkspaceStateScope::Group,
                    _ => WorkspaceStateScope::Project,
                };
                b_scope.send(SettingsCommand::SetWorkspaceStateScope(sc));
            },
        ),
        stacked,
        is_highlighted(signals, scope_title),
        theme,
    );

    let remember = wb.remember_layout;
    let b_rem = bridge.clone();
    let rem_row = setting_row(
        locale.tr("Remember layout", "记住面板布局", "記住面板版面"),
        Some(
            locale
                .tr(
                    "Persist sidebar, editor, and right-rail widths across restarts.",
                    "重启后保留侧栏、编辑器与右侧栏的面板宽度与展开状态。",
                    "重啟後保留側邊欄、編輯器與右側欄的面板寬度與展開狀態。",
                )
                .to_string(),
        ),
        toggle_switch(remember, false, theme, move || {
            b_rem.send(SettingsCommand::SetRememberLayout(!remember));
        }),
        stacked,
        false,
        theme,
    );

    let b_reset_layout = bridge.clone();
    let reset_row = setting_row(
        locale.tr("Reset workbench layout", "重置工作台布局", "重設工作台版面"),
        Some(
            locale
                .tr(
                    "Restore default panel widths and visibility.",
                    "将所有面板宽度与显隐状态恢复为默认布局。",
                    "將所有面板寬度與顯隱狀態還原為預設版面。",
                )
                .to_string(),
        ),
        secondary_btn(
            locale.tr("Reset layout", "重置布局", "重設版面"),
            Some(icons::rotate_ccw()),
            false,
            true,
            30.0,
            theme,
            move || b_reset_layout.send(SettingsCommand::ResetWorkbenchLayout),
        ),
        stacked,
        false,
        theme,
    );

    let autosave_idx = match snap.editor_autosave {
        EditorAutosaveMode::Manual => 0,
        EditorAutosaveMode::AfterDelay => 1,
        EditorAutosaveMode::OnFocusChange => 2,
    };
    let b_auto = bridge.clone();
    let auto_title = locale.tr("Editor autosave", "编辑器自动保存", "編輯器自動儲存");
    let mut editor_rows = vec![
        win_row,
        scope_row,
        rem_row,
        reset_row,
        setting_row(
            auto_title,
            Some(
                locale
                    .tr(
                        "Choose when edited files are written back to disk.",
                        "选择编辑器中修改的文件何时自动写入磁盘。",
                        "選擇編輯器中修改的檔案何時自動寫入磁碟。",
                    )
                    .to_string(),
            ),
            segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Manual", "手动", "手動")),
                    SegmentItem::text(locale.tr("After delay", "延迟保存", "延遲儲存")),
                    SegmentItem::text(locale.tr("On focus change", "失焦保存", "失焦儲存")),
                ],
                autosave_idx,
                true,
                30.0,
                false,
                theme,
                move |idx| {
                    let mode = match idx {
                        1 => EditorAutosaveMode::AfterDelay,
                        2 => EditorAutosaveMode::OnFocusChange,
                        _ => EditorAutosaveMode::Manual,
                    };
                    b_auto.send(SettingsCommand::SetEditorAutosaveMode(mode));
                },
            ),
            stacked,
            is_highlighted(signals, auto_title),
            theme,
        ),
    ];

    if snap.editor_autosave == EditorAutosaveMode::AfterDelay {
        let delay = snap.editor_autosave_delay_ms;
        let b_d_dec = bridge.clone();
        let b_d_inc = bridge.clone();
        editor_rows.push(setting_row(
            locale.tr("Autosave delay", "自动保存延迟", "自動儲存延遲"),
            Some(
                locale
                    .tr(
                        "Idle wait before saving changes (250 ms steps).",
                        "停止输入后等待自动保存的时间（以 250 ms 步进）。",
                        "停止輸入後等待自動儲存的時間（以 250 ms 步進）。",
                    )
                    .to_string(),
            ),
            number_stepper(
                format!("{delay} ms"),
                delay > 250,
                delay < MAX_EDITOR_AUTOSAVE_DELAY_MS,
                theme,
                move || {
                    b_d_dec.send(SettingsCommand::SetEditorAutosaveDelayMs(
                        delay.saturating_sub(250).max(250),
                    ));
                },
                move || {
                    b_d_inc.send(SettingsCommand::SetEditorAutosaveDelayMs(
                        (delay + 250).min(MAX_EDITOR_AUTOSAVE_DELAY_MS),
                    ));
                },
            ),
            stacked,
            false,
            theme,
        ));
    }

    let layout_card = settings_card(
        Some(locale.tr("Layout & editor", "布局与编辑器", "版面與編輯器")),
        None,
        None,
        editor_rows,
        theme,
    );

    let mut page = view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(sidebar_card)
        .child(layout_card);

    if snap.developer.vibex_bot_beta {
        let show_worktrees = snap.show_bot_created_worktrees;
        let b_wt = bridge.clone();
        let wt_title = locale.tr(
            "Show Bot-created worktrees",
            "显示 Bot 创建的 Worktree",
            "顯示 Bot 建立的 Worktree",
        );
        let wt_row = setting_row(
            wt_title,
            Some(
                locale
                    .tr(
                        "Display Git worktrees created by Bots inside the Projects sidebar.",
                        "在项目侧栏中显示由 Bot 自动创建的 Git Worktree。",
                        "在專案側邊欄中顯示由 Bot 自動建立的 Git Worktree。",
                    )
                    .to_string(),
            ),
            toggle_switch(show_worktrees, false, theme, move || {
                b_wt.send(SettingsCommand::SetShowBotCreatedWorktrees(!show_worktrees));
            }),
            stacked,
            is_highlighted(signals, wt_title),
            theme,
        );

        let show_unread = snap.bot_show_unread_badge;
        let b_unread = bridge.clone();
        let unread_title = locale.tr(
            "Show Bot unread badge",
            "显示 Bot 未读角标",
            "顯示 Bot 未讀角標",
        );
        let unread_row = setting_row(
            unread_title,
            Some(
                locale
                    .tr(
                        "Show unread message counts on the Bots tab in the sidebar switcher.",
                        "在侧栏的「Bots」模式切换标签上显示未读消息数量角标。",
                        "在側邊欄的「Bots」模式切換分頁上顯示未讀訊息數量角標。",
                    )
                    .to_string(),
            ),
            toggle_switch(show_unread, false, theme, move || {
                b_unread.send(SettingsCommand::SetBotShowUnreadBadge(!show_unread));
            }),
            stacked,
            is_highlighted(signals, unread_title),
            theme,
        );

        let inspector_w = snap.bot_inspector_width.clamp(280, 560);
        let b_w_dec = bridge.clone();
        let b_w_inc = bridge.clone();
        let inspector_title = locale.tr(
            "Bot inspector width",
            "Bot 详情面板宽度",
            "Bot 詳情面板寬度",
        );
        let inspector_row = setting_row(
            inspector_title,
            Some(
                locale
                    .tr(
                        "Default width of the right-hand Bot inspector drawer (20 px steps).",
                        "Bot 工作台右侧详情面板的默认宽度（280–560 px，每次增减 20 px）。",
                        "Bot 工作台右側詳情面板的預設寬度（280–560 px，每次增減 20 px）。",
                    )
                    .to_string(),
            ),
            number_stepper(
                format!("{inspector_w} px"),
                inspector_w > 280,
                inspector_w < 560,
                theme,
                move || {
                    b_w_dec.send(SettingsCommand::SetBotInspectorWidth(
                        inspector_w.saturating_sub(20).max(280),
                    ));
                },
                move || {
                    b_w_inc.send(SettingsCommand::SetBotInspectorWidth(
                        (inspector_w + 20).min(560),
                    ));
                },
            ),
            stacked,
            is_highlighted(signals, inspector_title),
            theme,
        );

        let has_bot_org = snap.bot_sidebar_has_organization;
        let b_reset_bot = bridge.clone();
        let org_desc = if has_bot_org {
            locale.tr_fmt(
                "{pins} pinned item(s), {groups} custom group(s). Reset to clear pins, groups, tags, and custom drawer width.",
                "当前有 {pins} 个置顶项、{groups} 个自定义分组；重置将清空置顶、分组、标签与自定义面板宽度。",
                "目前有 {pins} 個釘選項目、{groups} 個自訂分組；重設將清除釘選、分組、標籤與自訂面板寬度。",
                &[
                    ("pins", snap.bot_sidebar_pinned_count.to_string()),
                    ("groups", snap.bot_sidebar_group_count.to_string()),
                ],
            )
        } else {
            locale
                .tr(
                    "No custom Bot pins, groups, tags, or inspector width overrides.",
                    "当前未设置自定义 Bot 置顶、分组、标签或详情面板宽度。",
                    "目前未設定自訂 Bot 釘選、分組、標籤或詳情面板寬度。",
                )
                .to_string()
        };
        let bot_org_row = setting_row(
            locale.tr(
                "Reset Bot sidebar organization",
                "重置 Bot 侧栏布局",
                "重設 Bot 側邊欄配置",
            ),
            Some(org_desc),
            secondary_btn(
                locale.tr("Reset", "重置", "重設"),
                Some(icons::rotate_ccw()),
                !has_bot_org,
                true,
                30.0,
                theme,
                move || b_reset_bot.send(SettingsCommand::ResetBotSidebarOrganization),
            ),
            stacked,
            false,
            theme,
        );

        let bot_card = settings_card(
            Some(locale.tr("Bot", "Bot", "Bot")),
            Some(locale.tr(
                "Configure Bot workspace visibility and sidebar behavior.",
                "配置 Bot 在工作区与侧栏中的显示与交互偏好。",
                "設定 Bot 在工作區與側邊欄中的顯示與互動偏好。",
            )),
            None,
            vec![wt_row, unread_row, inspector_row, bot_org_row],
            theme,
        );
        page = page.child(bot_card);
    }

    if snap.developer.repo_hub_beta {
        let show_in_sidebar = !snap.repo_hub_sidebar_disabled;
        let b_show_repo = bridge.clone();
        let show_repo_title = locale.tr(
            "Show Repo Hub in sidebar",
            "在侧栏显示仓库中心",
            "在側邊欄顯示倉庫中心",
        );
        let show_repo_row = setting_row(
            show_repo_title,
            Some(
                locale
                    .tr(
                        "Display Repo Hub in the left sidebar top navigation. Re-enable here after hiding it from the context menu.",
                        "在左侧栏顶部功能区显示仓库中心入口；通过右键菜单禁用后可在此重新开启。",
                        "在左側邊欄頂部功能區顯示倉庫中心入口；透過右鍵選單停用後可於此重新開啟。",
                    )
                    .to_string(),
            ),
            toggle_switch(show_in_sidebar, false, theme, move || {
                b_show_repo.send(SettingsCommand::SetRepoHubSidebarDisabled(show_in_sidebar));
            }),
            stacked,
            is_highlighted(signals, show_repo_title),
            theme,
        );

        let default_tab_opts = [
            (
                RepoHubDefaultTab::ChangeRequests,
                "change_requests",
                locale.tr("Pull Requests", "Pull Requests", "Pull Requests"),
            ),
            (
                RepoHubDefaultTab::Issues,
                "issues",
                locale.tr("Issues", "Issues", "Issues"),
            ),
            (
                RepoHubDefaultTab::CiRuns,
                "ci_runs",
                locale.tr("CI / Actions", "CI / Actions", "CI / Actions"),
            ),
            (
                RepoHubDefaultTab::Releases,
                "releases",
                locale.tr("Releases", "发行版", "發行版"),
            ),
            (
                RepoHubDefaultTab::Projects,
                "projects",
                locale.tr("Projects", "项目看板", "專案看板"),
            ),
            (
                RepoHubDefaultTab::Automation,
                "automation",
                locale.tr("Automation", "自动化", "自動化"),
            ),
        ];
        let (cur_tab_key, cur_tab_label) = default_tab_opts
            .iter()
            .find(|(tab, _, _)| *tab == wb.repo_hub_default_tab)
            .map(|(_, key, label)| (*key, *label))
            .unwrap_or(("change_requests", "Pull Requests"));
        let tab_dropdown_opts: Vec<DropdownOption> = default_tab_opts
            .iter()
            .map(|(_, key, label)| DropdownOption::new(*key, *label))
            .collect();
        let b_default_tab = bridge.clone();
        let default_tab_title = locale.tr(
            "Default Repo Hub tab",
            "仓库中心默认标签页",
            "倉庫中心預設分頁",
        );
        let default_tab_row = setting_row(
            default_tab_title,
            Some(
                locale
                    .tr(
                        "Choose which view opens first when entering Repo Hub from the sidebar.",
                        "从侧栏进入仓库中心时默认打开的标签页。",
                        "從側邊欄進入倉庫中心時預設開啟的分頁。",
                    )
                    .to_string(),
            ),
            select_dropdown(
                "workbench-repo-hub-default-tab",
                cur_tab_label,
                cur_tab_key,
                tab_dropdown_opts,
                false,
                false,
                190.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |val| {
                    let next = match val.as_str() {
                        "issues" => RepoHubDefaultTab::Issues,
                        "ci_runs" => RepoHubDefaultTab::CiRuns,
                        "releases" => RepoHubDefaultTab::Releases,
                        "projects" => RepoHubDefaultTab::Projects,
                        "automation" => RepoHubDefaultTab::Automation,
                        _ => RepoHubDefaultTab::ChangeRequests,
                    };
                    b_default_tab.send(SettingsCommand::SetRepoHubDefaultTab(next));
                },
            ),
            stacked,
            is_highlighted(signals, default_tab_title),
            theme,
        );

        let composer_refs = wb.repo_hub_composer_references;
        let b_refs = bridge.clone();
        let refs_title = locale.tr(
            "Composer Forge references",
            "输入框 PR / Issue 引用提示",
            "輸入框 PR / Issue 引用提示",
        );
        let refs_row = setting_row(
            refs_title,
            Some(
                locale
                    .tr(
                        "Show @pr, @issue, @ci, and # quick-reference suggestions above the chat composer.",
                        "在对话输入框上方显示 @pr、@issue、@ci 与 # 快捷引用提示。",
                        "在對話輸入框上方顯示 @pr、@issue、@ci 與 # 快捷引用提示。",
                    )
                    .to_string(),
            ),
            toggle_switch(composer_refs, false, theme, move || {
                b_refs.send(SettingsCommand::SetRepoHubComposerReferences(
                    !composer_refs,
                ));
            }),
            stacked,
            is_highlighted(signals, refs_title),
            theme,
        );

        let git_card = wb.repo_hub_git_branch_card;
        let b_git_card = bridge.clone();
        let git_card_title = locale.tr(
            "Git branch PR status card",
            "Git 面板分支 PR 状态卡片",
            "Git 面板分支 PR 狀態卡片",
        );
        let git_card_row = setting_row(
            git_card_title,
            Some(
                locale
                    .tr(
                        "Fetch and display the active branch's pull-request status inside the Git panel.",
                        "在右侧 Git 面板中自动查询并显示当前分支的 PR 状态卡片。",
                        "在右側 Git 面板中自動查詢並顯示目前分支的 PR 狀態卡片。",
                    )
                    .to_string(),
            ),
            toggle_switch(git_card, false, theme, move || {
                b_git_card.send(SettingsCommand::SetRepoHubGitBranchCard(!git_card));
            }),
            stacked,
            is_highlighted(signals, git_card_title),
            theme,
        );

        let repo_hub_card = settings_card(
            Some(locale.tr("Repo Hub", "仓库中心", "倉庫中心")),
            Some(locale.tr(
                "Control sidebar visibility, default landing tab, and workbench integrations for Repo Hub.",
                "管理仓库中心的侧栏入口显隐、默认打开页面与工作台联动功能。",
                "管理倉庫中心的側邊欄入口顯示、預設開啟頁面與工作台連動功能。",
            )),
            None,
            vec![show_repo_row, default_tab_row, refs_row, git_card_row],
            theme,
        );
        page = page.child(repo_hub_card);
    }

    page.into_element()
}

// ---------------------------------------------------------------------------
// 4. Shortcuts
// ---------------------------------------------------------------------------

fn format_shortcut_keycaps(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let is_macos = cfg!(target_os = "macos");
    let chords: Vec<String> = trimmed
        .split_whitespace()
        .map(|chord| {
            let mut ctrl = false;
            let mut alt = false;
            let mut shift = false;
            let mut platform = false;
            let mut key: Option<String> = None;

            // Split on '-' while preserving a trailing literal '-' key (e.g. `cmd--`).
            let tokens: Vec<&str> = chord.split('-').collect();
            let mut idx = 0;
            while idx < tokens.len() {
                let tok = tokens[idx];
                let is_last = idx + 1 == tokens.len();
                if tok.is_empty() && idx + 1 < tokens.len() && tokens[idx + 1].is_empty() {
                    key = Some("-".to_string());
                    idx += 2;
                    continue;
                }
                match tok.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" if !is_last => ctrl = true,
                    "alt" | "opt" | "option" if !is_last => alt = true,
                    "shift" if !is_last => shift = true,
                    "cmd" | "super" | "win" | "meta" | "platform" if !is_last => platform = true,
                    "secondary" if !is_last => {
                        if is_macos {
                            platform = true;
                        } else {
                            ctrl = true;
                        }
                    }
                    other => {
                        let label = match other {
                            "enter" | "return" => "↵".to_string(),
                            "escape" | "esc" => "Esc".to_string(),
                            "backspace" => "⌫".to_string(),
                            "delete" | "del" => "Del".to_string(),
                            "tab" => "Tab".to_string(),
                            "space" => "Space".to_string(),
                            "left" => "←".to_string(),
                            "right" => "→".to_string(),
                            "up" => "↑".to_string(),
                            "down" => "↓".to_string(),
                            "comma" => ",".to_string(),
                            "period" => ".".to_string(),
                            "slash" => "/".to_string(),
                            "backslash" => "\\".to_string(),
                            "minus" => "-".to_string(),
                            "equal" | "equals" => "=".to_string(),
                            "" => "-".to_string(),
                            k => k.to_uppercase(),
                        };
                        key = Some(label);
                    }
                }
                idx += 1;
            }

            let mut parts: Vec<String> = Vec::new();
            if ctrl {
                parts.push(if is_macos { "⌃" } else { "Ctrl" }.to_string());
            }
            if alt {
                parts.push(if is_macos { "⌥" } else { "Alt" }.to_string());
            }
            if shift {
                parts.push(if is_macos { "⇧" } else { "Shift" }.to_string());
            }
            if platform {
                parts.push(if is_macos { "⌘" } else { "Super" }.to_string());
            }
            if let Some(k) = key {
                parts.push(k);
            }
            if parts.is_empty() {
                chord.to_uppercase()
            } else if is_macos {
                parts.concat()
            } else {
                parts.join("+")
            }
        })
        .collect();
    chords.join(" ")
}

pub fn render_shortcuts_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let sc = &snap.shortcuts;

    let mut page = view().flex_col().w_full().gap(px(20.0));

    for category in ShortcutCategory::ALL {
        let items: Vec<_> = sc.items.iter().filter(|i| i.category == category).collect();
        if items.is_empty() {
            continue;
        }
        let is_first_category = category == ShortcutCategory::ALL[0];
        let kb_search_title = locale.tr("Keyboard shortcuts", "键盘快捷键", "鍵盤快捷鍵");
        let mut rows = Vec::with_capacity(items.len());
        for (item_idx, item) in items.into_iter().enumerate() {
            let action_edit = item.action.clone();
            let label_edit = item.label.clone();
            let default_edit = item.default_binding.clone();
            let current_edit = item.current_binding.clone();
            let display_keycap = format_shortcut_keycaps(&item.current_binding);
            let default_keycap = format_shortcut_keycaps(&item.default_binding);
            let b_clear_err = bridge.clone();

            let mut ctrl = view().flex_row().items_center().gap(px(8.0)).child(
                button()
                    .on_press(move || {
                        b_clear_err.send(SettingsCommand::ClearShortcutValidationError);
                        signals.shortcut_draft.set(current_edit.clone());
                        signals
                            .active_modal
                            .set(Some(ActiveSettingsModal::EditShortcut {
                                action: action_edit.clone(),
                                label: label_edit.clone(),
                                default_binding: default_edit.clone(),
                            }));
                    })
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .bg(if item.is_overridden {
                        theme.tinted_surface(theme.primary)
                    } else {
                        theme.segmented_track(true)
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(display_keycap)
                            .text_size(px(11.5))
                            .font_family(SharedString::from("monospace"))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if item.is_overridden {
                                theme.primary
                            } else {
                                theme.fg
                            }),
                    )
                    .child(
                        svg(icons::pencil())
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    ),
            );

            if item.is_overridden {
                let action_reset = item.action.clone();
                let b_reset = bridge.clone();
                ctrl = ctrl.child(ghost_btn(
                    locale.tr("Reset", "重置", "重設"),
                    Some(icons::rotate_ccw()),
                    false,
                    false,
                    28.0,
                    theme,
                    move || b_reset.send(SettingsCommand::ResetShortcut(action_reset.clone())),
                ));
            }

            let row_highlighted = is_highlighted(signals, &item.label)
                || (is_first_category && item_idx == 0 && is_highlighted(signals, kb_search_title));
            rows.push(setting_row(
                item.label.clone(),
                if item.is_overridden {
                    Some(locale.tr_fmt(
                        "Default: {binding}",
                        "默认：{binding}",
                        "預設：{binding}",
                        &[("binding", default_keycap)],
                    ))
                } else {
                    None
                },
                ctrl.into_element(),
                stacked,
                row_highlighted,
                theme,
            ));
        }

        page = page.child(settings_card(
            Some(category.label(locale)),
            None,
            None,
            rows,
            theme,
        ));
    }

    let b_reset_all = bridge.clone();
    page = page.child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(4.0))
            .child(muted_pill(
                locale.tr_fmt(
                    "{count} shortcuts",
                    "共 {count} 项快捷键",
                    "共 {count} 項快捷鍵",
                    &[("count", sc.items.len().to_string())],
                ),
                false,
                theme,
            ))
            .child(secondary_btn(
                locale.tr("Reset all shortcuts", "重置全部快捷键", "重設全部快捷鍵"),
                Some(icons::rotate_ccw()),
                !sc.has_any_override,
                false,
                30.0,
                theme,
                move || b_reset_all.send(SettingsCommand::ResetAllShortcuts),
            )),
    );

    page.into_element()
}
