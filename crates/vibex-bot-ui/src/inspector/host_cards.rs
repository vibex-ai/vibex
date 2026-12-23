//! Classic `card_box` Host Environment, Live Device Stage, and Vibex Bot SayGo
//! companion cards rendered inside the `Computer` (`电脑`) tab.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    BotLiveBackendSelection, BotLiveBrainSource, BotLiveCapabilitySupport, BotLiveCaptureScope,
    BotLiveCoPilotConfig, BotLiveCoPilotMode, BotLiveCoPilotPhase, BotLiveSttConfig,
    BotLiveTtsConfig, BotStatusSnapshot, ComputerPlatform,
};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    controls::{badge_pill, choice_pill, icon_btn, pill_button, section_header, toggle_switch},
    icons,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorSignals,
    primitives::{card_box, info_row, shorten_display_path, styled_input},
};

const DEFAULT_NATIVE_REALTIME_MODEL: &str = "gpt-realtime";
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
    locale: crate::bridge::BotSpaceLocale,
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

fn bot_default_engine_summary(
    bot: &vibex_core::BotRecord,
    locale: crate::bridge::BotSpaceLocale,
) -> String {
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

fn global_speech_status_label(
    stt: &BotLiveSttConfig,
    locale: crate::bridge::BotSpaceLocale,
) -> String {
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
    locale: crate::bridge::BotSpaceLocale,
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
    locale: crate::bridge::BotSpaceLocale,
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
    let model = match protocol {
        "gemini_live" => "gemini-2.5-flash-native-audio",
        "qwen_omni_dashscope" => "qwen-omni-turbo-realtime",
        _ => DEFAULT_NATIVE_REALTIME_MODEL,
    };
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
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

pub(crate) fn render_bot_live_copilot_card(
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

    let active_for_this_bot = snap
        .active_live_copilot
        .as_ref()
        .filter(|live| live.bot_id == bot.id && live.phase != BotLiveCoPilotPhase::Stopped);
    let is_live = active_for_this_bot.is_some();
    let is_custom_backend = matches!(
        cfg.backend,
        Some(
            BotLiveBackendSelection::NativeRealtime { .. }
                | BotLiveBackendSelection::Composed { .. }
        )
    );

    let b_launch = bridge.clone();
    let bid_launch = bot.id.clone();

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Bot SayGo", "Bot SayGo", "Bot SayGo"),
                        theme,
                    ))
                    .child(badge_pill(
                        if is_live {
                            locale.tr("Active", "运行中", "執行中")
                        } else if is_custom_backend {
                            locale.tr("Custom", "自定义", "自訂")
                        } else {
                            locale.tr("Bot default", "跟随默认", "跟隨預設")
                        },
                        if is_live {
                            with_alpha(theme.success, 0.14)
                        } else {
                            theme.surface_subtle
                        },
                        if is_live {
                            theme.success
                        } else {
                            theme.fg_secondary
                        },
                    )),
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
    );

    // Compact engine summary row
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

    let mut summary_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(engine_summary)
                .text_size(px(11.5))
                .text_color(theme.fg_secondary)
                .truncate(),
        );

    if is_custom_backend {
        let b_reset = bridge.clone();
        let bid_reset = bot.id.clone();
        let cfg_reset = cfg.clone();
        summary_row = summary_row.child(pill_button(
            locale.tr("Use Bot default", "恢复默认", "恢復預設"),
            None,
            theme.surface_subtle,
            theme.surface_hover,
            theme.fg_secondary,
            None,
            move || {
                let mut next = cfg_reset.clone();
                next.backend = None;
                next.speak_replies = false;
                b_reset.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_reset.clone(),
                    config: next,
                });
            },
        ));
    }
    card = card.child(summary_row);

    // Single primary mode row (Guide | Co-op | Demonstrate)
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
    let mut mode_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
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

    card = card
        .child(live_field_label(
            locale.tr("SayGo mode", "SayGo 模式", "SayGo 模式"),
            theme,
        ))
        .child(mode_row);

    // Collapsible Advanced settings disclosure (collapsed by default)
    let advanced_open = sig.live_advanced_open.get();
    let speech_label = global_speech_status_label(&snap.global_speech_stt, locale);

    let adv_toggle = button()
        .on_press(move || {
            sig.live_advanced_open.set(!sig.live_advanced_open.get());
        })
        .w_full()
        .py(px(4.0))
        .px(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_subtle)
        .hover(|s| s.bg(theme.surface_hover))
        .cursor_pointer()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            svg(if advanced_open {
                                icons::chevron_down()
                            } else {
                                icons::chevron_right()
                            })
                            .w(px(12.0))
                            .h(px(12.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("Advanced settings", "高级设置", "進階設定"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    text(speech_label.clone())
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    card = card.child(adv_toggle);

    if !advanced_open {
        return card;
    }

    // Expanded Advanced settings body
    let b_speech = bridge.clone();
    let speech_row = view()
        .w_full()
        .py(px(2.0))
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
            theme.surface_subtle,
            theme.surface_hover,
            theme.fg_secondary,
            None,
            move || {
                b_speech.send(BotSpaceCommand::OpenSpeechSettings);
            },
        ));

    // Default capture scope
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
    let mut scope_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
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

    // Pointer co-pilot switch
    let b_ptr = bridge.clone();
    let bid_ptr = bot.id.clone();
    let cfg_ptr = cfg.clone();
    let pointer_row = view()
        .w_full()
        .py(px(2.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Pointer guidance (point & circle)",
                "鼠标指向与圈选",
                "滑鼠指向與圈選",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg),
        )
        .child(toggle_switch(
            cfg.pointer_copilot_enabled,
            pal.accent,
            theme,
            move || {
                let mut next = cfg_ptr.clone();
                next.pointer_copilot_enabled = !next.pointer_copilot_enabled;
                b_ptr.send(BotSpaceCommand::UpdateBotLiveConfig {
                    bot_id: bid_ptr.clone(),
                    config: next,
                });
            },
        ));

    // Idle auto-disconnect presets
    let timeouts: &[(u32, &str)] = &[
        (60, "1 min"),
        (180, "3 min"),
        (300, "5 min"),
        (900, "15 min"),
    ];
    let mut timeout_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));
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

    // Read-only shortcut summary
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

    card = card
        .child(speech_row)
        .child(live_field_label(
            locale.tr("Default screen scope", "默认画面范围", "預設畫面範圍"),
            theme,
        ))
        .child(scope_row)
        .child(pointer_row)
        .child(live_field_label(
            locale.tr("Idle auto-disconnect", "空闲自动断开", "閒置自動斷開"),
            theme,
        ))
        .child(timeout_row)
        .child(live_field_label(
            locale.tr("Shortcuts", "快捷键", "快速鍵"),
            theme,
        ))
        .child(shortcuts_row)
        .child(view().w_full().h(px(1.0)).bg(theme.border_subtle));

    // Optional advanced backend override (Bot default | Native full-duplex | Composed)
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

    card = card
        .child(live_field_label(
            locale.tr("SayGo backend override", "SayGo 后端来源", "SayGo 後端來源"),
            theme,
        ))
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
            let mut proto_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));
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
                        let default_model = match proto_id {
                            "gemini_live" => "gemini-2.5-flash-native-audio",
                            "qwen_omni_dashscope" => "qwen-omni-turbo-realtime",
                            _ => DEFAULT_NATIVE_REALTIME_MODEL,
                        };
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
            card = card.child(proto_row);

            if !snap.live_provider_profiles.is_empty() {
                let mut profile_row = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0));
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
                card = card.child(profile_row);
            }

            let endpoint_draft = sig.live_endpoint_draft.get();
            let model_draft = sig.live_model_draft.get();
            let dirty = endpoint_draft.trim() != endpoint_url.as_deref().unwrap_or("").trim()
                || model_draft.trim() != model.trim();

            let b_save = bridge.clone();
            let bid_save = bot.id.clone();
            let cfg_save = cfg.clone();
            let proto_save = protocol.clone();
            let prof_save = provider_profile_id.clone();

            card = card
                .child(styled_input(
                    endpoint_draft.clone(),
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
                    model_draft.clone(),
                    locale.tr(
                        "Realtime model ID (e.g. gpt-realtime)",
                        "实时模型名（如 gpt-realtime）",
                        "即時模型名稱（如 gpt-realtime）",
                    ),
                    pal.accent,
                    theme,
                    false,
                    move |v| sig.live_model_draft.set(v),
                ));

            if dirty {
                card = card.child(view().w_full().flex_row().justify_end().child(pill_button(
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
                                DEFAULT_NATIVE_REALTIME_MODEL.to_string()
                            } else {
                                mdl
                            },
                        });
                        b_save.send(BotSpaceCommand::UpdateBotLiveConfig {
                            bot_id: bid_save.clone(),
                            config: next,
                        });
                    },
                )));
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

            let mut brain_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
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

            card = card.child(brain_row).child(styled_input(
                model_draft.clone(),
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
                let brain_save = brain_source.clone();
                let stt_save = stt.clone();
                card = card.child(view().w_full().flex_row().justify_end().child(pill_button(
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
                )));
            }
        }
        None | Some(BotLiveBackendSelection::BotDefault { .. }) => {}
    }

    card.child(
        text(live_backend_privacy_hint(cfg.backend.as_ref(), locale))
            .text_size(px(10.5))
            .text_color(theme.fg_muted),
    )
}
fn readiness_row(
    label: &str,
    detail: Option<String>,
    support: BotLiveCapabilitySupport,
    locale: crate::bridge::BotSpaceLocale,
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
        .py(px(3.0))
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

pub(crate) fn render_bot_device_stage_card(
    snap: &BotSpaceSnapshot,
    bot: &vibex_core::BotRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> Option<impl IntoElement> {
    let locale = snap.locale;
    let caps = &snap.device_stage_capabilities;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);

    let active_browser = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == crate::bridge::BotStageModality::Browser);
    let active_computer = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == crate::bridge::BotStageModality::Computer);
    let active_phone = snap
        .active_device_controls
        .iter()
        .any(|c| c.modality == crate::bridge::BotStageModality::Phone);

    // Stay completely hidden when no browser, computer, or phone control is active.
    if !active_browser && !active_computer && !active_phone {
        return None;
    }

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::layers())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Browser & Devices", "浏览器与设备", "瀏覽器與裝置"),
                        theme,
                    )),
            )
            .child(badge_pill(
                locale.tr("Active", "运行中", "執行中"),
                with_alpha(theme.success, 0.14),
                theme.success,
            )),
    );

    // Quick-focus pills for currently active Embedded Browser, Computer Use, or Phone views.
    let mut launch_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));

    if active_browser {
        let b = bridge.clone();
        let bid = bot.id.clone();
        launch_row = launch_row.child(pill_button(
            locale.tr("View browser", "查看浏览器", "查看瀏覽器"),
            Some(icons::globe()),
            pal.soft_tint,
            theme.surface_hover,
            pal.accent,
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: crate::bridge::BotStageModality::Browser,
                    target_id: None,
                });
            },
        ));
    }

    if active_computer {
        let b = bridge.clone();
        let bid = bot.id.clone();
        launch_row = launch_row.child(pill_button(
            locale.tr("View desktop", "查看桌面", "查看桌面"),
            Some(icons::monitor()),
            pal.soft_tint,
            theme.surface_hover,
            pal.accent,
            None,
            move || {
                b.send(BotSpaceCommand::OpenBotStage {
                    bot_id: bid.clone(),
                    modality: crate::bridge::BotStageModality::Computer,
                    target_id: None,
                });
            },
        ));
    }

    if active_phone {
        for (device_id, display_name) in &caps.connected_phones {
            let b = bridge.clone();
            let bid = bot.id.clone();
            let did = device_id.clone();
            let label = locale.tr_fmt(
                "Phone · {name}",
                "手机 · {name}",
                "手機 · {name}",
                &[("name", display_name.clone())],
            );
            launch_row = launch_row.child(pill_button(
                &label,
                Some(icons::smartphone()),
                pal.soft_tint,
                theme.surface_hover,
                pal.accent,
                None,
                move || {
                    b.send(BotSpaceCommand::OpenBotStage {
                        bot_id: bid.clone(),
                        modality: crate::bridge::BotStageModality::Phone,
                        target_id: Some(did.clone()),
                    });
                },
            ));
        }
    }

    card = card.child(launch_row);

    // Quiet auto-open toggle (defaults to off).
    let auto_open = caps.auto_open_stage_on_control;
    let b_toggle = bridge.clone();
    card = card.child(
        view()
            .w_full()
            .pt(px(4.0))
            .border_t_1()
            .border_color(theme.border_subtle)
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
                        text(locale.tr(
                            "Auto-open live view on device control",
                            "控制设备时自动显示画面",
                            "控制裝置時自動顯示畫面",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg),
                    )
                    .child(
                        text(locale.tr(
                            "Off keeps routine runs quiet in the bottom bar; handoffs always prompt",
                            "关闭时后台运行仅显示底部状态条，需人工接管时仍会提示",
                            "關閉時後台執行僅顯示底部狀態列，需人工接管時仍會提示",
                        ))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(toggle_switch(auto_open, pal.accent, theme, move || {
                b_toggle.send(BotSpaceCommand::SetBotAutoOpenLiveStage(!auto_open));
            })),
    );

    Some(card)
}

pub(crate) fn render_bot_host_environment_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    home_dir: String,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let expanded = sig.readiness_expanded.get();
    let b_refresh = bridge.clone();
    let b_copy_home = bridge.clone();
    let home_copy = home_dir.clone();
    let host_label = if status.authority_host_label.trim().is_empty() {
        locale.tr("This computer", "本机", "本機").to_string()
    } else {
        status.authority_host_label.clone()
    };

    let (ready_badge, ready_bg, ready_fg) =
        if let Some(caps) = snap.live_platform_capabilities.as_ref() {
            let cua_ok = caps.cua_driver_meets_floor;
            let audio_ok = caps.audio_capture == BotLiveCapabilitySupport::Full
                && caps.audio_playback == BotLiveCapabilitySupport::Full;
            let checks = [
                cua_ok,
                audio_ok,
                caps.physical_input_monitor == BotLiveCapabilitySupport::Full,
                caps.click_through_overlay == BotLiveCapabilitySupport::Full,
                caps.capture_hud_exclusion == BotLiveCapabilitySupport::Full,
                caps.virtual_desktop_fallback == BotLiveCapabilitySupport::Full,
            ];
            let ready_count = checks.iter().filter(|&&ok| ok).count();
            if ready_count == checks.len() {
                (
                    locale.tr("All ready", "全部就绪", "全部就緒").to_string(),
                    with_alpha(theme.success, 0.13),
                    theme.success,
                )
            } else {
                (
                    locale.tr_fmt(
                        "{ready}/{total} ready",
                        "{ready}/{total} 项就绪",
                        "{ready}/{total} 項就緒",
                        &[
                            ("ready", ready_count.to_string()),
                            ("total", checks.len().to_string()),
                        ],
                    ),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )
            }
        } else {
            (
                locale.tr("Not checked", "未检测", "未檢測").to_string(),
                theme.surface_subtle,
                theme.fg_muted,
            )
        };

    let mut card = card_box(theme)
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
                        .gap(px(6.0))
                        .child(
                            svg(icons::laptop())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(host_label)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill(
                            locale.tr("Local", "本机", "本機"),
                            with_alpha(theme.success, 0.13),
                            theme.success,
                        )),
                )
                .child(badge_pill(ready_badge, ready_bg, ready_fg)),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    button()
                        .on_press(move || sig.readiness_expanded.set(!sig.readiness_expanded.get()))
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(9.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(locale.tr(
                                "Diagnostics & workspace directory",
                                "环境诊断与工作目录",
                                "環境診斷與工作目錄",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary)
                            .truncate(),
                        )
                        .child(
                            svg(if expanded {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(icon_btn(
                    icons::refresh_cw(),
                    28.0,
                    12.5,
                    theme.fg_muted,
                    theme.surface_hover,
                    Some(theme.surface_subtle),
                    move || {
                        b_refresh.send(BotSpaceCommand::RefreshBotLiveCapabilities);
                    },
                )),
        );

    if expanded {
        if !home_dir.is_empty() {
            let b_c = b_copy_home;
            let hc = home_copy;
            let display_home = shorten_display_path(&home_dir);
            card = card.child(
                view()
                    .w_full()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(9.0))
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        text(display_home)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(icon_btn(
                        icons::copy(),
                        22.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || b_c.send(BotSpaceCommand::CopyText(hc.clone())),
                    )),
            );
        }

        if let Some(caps) = snap.live_platform_capabilities.as_ref() {
            let cua_support = if caps.cua_driver_meets_floor {
                BotLiveCapabilitySupport::Full
            } else if caps.cua_driver_version.is_some() {
                BotLiveCapabilitySupport::Degraded
            } else {
                BotLiveCapabilitySupport::Unavailable
            };
            let cua_detail = match caps.cua_driver_version.as_deref() {
                Some(ver) if caps.cua_persistent_transport => {
                    Some(format!("cua-driver {ver} · MCP"))
                }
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

            card = card
                .child(view().w_full().h(px(1.0)).bg(theme.border_subtle))
                .child(info_row(
                    locale.tr("Display server", "显示会话", "顯示工作階段"),
                    display_server_label(caps.display_server, locale).to_string(),
                    theme,
                ))
                .child(readiness_row(
                    locale.tr("Desktop driver", "桌面执行驱动", "桌面執行驅動"),
                    cua_detail,
                    cua_support,
                    locale,
                    theme,
                ))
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
                .child(readiness_row(
                    locale.tr("Click-through overlay", "点击穿透标注层", "點擊穿透標註層"),
                    None,
                    caps.click_through_overlay,
                    locale,
                    theme,
                ))
                .child(readiness_row(
                    locale.tr("HUD capture exclusion", "截屏隐藏浮条", "截圖隱藏浮條"),
                    None,
                    caps.capture_hud_exclusion,
                    locale,
                    theme,
                ))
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
                card = card.child(view().w_full().h(px(1.0)).bg(theme.border_subtle));
                for note in caps.notes.iter().take(4) {
                    card = card.child(
                        text(note.clone())
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    );
                }
            }
        } else {
            card = card.child(
                text(locale.tr(
                    "Click refresh to inspect desktop driver, audio, and overlay support.",
                    "点击右侧刷新按钮检查桌面驱动、音频与浮层支持状态。",
                    "點擊右側重新整理按鈕檢查桌面驅動、音訊與浮層支援狀態。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        }
    }

    card
}
