//! Third-party Cloud Assistant UI surfaces inside Vibex Bot Space:
//! - 1-step Connect / Reconnect Cloud Assistant dialog
//! - Capability-gated Direct Chat status & conversation switcher bar
//! - Inline collapsible `CloudAssistantHandoffCard` for local Bot timelines
//! - Unified `Needs you` decision cards (`ApproveHandoffSend`, `ApproveCloudAction`,
//!   `ExternalAppRequired`)
//! - Dedicated Cloud Assistant Inspector (Account & Sync, Delegation Grants, Disconnect)

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{
    BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState, BotId, BotNeedsYouEntry,
    BotSilhouetteSpec, BotStatusSnapshot, CloudAssistantAccountId,
    CloudAssistantAccountUpdateRequest, CloudAssistantAccountView, CloudAssistantAuthKind,
    CloudAssistantConnectRequest, CloudAssistantConnectionState, CloudAssistantConnectorId,
    CloudAssistantConnectorSummary, CloudAssistantHandoffCardPayload,
    CloudAssistantHandoffConsentDecision, CloudAssistantHandoffGrantRequest,
    CloudAssistantHandoffPhase, CloudAssistantNeedsYouKind, CloudAssistantNeedsYouPayload,
    CloudAssistantOpenConversationRequest, CloudAssistantReconnectRequest,
    CloudAssistantResolveApprovalRequest, CloudAssistantResolveHandoffConsentRequest,
    default_bot_silhouette, unix_timestamp_ms,
};
use vibex_ui::bot_avatar::{gallery_presets, parse_silhouette_json, to_silhouette_json};

use crate::avatar::{AvatarLiveClock, bot_avatar_circle, bot_avatar_live};
use crate::bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot};
use crate::carousel::{AvatarCarouselSignals, avatar_preset_carousel, preset_label};
use crate::color_picker::{ColorPickerSignals, rainbow_color_trigger, render_color_picker_panel};
use crate::controls::{
    badge_pill, format_short_relative_time, icon_btn, pill_button, toggle_switch,
};
use crate::icons;
use crate::inspector::primitives::{card_box, card_section_static_header, info_row, styled_input};
use crate::theme::{ALL_AVATAR_COLORS, SpaceTheme, avatar_color_label, bot_palette, with_alpha};

/// Local ephemeral state for the 1-step Connect / Reconnect Cloud Assistant dialog.
#[derive(Clone, Copy)]
pub struct CloudAssistantDialogSignals {
    pub api_key: Signal<String>,
    pub display_name: Signal<String>,
    pub color: Signal<BotAvatarColor>,
    pub color_picker_open: Signal<bool>,
    pub color_picker: ColorPickerSignals,
    pub custom_silhouette: Signal<Option<BotSilhouetteSpec>>,
    pub json_open: Signal<bool>,
    pub json_text: Signal<String>,
    pub json_error: Signal<Option<String>>,
    pub carousel: AvatarCarouselSignals,
}

impl Default for CloudAssistantDialogSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl CloudAssistantDialogSignals {
    pub fn new() -> Self {
        Self {
            api_key: signal(String::new()),
            display_name: signal(String::new()),
            color: signal(BotAvatarColor::Teal),
            color_picker_open: signal(false),
            color_picker: ColorPickerSignals::new(),
            custom_silhouette: signal(None),
            json_open: signal(false),
            json_text: signal(String::new()),
            json_error: signal(None),
            carousel: AvatarCarouselSignals::new(),
        }
    }

    pub fn reset(&self) {
        self.api_key.set(String::new());
        self.display_name.set(String::new());
        self.color.set(BotAvatarColor::Teal);
        self.color_picker_open.set(false);
        self.color_picker.reset();
        self.custom_silhouette.set(None);
        self.json_open.set(false);
        self.json_text.set(String::new());
        self.json_error.set(None);
        self.carousel.reset();
    }
}

fn avatar_color_wire_value(color: BotAvatarColor) -> String {
    match color {
        BotAvatarColor::Slate => "slate".to_string(),
        BotAvatarColor::Indigo => "indigo".to_string(),
        BotAvatarColor::Sky => "sky".to_string(),
        BotAvatarColor::Teal => "teal".to_string(),
        BotAvatarColor::Emerald => "emerald".to_string(),
        BotAvatarColor::Amber => "amber".to_string(),
        BotAvatarColor::Coral => "coral".to_string(),
        BotAvatarColor::Rose => "rose".to_string(),
        BotAvatarColor::Plum => "plum".to_string(),
        BotAvatarColor::Obsidian => "obsidian".to_string(),
        BotAvatarColor::Monochrome => "monochrome".to_string(),
        BotAvatarColor::Custom { .. } => color.to_hex(),
    }
}

fn locale_tag_candidates(locale: BotSpaceLocale) -> &'static [&'static str] {
    match locale {
        BotSpaceLocale::En => &["en-US", "en"],
        BotSpaceLocale::ZhCn => &["zh-CN", "zh-Hans", "zh"],
        BotSpaceLocale::ZhTw => &["zh-TW", "zh-Hant", "zh-CN", "zh"],
        BotSpaceLocale::Ja => &["ja-JP", "ja"],
        BotSpaceLocale::Ko => &["ko-KR", "ko"],
        BotSpaceLocale::De => &["de-DE", "de"],
        BotSpaceLocale::Fr => &["fr-FR", "fr"],
        BotSpaceLocale::Es => &["es-ES", "es"],
        BotSpaceLocale::PtBr => &["pt-BR", "pt"],
        BotSpaceLocale::Ru => &["ru-RU", "ru"],
    }
}

/// Resolves the best localized description for a Cloud Assistant connector,
/// preferring the owning plugin's `descriptionLocales` entries when present.
pub(crate) fn localized_connector_description(
    connector: &CloudAssistantConnectorSummary,
    locale: BotSpaceLocale,
) -> &str {
    for key in locale_tag_candidates(locale) {
        if let Some(value) = connector.description_locales.get(*key)
            && !value.trim().is_empty()
        {
            return value.trim();
        }
        if let Some((_, value)) = connector
            .description_locales
            .iter()
            .find(|(k, v)| k.eq_ignore_ascii_case(key) && !v.trim().is_empty())
        {
            return value.trim();
        }
    }
    connector.description.trim()
}

fn svg_uses_current_color(markup: &str) -> bool {
    let lower = markup.to_ascii_lowercase();
    lower.contains("currentcolor")
        && !lower.contains("<lineargradient")
        && !lower.contains("<radialgradient")
}

fn decode_base64_standard(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn decode_monochrome_svg_data_uri(uri: &str) -> Option<String> {
    const MAX_ENCODED_LEN: usize = 256 * 1024;
    let trimmed = uri.trim();
    let (header, payload) = trimmed.split_once(',')?;
    let header_lower = header.to_ascii_lowercase();
    if !header_lower.starts_with("data:image/svg+xml") || !header_lower.contains(";base64") {
        return None;
    }
    if payload.is_empty() || payload.len() > MAX_ENCODED_LEN {
        return None;
    }
    let bytes = decode_base64_standard(payload)?;
    let markup = String::from_utf8(bytes).ok()?;
    let trimmed_markup = markup.trim();
    if !trimmed_markup.contains("<svg") || !svg_uses_current_color(trimmed_markup) {
        return None;
    }
    Some(trimmed_markup.to_owned())
}

fn render_connector_logo(
    connector: Option<&CloudAssistantConnectorSummary>,
    size_px: f32,
    radius_px: f32,
    theme: SpaceTheme,
    mono_color: Hsla,
) -> AnyElement {
    let icon_uri = connector.and_then(|c| c.icon_for_theme(theme.dark));
    let mut slot = view()
        .size(px(size_px))
        .rounded(px(radius_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .overflow_hidden();

    if let Some(uri) = icon_uri {
        if let Some(mono_svg) = decode_monochrome_svg_data_uri(uri) {
            slot = slot.child(
                svg(ImageSrc::svg_markup(&mono_svg))
                    .size(px(size_px))
                    .text_color(mono_color),
            );
        } else {
            slot = slot.child(
                image(ImageSrc::from(uri.to_string()))
                    .size(px(size_px))
                    .rounded(px(radius_px)),
            );
        }
    } else {
        slot = slot.child(
            svg(icons::cloud())
                .size(px((size_px * 0.85).clamp(12.0, 24.0)))
                .text_color(mono_color),
        );
    }
    slot.into_element()
}

/// Human-readable status label and semantic tone color for a Cloud Assistant state.
/// Always paired with text — never relies on color alone.
pub fn connection_state_badge(
    state: CloudAssistantConnectionState,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
) -> (&'static str, Hsla) {
    match state {
        CloudAssistantConnectionState::Ready => {
            (locale.tr("Ready", "已连接", "已連線"), theme.success)
        }
        CloudAssistantConnectionState::SignedOut => (
            locale.tr("Signed out", "需重新登录", "需重新登入"),
            theme.warning,
        ),
        CloudAssistantConnectionState::Unreachable => (
            locale.tr("Unreachable", "暂时不可达", "暫時無法連線"),
            theme.danger,
        ),
        CloudAssistantConnectionState::Paused => {
            (locale.tr("Paused", "已暂停", "已暫停"), theme.fg_muted)
        }
        CloudAssistantConnectionState::DisabledByAdvisory => {
            (locale.tr("Disabled", "已停用", "已停用"), theme.danger)
        }
    }
}

/// Finds the Cloud Assistant account linked to a Bot, if any.
pub fn account_for_bot<'a>(
    snap: &'a BotSpaceSnapshot,
    bot_id: &vibex_core::BotId,
) -> Option<&'a CloudAssistantAccountView> {
    snap.cloud_assistant_accounts
        .iter()
        .find(|acc| &acc.bot_id == bot_id)
}

/// Renders the 1-step Connect / Reconnect Cloud Assistant modal inside `BotMainRoot`.
pub fn render_cloud_assistant_connect_dialog(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: CloudAssistantDialogSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let dlg = &snap.cloud_assistant_dialog;
    let reconnect_account = dlg.reconnect_account_id.as_ref().and_then(|id| {
        snap.cloud_assistant_accounts
            .iter()
            .find(|acc| &acc.account_id == id)
    });
    let is_reconnect = reconnect_account.is_some();

    let connector_summary = if let Some(acc) = reconnect_account {
        snap.cloud_assistant_connectors
            .iter()
            .find(|c| c.connector_id == acc.connector_id)
    } else if let Some(selected_id) = dlg.selected_connector_id.as_ref() {
        snap.cloud_assistant_connectors
            .iter()
            .find(|c| &c.connector_id == selected_id)
            .or_else(|| snap.cloud_assistant_connectors.first())
    } else {
        snap.cloud_assistant_connectors.first()
    };
    let has_connector = connector_summary.is_some();
    let active_connector_id = connector_summary
        .map(|c| c.connector_id.clone())
        .or_else(|| reconnect_account.map(|a| a.connector_id.clone()));
    let service_name = connector_summary
        .map(|c| c.display_name.clone())
        .or_else(|| reconnect_account.map(|a| a.connector_display_name.clone()))
        .unwrap_or_else(|| {
            locale
                .tr("Cloud Assistant", "云端助手", "雲端助手")
                .to_string()
        });
    let service_description = connector_summary
        .map(|c| localized_connector_description(c, locale).to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            locale
                .tr(
                    "Connect an external cloud assistant account into Vibex Bot Space.",
                    "将外部云端助手账号接入 Vibex Bot 空间。",
                    "將外部雲端助手帳號接入 Vibex Bot 空間。",
                )
                .to_string()
        });
    let auth_kind = connector_summary
        .map(|c| c.auth_kind)
        .unwrap_or(CloudAssistantAuthKind::ApiKey);
    let is_builtin = connector_summary.map(|c| c.is_builtin).unwrap_or(false);
    let connector_plugin_id = connector_summary.and_then(|c| c.plugin_id.clone());
    let allowed_hosts = connector_summary
        .map(|c| c.allowed_hosts.clone())
        .unwrap_or_default();
    let oauth_connected = connector_summary
        .map(|c| c.oauth_connected)
        .unwrap_or(false);
    let help_url = connector_summary.and_then(|c| {
        c.account_help_url
            .clone()
            .or_else(|| c.service_home_url.clone())
    });

    let title = if is_reconnect {
        locale.tr_fmt(
            "Reconnect {service}",
            "重新连接 {service}",
            "重新連線 {service}",
            &[("service", service_name.to_string())],
        )
    } else {
        locale
            .tr("Connect Cloud Assistant", "接入云端助手", "接入雲端助手")
            .to_string()
    };

    let submit_label = if dlg.busy {
        locale
            .tr("Verifying credential", "正在验证凭证", "正在驗證憑證")
            .to_string()
    } else if is_reconnect {
        locale.tr_fmt(
            "Reconnect {service}",
            "重新连接 {service}",
            "重新連線 {service}",
            &[("service", service_name.to_string())],
        )
    } else {
        locale.tr_fmt(
            "Connect {service}",
            "连接 {service}",
            "連線 {service}",
            &[("service", service_name.to_string())],
        )
    };

    let b_backdrop = bridge.clone();
    let b_close = bridge.clone();
    let b_submit = bridge.clone();
    let b_submit_enter = bridge.clone();
    let busy = dlg.busy;
    let reconnect_id = dlg.reconnect_account_id.clone();
    let reconnect_id_enter = dlg.reconnect_account_id.clone();
    let submit_connector_id = active_connector_id.clone();
    let submit_connector_id_enter = active_connector_id.clone();
    let requires_api_key = auth_kind == CloudAssistantAuthKind::ApiKey;
    let requires_oauth = matches!(
        auth_kind,
        CloudAssistantAuthKind::OAuthPkce | CloudAssistantAuthKind::OAuthDevice
    );

    let do_submit = move |b: &Arc<BotSpaceBridge>,
                          reconnect: &Option<vibex_core::CloudAssistantAccountId>,
                          connector_id: &Option<CloudAssistantConnectorId>,
                          raw_key: String| {
        if busy {
            return;
        }
        let trimmed_key = raw_key.trim().to_string();
        if requires_api_key && trimmed_key.is_empty() {
            return;
        }
        if requires_oauth && !oauth_connected {
            return;
        }
        let api_key_opt = if requires_api_key {
            Some(trimmed_key)
        } else {
            None
        };
        if let Some(account_id) = reconnect.clone() {
            b.send(BotSpaceCommand::ReconnectCloudAssistant(
                CloudAssistantReconnectRequest {
                    account_id,
                    api_key: api_key_opt,
                },
            ));
        } else if let Some(cid) = connector_id.clone() {
            if sig.json_error.get_untracked().is_some() {
                return;
            }
            let name = sig.display_name.get_untracked().trim().to_string();
            let color = avatar_color_wire_value(sig.color.get_untracked());
            let custom_silhouette = sig.custom_silhouette.get_untracked();
            b.send(BotSpaceCommand::ConnectCloudAssistant(
                CloudAssistantConnectRequest {
                    connector_id: cid,
                    api_key: api_key_opt,
                    display_name: (!name.is_empty()).then_some(name),
                    accent_color: Some(color),
                    custom_silhouette,
                },
            ));
        }
    };

    let header = view()
        .w_full()
        .px(px(20.0))
        .py(px(14.0))
        .flex_row()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(icons::cloud())
                        .size(px(16.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    text(title)
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                ),
        )
        .child(
            button()
                .on_press(move || {
                    sig.reset();
                    b_close.send(BotSpaceCommand::CloseCloudAssistantDialog);
                })
                .size(px(26.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    svg(icons::x_mark())
                        .size(px(14.0))
                        .text_color(theme.fg_muted),
                ),
        );

    let mut body = view().w_full().gap(px(14.0));

    let footer: AnyElement = if !is_reconnect && !has_connector {
        let b_market = bridge.clone();
        body = body.child(
            view()
                .w_full()
                .p(px(16.0))
                .rounded(px(10.0))
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border_subtle)
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "No Cloud Assistant plugins installed yet",
                        "尚未安装云端助手连接器插件",
                        "尚未安裝雲端助手連接器外掛",
                    ))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Cloud Assistants such as Manus, Muse, and Dots are distributed as optional plugins in the Marketplace. Install the ones you want, then return here to connect your account.",
                        "Manus、Muse、Dots 等云端助手以独立插件形式提供在插件市场中。请先前往插件市场按需选择下载安装，完成后即可在此接入账号。",
                        "Manus、Muse、Dots 等雲端助手以獨立外掛形式提供在外掛市場中。請先前往外掛市場按需下載安裝，完成後即可在此接入帳號。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );

        // Calm local-isolation reassurance
        body = body.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(with_alpha(theme.primary, if theme.dark { 0.10 } else { 0.06 }))
                .border_1()
                .border_color(with_alpha(theme.primary, 0.20))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(
                    svg(icons::shield_alert())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    text(locale.tr(
                        "Only messages you explicitly send are shared with a Cloud Assistant. Your local workspaces, Git repositories, terminal, and model credentials are never exposed.",
                        "仅你主动发送的消息会传给云端助手；本地代码仓库、终端、MCP 工具与模型密钥绝不会暴露给外部服务。",
                        "僅你主動發送的訊息會傳給雲端助手；本地程式碼倉庫、終端、MCP 工具與模型金鑰絕不會暴露給外部服務。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                ),
        );

        let b_cancel = bridge.clone();
        view()
            .w_full()
            .px(px(20.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(pill_button(
                locale.tr("Cancel", "取消", "取消"),
                None,
                theme.surface_card,
                theme.border,
                theme.fg,
                None,
                move || {
                    sig.reset();
                    b_cancel.send(BotSpaceCommand::CloseCloudAssistantDialog);
                },
            ))
            .child(pill_button(
                locale.tr("Browse Marketplace", "前往插件市场下载", "前往外掛市場下載"),
                Some(icons::plus()),
                theme.primary,
                theme.primary,
                theme.primary_fg,
                None,
                move || {
                    sig.reset();
                    b_market.send(BotSpaceCommand::CloseCloudAssistantDialog);
                    b_market.send(BotSpaceCommand::OpenPluginsConnectors { plugin_id: None });
                },
            ))
            .into_element()
    } else {
        // Multi-connector picker strip (shown on fresh connect)
        if !is_reconnect {
            let mut picker_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0));
            for connector in &snap.cloud_assistant_connectors {
                let is_selected = active_connector_id
                    .as_ref()
                    .is_some_and(|id| id == &connector.connector_id);
                let cid = connector.connector_id.clone();
                let b_pick = bridge.clone();
                let label = connector.display_name.clone();
                let logo = render_connector_logo(
                    Some(connector),
                    15.0,
                    3.5,
                    theme,
                    if is_selected {
                        theme.primary
                    } else {
                        theme.fg_secondary
                    },
                );
                picker_row = picker_row.child(
                    button()
                        .on_press(move || {
                            sig.api_key.set(String::new());
                            b_pick
                                .send(BotSpaceCommand::SelectCloudAssistantConnector(cid.clone()));
                        })
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(999.0))
                        .bg(if is_selected {
                            with_alpha(theme.primary, 0.14)
                        } else {
                            theme.surface_card
                        })
                        .border_1()
                        .border_color(if is_selected {
                            theme.primary
                        } else {
                            theme.border_subtle
                        })
                        .hover(move |s| s.bg(theme.surface_hover))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(logo)
                        .child(
                            text(label)
                                .text_size(px(11.5))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_selected {
                                    theme.primary
                                } else {
                                    theme.fg_secondary
                                }),
                        ),
                );
            }
            let b_browse = bridge.clone();
            picker_row = picker_row.child(
                button()
                    .on_press(move || {
                        sig.reset();
                        b_browse.send(BotSpaceCommand::CloseCloudAssistantDialog);
                        b_browse.send(BotSpaceCommand::OpenPluginsConnectors { plugin_id: None });
                    })
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(999.0))
                    .border_1()
                    .border_color(theme.border)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(svg(icons::plus()).size(px(11.0)).text_color(theme.fg_muted))
                    .child(
                        text(locale.tr("Browse connectors", "发现更多连接器", "探索更多連接器"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    ),
            );
            body = body.child(picker_row);
        }

        // Selected connector summary card
        let service_logo = render_connector_logo(connector_summary, 32.0, 7.0, theme, theme.fg);
        let mut service_info = view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(3.0))
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(service_name.clone())
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(badge_pill(
                        if is_builtin {
                            locale.tr("Built-in", "官方内置", "官方內建")
                        } else {
                            locale.tr("Plugin", "插件连接器", "外掛連接器")
                        },
                        with_alpha(theme.primary, 0.12),
                        theme.primary,
                    )),
            )
            .child(
                text(service_description)
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        if !is_builtin && !allowed_hosts.is_empty() {
            service_info = service_info.child(
                text(locale.tr_fmt(
                    "Allowed HTTPS: {hosts}",
                    "允许访问域名：{hosts}",
                    "允許存取網域：{hosts}",
                    &[("hosts", allowed_hosts.join(", "))],
                ))
                .text_size(px(10.5))
                .text_color(theme.fg_muted),
            );
        }

        let mut service_card = view()
            .w_full()
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(service_logo)
            .child(service_info);

        if let Some(url) = help_url {
            let b_help = bridge.clone();
            let help_label = if requires_api_key {
                locale.tr("Get API key", "获取 API Key", "取得 API Key")
            } else {
                locale.tr("Open service", "前往官网", "前往官網")
            };
            service_card = service_card.child(
                button()
                    .on_press(move || {
                        b_help.send(BotSpaceCommand::OpenExternalUrl(url.clone()));
                    })
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(theme.border)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        text(help_label)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary),
                    )
                    .child(
                        svg(icons::external_link())
                            .size(px(11.0))
                            .text_color(theme.primary),
                    ),
            );
        }
        body = body.child(service_card);

        // Auth section adapts to connector's declared auth_kind
        if requires_api_key {
            let placeholder = locale.tr_fmt(
                "Paste your {service} API key",
                "粘贴你的 {service} API Key",
                "貼上你的 {service} API Key",
                &[("service", service_name.clone())],
            );
            body = body.child(
                view()
                    .w_full()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr("API Key", "API Key", "API Key"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(36.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border)
                            .justify_center()
                            .child(
                                input()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .masked(true)
                                    .value(move || sig.api_key.get())
                                    .placeholder(placeholder)
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.primary)
                                    .text_size(px(12.5))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| sig.api_key.set(v.to_string()))
                                    .on_submit(move |v: &str| {
                                        do_submit(
                                            &b_submit_enter,
                                            &reconnect_id_enter,
                                            &submit_connector_id_enter,
                                            v.to_string(),
                                        );
                                    }),
                            ),
                    ),
            );
        } else if requires_oauth {
            let mut oauth_card = view()
                .w_full()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(locale.tr("OAuth 2.0", "OAuth 2.0 授权", "OAuth 2.0 授權"))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                )
                                .child(badge_pill(
                                    if oauth_connected {
                                        locale.tr("Signed in", "已登录", "已登入")
                                    } else {
                                        locale.tr("Sign-in required", "待登录", "待登入")
                                    },
                                    with_alpha(
                                        if oauth_connected {
                                            theme.success
                                        } else {
                                            theme.warning
                                        },
                                        0.14,
                                    ),
                                    if oauth_connected {
                                        theme.success
                                    } else {
                                        theme.warning
                                    },
                                )),
                        )
                        .child(
                            text(if oauth_connected {
                                locale.tr(
                                    "OAuth token is stored securely in your host keychain. Connect to create your Cloud Assistant.",
                                    "OAuth 令牌已安全保存在系统密钥链中，点击下方按钮即可完成接入。",
                                    "OAuth 權杖已安全儲存在系統鑰匙圈中，點擊下方按鈕即可完成接入。",
                                )
                            } else {
                                locale.tr(
                                    "Sign in via your browser first. Tokens stay on the Vibex host and are never shared with plugins.",
                                    "请先在浏览器中完成授权登录，令牌仅由 Vibex 宿主保管。",
                                    "請先在瀏覽器中完成授權登入，權杖僅由 Vibex 宿主保管。",
                                )
                            })
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                );
            if let Some(pid) = connector_plugin_id.clone() {
                let b_oauth = bridge.clone();
                oauth_card = oauth_card.child(pill_button(
                    if oauth_connected {
                        locale.tr("Re-authorize", "重新授权", "重新授權")
                    } else {
                        locale.tr("Sign in in browser", "在浏览器中登录", "在瀏覽器中登入")
                    },
                    Some(icons::external_link()),
                    if oauth_connected {
                        theme.surface_elevated
                    } else {
                        theme.primary
                    },
                    if oauth_connected {
                        theme.border
                    } else {
                        theme.primary
                    },
                    if oauth_connected {
                        theme.fg
                    } else {
                        theme.primary_fg
                    },
                    None,
                    move || {
                        b_oauth.send(BotSpaceCommand::StartPluginOAuthForConnector {
                            plugin_id: pid.clone(),
                        });
                    },
                ));
            }
            body = body.child(oauth_card);
        } else {
            body = body.child(
                view()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .child(
                        text(locale.tr(
                            "Credentials for this connector are managed by the installed plugin. Continue to verify and bind your account.",
                            "此连接器的登录凭证由对应插件托管，点击连接即可验证并接入你的云端账号。",
                            "此連接器的登入憑證由對應外掛託管，點擊連線即可驗證並接入你的雲端帳號。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                    ),
            );
        }

        // Optional display name & customizable 3D Bot avatar (only on fresh connect)
        let cur_json_err = if !is_reconnect {
            let cur_color = sig.color.get();
            let cur_color_picker_open = sig.color_picker_open.get();
            let cur_custom = sig.custom_silhouette.get();
            let cur_json_open = sig.json_open.get();
            let cur_json_text = sig.json_text.get();
            let cur_json_err = sig.json_error.get();

            let preview_spec = cur_custom.clone().unwrap_or_else(default_bot_silhouette);
            let preview_avatar = BotAvatar {
                kind: BotAvatarKind::Silhouette {
                    spec: preview_spec.clone(),
                },
                tile_color: cur_color,
                outfit: None,
                revision: 1,
            };
            let presets = gallery_presets();
            let active_shape_label = presets
                .iter()
                .find(|p| p.spec.id == preview_spec.id)
                .map(|p| preset_label(p, locale).to_string())
                .unwrap_or_else(|| preview_spec.name.clone());
            let active_color_label = avatar_color_label(cur_color, theme.dark, locale);

            let avatar_preview_tile = view()
                .size(px(62.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(bot_avatar_live(
                    "cloud-assistant-connect-preview",
                    &preview_avatar,
                    BotExpressionState::Idle,
                    54.0,
                    theme.dark,
                    false,
                    avatar_clock,
                ));

            let name_col = view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(5.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(locale.tr(
                                "Display name (optional)",
                                "显示名称（可选）",
                                "顯示名稱（選填）",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(format!("{active_shape_label} · {active_color_label}"))
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(34.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border)
                        .justify_center()
                        .child(
                            input()
                                .w_full()
                                .min_w(px(0.0))
                                .value(move || sig.display_name.get())
                                .placeholder(service_name.clone())
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| sig.display_name.set(v.to_string())),
                        ),
                );

            let identity_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(avatar_preview_tile)
                .child(name_col);

            let preset_carousel = avatar_preset_carousel(
                Some(preview_spec.id.clone()),
                cur_color,
                locale,
                theme,
                avatar_clock,
                sig.carousel,
                true,
                move |preset| {
                    sig.custom_silhouette.set(Some(preset.spec.clone()));
                    sig.color.set(preset.default_color);
                    sig.json_error.set(None);
                    if sig.json_open.with_untracked(|v| *v) {
                        sig.json_text.set(to_silhouette_json(&preset.spec));
                    }
                },
            );

            let mut color_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(7.0));
            for c in ALL_AVATAR_COLORS {
                let p = bot_palette(c, theme.dark);
                let is_sel = cur_color == c;
                color_row = color_row.child(
                    button()
                        .on_press(move || sig.color.set(c))
                        .size(px(22.0))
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
                22.0,
                16.0,
                move || {
                    let next = !sig.color_picker_open.with_untracked(|v| *v);
                    sig.color_picker_open.set(next);
                },
            ));

            let mut color_section = view().w_full().gap(px(8.0)).child(color_row);
            if cur_color_picker_open {
                color_section = color_section.child(render_color_picker_panel(
                    cur_color,
                    sig.color_picker,
                    locale,
                    theme,
                    move |picked| sig.color.set(picked),
                    move || sig.color_picker_open.set(false),
                ));
            }

            let template_json = to_silhouette_json(&preview_spec);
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
                        theme.surface_subtle,
                        theme.border_subtle,
                        theme.fg_secondary,
                        None,
                        move || {
                            let next_open = !sig.json_open.with_untracked(|v| *v);
                            if next_open && sig.json_text.with_untracked(|s| s.trim().is_empty()) {
                                sig.json_text.set(template_json.clone());
                            }
                            sig.json_open.set(next_open);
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
                        sig.json_text.set(raw.clone());
                        if raw.trim().is_empty() {
                            sig.json_error.set(None);
                            sig.custom_silhouette.set(None);
                        } else {
                            match parse_silhouette_json(&raw) {
                                Ok(valid) => {
                                    sig.custom_silhouette.set(Some(valid.spec));
                                    sig.json_error.set(None);
                                }
                                Err(errs) => {
                                    sig.json_error.set(errs.into_iter().next());
                                }
                            }
                        }
                    },
                ));
                if let Some(ref err) = cur_json_err {
                    panel = panel.child(
                        text(err.clone())
                            .text_size(px(10.5))
                            .text_color(theme.danger),
                    );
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

            body = body.child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .gap(px(10.0))
                    .child(identity_row)
                    .child(preset_carousel)
                    .child(color_section)
                    .child(custom_silhouette_section),
            );
            cur_json_err
        } else {
            None
        };

        // Calm local-isolation reassurance
        body = body.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(with_alpha(theme.primary, if theme.dark { 0.10 } else { 0.06 }))
                .border_1()
                .border_color(with_alpha(theme.primary, 0.20))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(
                    svg(icons::shield_alert())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    text(locale.tr(
                        "Only messages you explicitly send are shared with this Cloud Assistant. Your local workspaces, Git repositories, terminal, and model credentials are never exposed.",
                        "仅你主动发送的消息会传给该云端助手；本地代码仓库、终端、MCP 工具与模型密钥绝不会暴露给外部服务。",
                        "僅你主動發送的訊息會傳給該雲端助手；本地程式碼倉庫、終端、MCP 工具與模型金鑰絕不會暴露給外部服務。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                ),
        );

        if let Some(ref err) = dlg.error {
            body = body.child(
                view()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(8.0))
                    .bg(with_alpha(theme.danger, 0.12))
                    .border_1()
                    .border_color(with_alpha(theme.danger, 0.30))
                    .child(
                        text(err.clone())
                            .text_size(px(11.5))
                            .text_color(theme.danger),
                    ),
            );
        }

        let b_cancel = bridge.clone();
        let can_submit = if busy || active_connector_id.is_none() || cur_json_err.is_some() {
            false
        } else if requires_api_key {
            !sig.api_key.get().trim().is_empty()
        } else if requires_oauth {
            oauth_connected
        } else {
            true
        };
        view()
            .w_full()
            .px(px(20.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(pill_button(
                locale.tr("Cancel", "取消", "取消"),
                None,
                theme.surface_card,
                theme.border,
                theme.fg,
                None,
                move || {
                    sig.reset();
                    b_cancel.send(BotSpaceCommand::CloseCloudAssistantDialog);
                },
            ))
            .child(pill_button(
                submit_label,
                Some(icons::cloud()),
                if can_submit {
                    theme.primary
                } else {
                    with_alpha(theme.primary, 0.45)
                },
                if can_submit {
                    theme.primary
                } else {
                    with_alpha(theme.primary, 0.45)
                },
                theme.primary_fg,
                None,
                move || {
                    do_submit(
                        &b_submit,
                        &reconnect_id,
                        &submit_connector_id,
                        sig.api_key.get_untracked(),
                    );
                },
            ))
            .into_element()
    };

    let dialog_card = view()
        .w(px(520.0))
        .max_w(relative(0.92))
        .max_h(relative(0.88))
        .rounded(px(14.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.border)
        .shadow_xl()
        .overflow_hidden()
        .on_press_down(|_ev: &PressEvent| {})
        .on_press(|_ev: &PressEvent| {})
        .child(header)
        .child(
            scroll()
                .w_full()
                .max_h(px(620.0))
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(view().w_full().px(px(20.0)).py(px(16.0)).child(body)),
        )
        .child(footer);

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(46)
        .bg(theme.scrim)
        .items_center()
        .justify_center()
        .on_press_down(move |_ev: &PressEvent| {
            sig.reset();
            b_backdrop.send(BotSpaceCommand::CloseCloudAssistantDialog);
        })
        .child(dialog_card)
}

/// Filters cached remote conversations for `account_id` against local sidebar
/// topic archive state so archived Cloud Assistant side-chats are excluded from
/// active conversation surfaces (Inspector & status controls) immediately.
pub(crate) fn active_cloud_conversations_for_bot(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    account_id: &CloudAssistantAccountId,
) -> Vec<vibex_core::CloudAssistantConversationView> {
    let archived_session_ids: std::collections::HashSet<&vibex_core::VibexSessionId> = snap
        .topics_for_bot(bot_id)
        .iter()
        .filter(|t| t.archived_at_ms.is_some())
        .map(|t| &t.session_id)
        .collect();
    snap.cloud_assistant_conversations
        .get(account_id)
        .into_iter()
        .flatten()
        .filter(|conv| {
            conv.session_id
                .as_ref()
                .is_none_or(|sid| !archived_session_ids.contains(sid))
        })
        .cloned()
        .collect()
}

/// Renders the capability-gated status and recovery bar at the top of a Cloud
/// Assistant direct chat. Remote conversations themselves live in the left Bot
/// sidebar topic tree (uncapped, with Archived support) and Inspector.
pub fn render_cloud_chat_status_bar(
    snap: &BotSpaceSnapshot,
    account: &CloudAssistantAccountView,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let (state_label, state_color) =
        connection_state_badge(account.connection_state, locale, theme);

    let mut root = view()
        .w_full()
        .px(px(16.0))
        .py(px(8.0))
        .bg(theme.surface_card)
        .border_b_1()
        .border_color(theme.border_subtle)
        .gap(px(8.0));

    let mut top_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0));

    // Left: service pill + state dot & label
    let mut left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .child(badge_pill(
            account.connector_display_name.clone(),
            with_alpha(theme.primary, 0.12),
            theme.primary,
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(view().size(px(7.0)).rounded_full().bg(state_color))
                .child(
                    text(state_label)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(state_color),
                ),
        );

    if let Some(ts) = account.last_synced_at_ms {
        let rel = format_short_relative_time(ts, unix_timestamp_ms(), locale);
        left = left.child(
            text(locale.tr_fmt(
                "Synced {time}",
                "同步于 {time}",
                "同步於 {time}",
                &[("time", rel)],
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        );
    }

    let mut right = view().flex_row().items_center().gap(px(6.0));
    if account.connection_state != CloudAssistantConnectionState::DisabledByAdvisory {
        let acc_sync = account.account_id.clone();
        let b_sync = bridge.clone();
        right = right.child(pill_button(
            locale.tr("Sync now", "立即同步", "立即同步"),
            Some(icons::refresh_cw()),
            theme.surface_elevated,
            theme.border,
            theme.fg_secondary,
            None,
            move || {
                b_sync.send(BotSpaceCommand::RetryCloudAssistantSync {
                    account_id: acc_sync.clone(),
                });
            },
        ));
    }

    if let Some(ref home_url) = account.service_home_url {
        let url_open = home_url.clone();
        let b_open = bridge.clone();
        let svc_name = account.connector_display_name.clone();
        right = right.child(pill_button(
            locale.tr_fmt(
                "Open in {service}",
                "在 {service} 中打开",
                "在 {service} 中開啟",
                &[("service", svc_name)],
            ),
            Some(icons::external_link()),
            theme.surface_elevated,
            theme.border,
            theme.primary,
            None,
            move || b_open.send(BotSpaceCommand::OpenExternalUrl(url_open.clone())),
        ));
    }

    top_row = top_row.child(left).child(right);
    root = root.child(top_row);

    // Non-ready recovery banner
    if account.connection_state != CloudAssistantConnectionState::Ready {
        let acc_rec = account.account_id.clone();
        let b_rec = bridge.clone();
        let acc_retry = account.account_id.clone();
        let b_retry = bridge.clone();
        let detail = account.state_detail.clone().unwrap_or_else(|| {
            match account.connection_state {
                CloudAssistantConnectionState::SignedOut => locale.tr(
                    "Your credential expired or was revoked. Reconnect to resume syncing.",
                    "登录凭证已失效或被撤销，重新登录后即可恢复同步。",
                    "登入憑證已失效或被撤銷，重新登入後即可恢復同步。",
                ),
                CloudAssistantConnectionState::Paused => locale.tr(
                    "Sync is paused. Resume from the Inspector to continue messaging.",
                    "当前已暂停同步，可在右侧栏恢复连接。",
                    "目前已暫停同步，可在右側欄恢復連線。",
                ),
                CloudAssistantConnectionState::DisabledByAdvisory => locale.tr(
                    "This connector plugin was disabled due to a security advisory. Polling and messaging are suspended until you update it.",
                    "此连接器插件因安全通告已被停用，已暂停同步与发送消息，请检查插件更新或断开账号。",
                    "此連接器外掛因安全通告已被停用，已暫停同步與傳送訊息，請檢查外掛更新或中斷帳號。",
                ),
                _ => locale.tr(
                    "Cannot reach the cloud service right now. Vibex will retry with backoff.",
                    "当前暂时无法连接云端服务，Vibex 将自动退避重试。",
                    "目前暫時無法連線至雲端服務，Vibex 將自動退避重試。",
                ),
            }
            .to_string()
        });
        let mut banner = view()
            .w_full()
            .p(px(9.0))
            .rounded(px(8.0))
            .bg(with_alpha(state_color, 0.12))
            .border_1()
            .border_color(with_alpha(state_color, 0.30))
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(detail)
                    .flex_1()
                    .text_size(px(11.5))
                    .text_color(theme.fg),
            );
        if account.connection_state == CloudAssistantConnectionState::DisabledByAdvisory {
            let plugin_id_opt = account.plugin_id.clone();
            let b_upd = bridge.clone();
            let acc_disc = account.account_id.clone();
            let b_disc = bridge.clone();
            banner = banner.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(pill_button(
                        locale.tr("Check plugin update", "检查插件更新", "檢查外掛更新"),
                        Some(icons::refresh_cw()),
                        theme.danger,
                        theme.danger,
                        theme.primary_fg,
                        None,
                        move || {
                            b_upd.send(BotSpaceCommand::OpenPluginsConnectors {
                                plugin_id: plugin_id_opt.clone(),
                            });
                        },
                    ))
                    .child(pill_button(
                        locale.tr("Disconnect account", "断开账号", "中斷帳號"),
                        None,
                        theme.surface_elevated,
                        theme.border,
                        theme.fg,
                        None,
                        move || {
                            b_disc.send(BotSpaceCommand::DisconnectCloudAssistant {
                                account_id: acc_disc.clone(),
                            });
                        },
                    )),
            );
        } else if account.connection_state == CloudAssistantConnectionState::SignedOut {
            let cid_rec = account.connector_id.clone();
            banner = banner.child(pill_button(
                locale.tr("Reconnect", "重新登录", "重新登入"),
                Some(icons::refresh_cw()),
                theme.warning,
                theme.warning,
                theme.primary_fg,
                None,
                move || {
                    b_rec.send(BotSpaceCommand::OpenCloudAssistantDialog {
                        reconnect_account_id: Some(acc_rec.clone()),
                        connector_id: Some(cid_rec.clone()),
                    });
                },
            ));
        } else if account.connection_state == CloudAssistantConnectionState::Unreachable {
            banner = banner.child(pill_button(
                locale.tr("Retry sync", "重试同步", "重試同步"),
                Some(icons::refresh_cw()),
                theme.surface_elevated,
                theme.border,
                theme.fg,
                None,
                move || {
                    b_retry.send(BotSpaceCommand::RetryCloudAssistantSync {
                        account_id: acc_retry.clone(),
                    });
                },
            ));
        }
        root = root.child(banner);
    }

    root
}

/// Renders a unified `Needs you` Cloud Assistant decision card inside Inspector
/// Item Detail or Activity tab.
pub fn render_cloud_needs_you_card(
    entry: &BotNeedsYouEntry,
    payload: &CloudAssistantNeedsYouPayload,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let mut card = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(11.0))
        .bg(with_alpha(
            theme.warning,
            if theme.dark { 0.12 } else { 0.08 },
        ))
        .border_1()
        .border_color(with_alpha(theme.warning, 0.30))
        .gap(px(8.0));

    match payload.kind {
        CloudAssistantNeedsYouKind::ApproveHandoffSend => {
            let handoff_id = payload.handoff_id.clone().unwrap_or_default();
            let draft_sig = signal(
                payload
                    .outbound_draft
                    .clone()
                    .unwrap_or_else(|| entry.detail.clone()),
            );

            let banner = locale.tr_fmt(
                "Will send to {name} ({service})",
                "将发给外部云端助手 {name}（{service}）",
                "將發給外部雲端助手 {name}（{service}）",
                &[
                    ("name", payload.cloud_bot_name.clone()),
                    ("service", payload.connector_display_name.clone()),
                ],
            );

            card = card.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(svg(icons::cloud()).size(px(14.0)).text_color(theme.warning))
                    .child(
                        text(banner)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    ),
            );

            if payload.redaction_warning {
                card = card.child(
                    view()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(7.0))
                        .bg(with_alpha(theme.danger, 0.12))
                        .border_1()
                        .border_color(with_alpha(theme.danger, 0.32))
                        .flex_row()
                        .items_start()
                        .gap(px(6.0))
                        .child(
                            svg(icons::shield_alert())
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(theme.danger),
                        )
                        .child(
                            text(locale.tr(
                                "Potential secrets were detected and masked. Review the draft before sending.",
                                "检测到疑似密钥或敏感凭证并已预脱敏，请仔细核对后再发送。",
                                "偵測到疑似金鑰或敏感憑證並已預脫敏，請仔細核對後再發送。",
                            ))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.0))
                            .text_color(theme.danger),
                        ),
                );
            }

            // Editable outbound prompt draft
            card = card.child(
                view()
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(move || draft_sig.get())
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.0))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| draft_sig.set(v.to_string())),
                    ),
            );

            let hid_send = handoff_id.clone();
            let b_send = bridge.clone();
            let hid_always = handoff_id.clone();
            let b_always = bridge.clone();
            let hid_decline = handoff_id;
            let b_decline = bridge.clone();

            let mut actions = view().w_full().flex_row().flex_wrap().gap(px(6.0));
            actions = actions.child(pill_button(
                locale.tr_fmt(
                    "Send to {name}",
                    "发给 {name}",
                    "發給 {name}",
                    &[("name", payload.cloud_bot_name.clone())],
                ),
                Some(icons::check()),
                theme.primary,
                theme.primary,
                theme.primary_fg,
                None,
                move || {
                    b_send.send(BotSpaceCommand::ResolveCloudAssistantHandoffConsent(
                        CloudAssistantResolveHandoffConsentRequest {
                            handoff_id: hid_send.clone(),
                            decision: CloudAssistantHandoffConsentDecision::SendOnce,
                            edited_prompt: Some(draft_sig.get_untracked()),
                        },
                    ));
                },
            ));

            if !payload.redaction_warning {
                actions = actions.child(pill_button(
                    locale.tr(
                        "Send and remember grant",
                        "发送并记住此授权",
                        "發送並記住此授權",
                    ),
                    None,
                    theme.surface_elevated,
                    theme.border,
                    theme.fg,
                    None,
                    move || {
                        b_always.send(BotSpaceCommand::ResolveCloudAssistantHandoffConsent(
                            CloudAssistantResolveHandoffConsentRequest {
                                handoff_id: hid_always.clone(),
                                decision: CloudAssistantHandoffConsentDecision::SendAndAlwaysAllow,
                                edited_prompt: Some(draft_sig.get_untracked()),
                            },
                        ));
                    },
                ));
            }

            actions = actions.child(pill_button(
                locale.tr("Cancel handoff", "取消委派", "取消委派"),
                Some(icons::x_mark()),
                theme.surface_elevated,
                theme.border,
                theme.fg_muted,
                None,
                move || {
                    b_decline.send(BotSpaceCommand::ResolveCloudAssistantHandoffConsent(
                        CloudAssistantResolveHandoffConsentRequest {
                            handoff_id: hid_decline.clone(),
                            decision: CloudAssistantHandoffConsentDecision::Decline,
                            edited_prompt: None,
                        },
                    ));
                },
            ));
            card = card.child(actions);
        }
        CloudAssistantNeedsYouKind::ApproveCloudAction => {
            let ticket_id = payload.ticket_id.clone().unwrap_or_default();
            let subtitle = locale.tr_fmt(
                "From {name} · Will run in your external account",
                "来自 {name} · 将在你的外部账号中执行",
                "來自 {name} · 將在你的外部帳號中執行",
                &[("name", payload.cloud_bot_name.clone())],
            );
            card = card
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(subtitle)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(when(
                            {
                                let once = payload.once_only;
                                move || once
                            },
                            move || {
                                badge_pill(
                                    locale.tr("Once only", "仅本次有效", "僅本次有效"),
                                    with_alpha(theme.warning, 0.16),
                                    theme.warning,
                                )
                            },
                        )),
                )
                .child(
                    text(entry.title.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                );

            let mut actions = view().w_full().flex_row().flex_wrap().gap(px(6.0));
            for opt in &payload.approval_options {
                let tid = ticket_id.clone();
                let oid = opt.id.clone();
                let b_opt = bridge.clone();
                let is_allow = opt.kind.is_allow();
                let label = opt.label.clone().unwrap_or_else(|| {
                    if is_allow {
                        locale.tr("Allow once", "允许本次", "允許本次").to_string()
                    } else {
                        locale.tr("Deny", "拒绝", "拒絕").to_string()
                    }
                });
                actions = actions.child(pill_button(
                    label,
                    Some(if is_allow {
                        icons::check()
                    } else {
                        icons::x_mark()
                    }),
                    if is_allow {
                        theme.primary
                    } else {
                        theme.surface_elevated
                    },
                    if is_allow {
                        theme.primary
                    } else {
                        theme.border
                    },
                    if is_allow {
                        theme.primary_fg
                    } else {
                        theme.fg_secondary
                    },
                    None,
                    move || {
                        b_opt.send(BotSpaceCommand::ResolveCloudAssistantApproval(
                            CloudAssistantResolveApprovalRequest {
                                ticket_id: tid.clone(),
                                option_id: oid.clone(),
                            },
                        ));
                    },
                ));
            }
            card = card.child(actions);
        }
        CloudAssistantNeedsYouKind::ExternalAppRequired => {
            let ticket_id = payload.ticket_id.clone().unwrap_or_default();
            card = card
                .child(
                    text(locale.tr_fmt(
                        "Complete in {service}",
                        "需前往 {service} 处理",
                        "需前往 {service} 處理",
                        &[("service", payload.connector_display_name.clone())],
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(entry.title.clone())
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary),
                );
            let mut actions = view().w_full().flex_row().flex_wrap().gap(px(6.0));
            if let Some(ref url) = payload.external_url {
                let url_owned = url.clone();
                let b_open = bridge.clone();
                actions = actions.child(pill_button(
                    locale.tr_fmt(
                        "Open in {service}",
                        "去 {service} 处理",
                        "前往 {service} 處理",
                        &[("service", payload.connector_display_name.clone())],
                    ),
                    Some(icons::external_link()),
                    theme.primary,
                    theme.primary,
                    theme.primary_fg,
                    None,
                    move || b_open.send(BotSpaceCommand::OpenExternalUrl(url_owned.clone())),
                ));
            }
            let b_dismiss = bridge.clone();
            actions = actions.child(pill_button(
                locale.tr("Dismiss", "忽略", "忽略"),
                None,
                theme.surface_elevated,
                theme.border,
                theme.fg_muted,
                None,
                move || {
                    b_dismiss.send(BotSpaceCommand::ResolveCloudAssistantApproval(
                        CloudAssistantResolveApprovalRequest {
                            ticket_id: ticket_id.clone(),
                            option_id: "dismiss".to_string(),
                        },
                    ));
                },
            ));
            card = card.child(actions);
        }
    }

    card
}

/// Renders an inline collapsible Cloud Assistant Handoff Card in a local Bot timeline.
pub fn render_cloud_handoff_timeline_card(
    card: &CloudAssistantHandoffCardPayload,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let expanded = signal(false);
    let (phase_label, phase_color) = match card.phase {
        CloudAssistantHandoffPhase::AwaitingConsent => (
            locale.tr("Awaiting confirmation", "等待确认发送", "等待確認發送"),
            theme.warning,
        ),
        CloudAssistantHandoffPhase::Dispatching | CloudAssistantHandoffPhase::Running => (
            locale.tr("Running in cloud", "云端执行中", "雲端執行中"),
            theme.primary,
        ),
        CloudAssistantHandoffPhase::AwaitingApproval => (
            locale.tr("Needs approval", "等待外部确认", "等待外部確認"),
            theme.warning,
        ),
        CloudAssistantHandoffPhase::Completed => {
            (locale.tr("Completed", "已完成", "已完成"), theme.success)
        }
        CloudAssistantHandoffPhase::Declined => {
            (locale.tr("Declined", "已拒绝", "已拒絕"), theme.fg_muted)
        }
        CloudAssistantHandoffPhase::Canceled => {
            (locale.tr("Canceled", "已取消", "已取消"), theme.fg_muted)
        }
        CloudAssistantHandoffPhase::Expired => {
            (locale.tr("Expired", "已超时", "已逾時"), theme.danger)
        }
        CloudAssistantHandoffPhase::Failed => (locale.tr("Failed", "失败", "失敗"), theme.danger),
    };

    let target_bot_id = card.target_bot_id.clone();
    let b_open = bridge.clone();
    let handoff_id_cancel = card.handoff_id.clone();
    let b_cancel = bridge.clone();
    let is_active = !card.phase.is_terminal();

    let header = button()
        .on_press(move || expanded.set(!expanded.get_untracked()))
        .w_full()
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
                    svg(icons::cloud())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(phase_color),
                )
                .child(
                    text(format!("{} · {}", card.target_bot_name, card.title))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(badge_pill(
                    phase_label,
                    with_alpha(phase_color, 0.14),
                    phase_color,
                ))
                .child(
                    svg(if expanded.get() {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );

    let prompt_copy = card.outbound_prompt.clone();
    let result_copy = card.result_summary.clone();
    let failure_copy = card.failure_message.clone();
    let target_name = card.target_bot_name.clone();

    view()
        .w_full()
        .p(px(11.0))
        .rounded(px(11.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .gap(px(8.0))
        .child(header)
        .child(when(
            move || expanded.get(),
            move || {
                let mut detail = view()
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .gap(px(7.0))
                    .child(
                        text(prompt_copy.clone())
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                    );
                if let Some(ref res) = result_copy {
                    detail = detail.child(
                        view()
                            .w_full()
                            .p(px(8.0))
                            .rounded(px(8.0))
                            .bg(theme.surface_elevated)
                            .child(text(res.clone()).text_size(px(12.0)).text_color(theme.fg)),
                    );
                }
                if let Some(ref err) = failure_copy {
                    detail = detail.child(
                        text(err.clone())
                            .text_size(px(11.5))
                            .text_color(theme.danger),
                    );
                }
                let mut actions = view().w_full().flex_row().flex_wrap().gap(px(6.0));
                let tid = target_bot_id.clone();
                let bo = b_open.clone();
                actions = actions.child(pill_button(
                    locale.tr_fmt(
                        "Open {name}",
                        "打开 {name}",
                        "開啟 {name}",
                        &[("name", target_name.clone())],
                    ),
                    Some(icons::message_circle()),
                    theme.surface_elevated,
                    theme.border,
                    theme.primary,
                    None,
                    move || bo.send(BotSpaceCommand::SelectBot(tid.clone())),
                ));
                if is_active {
                    let hid = handoff_id_cancel.clone();
                    let bc = b_cancel.clone();
                    actions = actions.child(pill_button(
                        locale.tr("Cancel handoff", "取消委派", "取消委派"),
                        Some(icons::x_mark()),
                        theme.surface_elevated,
                        theme.border,
                        theme.fg_muted,
                        None,
                        move || {
                            bc.send(BotSpaceCommand::CancelCloudAssistantHandoff {
                                handoff_id: hid.clone(),
                            });
                        },
                    ));
                }
                detail.child(actions)
            },
        ))
}

/// Renders the Cloud Assistant `Activity` work tab inside the unified Bot
/// Inspector shell (using the same warm `card_box` primitives as local Bots).
pub(crate) fn render_cloud_bot_activity_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let account = account_for_bot(snap, &status.bot.id);
    let active_session_id = snap.active_session_id_for(&status.bot.id);
    let now_ms = unix_timestamp_ms();

    let mut sections: Vec<AnyElement> = Vec::new();

    if let Some(acc) = account
        && acc.connection_state == CloudAssistantConnectionState::DisabledByAdvisory
    {
        let detail = acc.state_detail.clone().unwrap_or_else(|| {
            locale
                .tr(
                    "This connector plugin was disabled due to a security advisory. Polling and messaging are suspended until you update it.",
                    "此连接器插件因安全通告已被停用，已暂停同步与发送消息，请检查插件更新或断开账号。",
                    "此連接器外掛因安全通告已被停用，已暫停同步與傳送訊息，請檢查外掛更新或中斷帳號。",
                )
                .to_string()
        });
        let plugin_id_opt = acc.plugin_id.clone();
        let b_upd = bridge.clone();
        let acc_disc = acc.account_id.clone();
        let b_disc = bridge.clone();
        sections.push(
            view()
                .w_full()
                .p(px(13.0))
                .rounded(px(14.0))
                .bg(with_alpha(theme.danger, 0.10))
                .border_1()
                .border_color(with_alpha(theme.danger, 0.30))
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "Disabled by security advisory",
                        "已因安全通告停用",
                        "已因安全通告停用",
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.danger),
                )
                .child(text(detail).text_size(px(11.5)).text_color(theme.fg))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr("Check plugin update", "检查插件更新", "檢查外掛更新"),
                            Some(icons::refresh_cw()),
                            theme.danger,
                            theme.danger,
                            theme.primary_fg,
                            None,
                            move || {
                                b_upd.send(BotSpaceCommand::OpenPluginsConnectors {
                                    plugin_id: plugin_id_opt.clone(),
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Disconnect account", "断开账号", "中斷帳號"),
                            None,
                            theme.surface_elevated,
                            theme.border,
                            theme.fg,
                            None,
                            move || {
                                b_disc.send(BotSpaceCommand::DisconnectCloudAssistant {
                                    account_id: acc_disc.clone(),
                                });
                            },
                        )),
                )
                .into_element(),
        );
    }

    // Pending Needs You cards for this Cloud Assistant
    let cloud_needs: Vec<&BotNeedsYouEntry> = status
        .needs_you
        .iter()
        .filter(|e| e.cloud_action.is_some())
        .collect();
    if !cloud_needs.is_empty() {
        let mut ny_card = card_box(theme).child(card_section_static_header(
            locale.tr("Needs you", "待你确认", "待你確認"),
            Some(cloud_needs.len().to_string()),
            None,
            theme,
        ));
        for entry in cloud_needs {
            if let Some(ref payload) = entry.cloud_action {
                ny_card = ny_card.child(render_cloud_needs_you_card(
                    entry,
                    payload,
                    locale,
                    theme,
                    bridge.clone(),
                ));
            }
        }
        sections.push(ny_card.into_element());
    } else if account.is_some_and(|a| a.connection_state == CloudAssistantConnectionState::Ready) {
        sections.push(
            card_box(theme)
                .gap(px(5.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::list_checks())
                                .size(px(14.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr(
                                "All clear",
                                "当前暂无待处理事项",
                                "目前暫無待處理事項",
                            ))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        ),
                )
                .child(
                    text(locale.tr(
                        "External approval requests and cloud handoff updates will appear here.",
                        "来自云端助手的外部操作确认与委派动态会实时显示在这里。",
                        "來自雲端助手的外部操作確認與委派動態會即時顯示在這裡。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        );
    }

    if let Some(acc) = account {
        // Remote conversations list (when supported by connector)
        if acc.capabilities.list_conversations {
            let convs = active_cloud_conversations_for_bot(snap, &status.bot.id, &acc.account_id);
            if !convs.is_empty() {
                let acc_ref = acc.account_id.clone();
                let b_ref = bridge.clone();
                let refresh_btn = icon_btn(
                    icons::refresh_cw(),
                    22.0,
                    11.5,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        b_ref.send(BotSpaceCommand::RefreshCloudAssistantConversations {
                            account_id: acc_ref.clone(),
                        });
                    },
                )
                .into_element();
                let mut conv_card = card_box(theme).child(card_section_static_header(
                    locale.tr("Conversations", "云端对话", "雲端對話"),
                    Some(convs.len().to_string()),
                    Some(refresh_btn),
                    theme,
                ));
                let mut list = view().w_full().gap(px(4.0));
                for conv in &convs {
                    let is_active = active_session_id.is_some()
                        && conv.session_id.as_ref() == active_session_id.as_ref();
                    let label = if conv.title.trim().is_empty() {
                        conv.remote_conversation_id.clone()
                    } else {
                        conv.title.clone()
                    };
                    let ts = conv
                        .updated_at_ms
                        .map(|ms| format_short_relative_time(ms, now_ms, locale));
                    let req = CloudAssistantOpenConversationRequest {
                        account_id: acc.account_id.clone(),
                        remote_conversation_id: Some(conv.remote_conversation_id.clone()),
                        session_id: conv.session_id.clone(),
                        title: Some(label.clone()),
                        preserve_archived: false,
                    };
                    let b_open = bridge.clone();
                    let mut row = button()
                        .on_press(move || {
                            b_open
                                .send(BotSpaceCommand::OpenCloudAssistantConversation(req.clone()));
                        })
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.5))
                        .rounded(px(9.0))
                        .bg(if is_active {
                            with_alpha(theme.primary, 0.12)
                        } else {
                            theme.surface_subtle
                        })
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(if is_active {
                                with_alpha(theme.primary, 0.16)
                            } else {
                                theme.surface_hover
                            })
                        })
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(icons::message_circle())
                                        .size(px(12.0))
                                        .flex_shrink_0()
                                        .text_color(if is_active {
                                            theme.primary
                                        } else {
                                            theme.fg_muted
                                        }),
                                )
                                .child(
                                    text(label)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(12.0))
                                        .font_weight(if is_active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if is_active {
                                            theme.primary
                                        } else {
                                            theme.fg
                                        })
                                        .truncate(),
                                ),
                        );
                    if let Some(rel) = ts {
                        row = row.child(
                            text(rel)
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted),
                        );
                    }
                    list = list.child(row);
                }
                conv_card = conv_card.child(list);
                sections.push(conv_card.into_element());
            }
        }

        // Connection & Sync summary card
        let last_sync_text = acc
            .last_synced_at_ms
            .map(|ts| format_short_relative_time(ts, now_ms, locale))
            .unwrap_or_else(|| {
                locale
                    .tr("Not yet synced", "尚未同步", "尚未同步")
                    .to_string()
            });
        let receive_proactive = acc.receive_proactive;
        let acc_proactive = acc.account_id.clone();
        let b_proactive = bridge;

        let mut conn_card = card_box(theme)
            .child(card_section_static_header(
                locale.tr("Connection", "连接状态", "連線狀態"),
                None,
                None,
                theme,
            ))
            .child(info_row(
                locale.tr("Service", "服务", "服務"),
                acc.connector_display_name.clone(),
                theme,
            ));

        if let Some(email) = acc
            .account_email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            conn_card = conn_card.child(info_row(
                locale.tr("Account", "账号", "帳號"),
                email.to_string(),
                theme,
            ));
        }

        conn_card = conn_card.child(info_row(
            locale.tr("Last synced", "上次同步", "上次同步"),
            last_sync_text,
            theme,
        ));

        if let Some(ref pid) = acc.plugin_id {
            let plugin_val = match acc.plugin_version.as_deref() {
                Some(ver) => format!("{pid} · v{ver}"),
                None => pid.clone(),
            };
            conn_card = conn_card.child(info_row(
                locale.tr("Plugin", "插件", "外掛"),
                plugin_val,
                theme,
            ));
        }

        conn_card = conn_card.child(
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
                    text(locale.tr(
                        "Receive proactive updates",
                        "接收主动消息提醒",
                        "接收主動訊息提醒",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg),
                )
                .child(toggle_switch(
                    receive_proactive,
                    theme.primary,
                    theme,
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
                )),
        );
        sections.push(conn_card.into_element());
    }

    let mut col = view().w_full().p(px(14.0)).gap(px(12.0));
    for sec in sections {
        col = col.child(sec);
    }
    col
}

#[derive(Clone)]
struct DelegationGrantRow {
    bot_id: BotId,
    bot_name: String,
    avatar: BotAvatar,
    auto_approve_handoff: bool,
    allow_in_routines: bool,
    max_routine_runs_day: u32,
    used_today: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DelegationGrantScope {
    AutoApproveHandoff,
    AllowInRoutines,
}

impl DelegationGrantRow {
    fn is_enabled(&self, scope: DelegationGrantScope) -> bool {
        match scope {
            DelegationGrantScope::AutoApproveHandoff => self.auto_approve_handoff,
            DelegationGrantScope::AllowInRoutines => self.allow_in_routines,
        }
    }
}

fn build_single_grant_toggle_request(
    row: &DelegationGrantRow,
    target_account_id: &CloudAssistantAccountId,
    scope: DelegationGrantScope,
) -> CloudAssistantHandoffGrantRequest {
    match scope {
        DelegationGrantScope::AutoApproveHandoff => CloudAssistantHandoffGrantRequest {
            source_bot_id: row.bot_id.clone(),
            target_account_id: target_account_id.clone(),
            auto_approve_handoff: !row.auto_approve_handoff,
            allow_in_routines: row.allow_in_routines,
            max_routine_runs_day: row.max_routine_runs_day,
        },
        DelegationGrantScope::AllowInRoutines => CloudAssistantHandoffGrantRequest {
            source_bot_id: row.bot_id.clone(),
            target_account_id: target_account_id.clone(),
            auto_approve_handoff: row.auto_approve_handoff,
            allow_in_routines: !row.allow_in_routines,
            max_routine_runs_day: row.max_routine_runs_day,
        },
    }
}

fn build_bulk_grant_toggle_requests(
    rows: &[DelegationGrantRow],
    target_account_id: &CloudAssistantAccountId,
    scope: DelegationGrantScope,
    enable: bool,
) -> Vec<CloudAssistantHandoffGrantRequest> {
    rows.iter()
        .filter(|row| row.is_enabled(scope) != enable)
        .map(|row| match scope {
            DelegationGrantScope::AutoApproveHandoff => CloudAssistantHandoffGrantRequest {
                source_bot_id: row.bot_id.clone(),
                target_account_id: target_account_id.clone(),
                auto_approve_handoff: enable,
                allow_in_routines: row.allow_in_routines,
                max_routine_runs_day: row.max_routine_runs_day,
            },
            DelegationGrantScope::AllowInRoutines => CloudAssistantHandoffGrantRequest {
                source_bot_id: row.bot_id.clone(),
                target_account_id: target_account_id.clone(),
                auto_approve_handoff: row.auto_approve_handoff,
                allow_in_routines: enable,
                max_routine_runs_day: row.max_routine_runs_day,
            },
        })
        .collect()
}

fn render_delegation_bulk_action_btn(
    label: &'static str,
    disabled: bool,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover_bg = theme.surface_hover;
    let fg = if disabled {
        theme.fg_muted
    } else {
        theme.fg_secondary
    };
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .h(px(22.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .flex_row()
        .items_center()
        .justify_center()
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_colors()
        .duration(110.0)
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg),
        );
    if !disabled {
        btn = btn.cursor_pointer().hover(move |s| s.bg(hover_bg));
    }
    btn.into_element()
}

fn render_bot_delegation_capsule(
    row: &DelegationGrantRow,
    enabled: bool,
    theme: SpaceTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = if enabled {
        theme.capsule_active_bg()
    } else {
        theme.capsule_inactive_bg()
    };
    let hover_bg = if enabled {
        theme.capsule_active_hover_bg()
    } else {
        theme.capsule_inactive_hover_bg()
    };
    let border = if enabled {
        theme.capsule_active_border()
    } else {
        theme.capsule_inactive_border()
    };
    let fg = if enabled {
        theme.capsule_active_fg()
    } else {
        theme.capsule_inactive_fg()
    };

    let mut btn = button()
        .on_press(on_toggle)
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .max_w(relative(1.0))
        .gap(px(6.0))
        .h(px(30.0))
        .pl(px(7.0))
        .pr(px(9.0))
        .rounded(px(8.0))
        .bg(base_bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .transition_colors()
        .duration(110.0)
        .hover(move |s| s.bg(hover_bg))
        .child(
            view()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .opacity(if enabled { 1.0 } else { 0.78 })
                .child(bot_avatar_circle(
                    &row.avatar,
                    BotExpressionState::Idle,
                    18.0,
                    theme.dark,
                    false,
                )),
        )
        .child(
            text(row.bot_name.clone())
                .min_w(px(0.0))
                .flex_shrink(1.0)
                .text_size(px(11.5))
                .font_weight(if enabled {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .truncate(),
        );

    if enabled {
        btn = btn.child(
            svg(icons::check())
                .size(px(11.5))
                .flex_shrink_0()
                .text_color(fg),
        );
    }

    btn.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_delegation_scope_section(
    title: &'static str,
    subtitle: &'static str,
    scope: DelegationGrantScope,
    rows: &[DelegationGrantRow],
    target_account_id: &CloudAssistantAccountId,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
) -> AnyElement {
    let total = rows.len();
    let enabled_count = rows.iter().filter(|r| r.is_enabled(scope)).count();
    let all_enabled = total > 0 && enabled_count == total;
    let any_enabled = enabled_count > 0;

    let enable_all_reqs = build_bulk_grant_toggle_requests(rows, target_account_id, scope, true);
    let disable_all_reqs = build_bulk_grant_toggle_requests(rows, target_account_id, scope, false);
    let b_enable_all = bridge.clone();
    let b_disable_all = bridge.clone();

    let header = view()
        .w_full()
        .gap(px(3.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(px(8.0))
                .gap_y(px(2.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(title)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(format!("{enabled_count}/{total}"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if any_enabled {
                                    theme.capsule_accent_text_fg()
                                } else {
                                    theme.fg_muted
                                }),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(2.0))
                        .child(render_delegation_bulk_action_btn(
                            locale.tr("Enable all", "全部启用", "全部啟用"),
                            all_enabled || total == 0,
                            theme,
                            move || {
                                for req in &enable_all_reqs {
                                    b_enable_all.send(
                                        BotSpaceCommand::UpdateCloudAssistantHandoffGrant(
                                            req.clone(),
                                        ),
                                    );
                                }
                            },
                        ))
                        .child(render_delegation_bulk_action_btn(
                            locale.tr("Disable all", "全部停用", "全部停用"),
                            !any_enabled,
                            theme,
                            move || {
                                for req in &disable_all_reqs {
                                    b_disable_all.send(
                                        BotSpaceCommand::UpdateCloudAssistantHandoffGrant(
                                            req.clone(),
                                        ),
                                    );
                                }
                            },
                        )),
                ),
        )
        .child(
            text(subtitle)
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );

    let mut tray = view()
        .w_full()
        .p(px(10.0))
        .rounded(px(11.0))
        .bg(theme.capsule_tray_bg())
        .border_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .flex_wrap()
        .gap_x(px(7.0))
        .gap_y(px(8.0));

    for row in rows {
        let enabled = row.is_enabled(scope);
        let req = build_single_grant_toggle_request(row, target_account_id, scope);
        let b_toggle = bridge.clone();
        tray = tray.child(render_bot_delegation_capsule(
            row,
            enabled,
            theme,
            move || {
                b_toggle.send(BotSpaceCommand::UpdateCloudAssistantHandoffGrant(
                    req.clone(),
                ));
            },
        ));
    }

    view()
        .w_full()
        .gap(px(6.0))
        .child(header)
        .child(tray)
        .into_element()
}

/// Renders the Cloud Assistant `Delegation` work tab inside the unified Bot
/// Inspector shell (Local Bot handoff grants, active/recent cloud handoffs, and
/// the local-isolation boundary summary).
pub(crate) fn render_cloud_bot_delegation_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let locale = snap.locale;
    let account = account_for_bot(snap, &status.bot.id);
    let mut sections: Vec<AnyElement> = Vec::new();

    if let Some(acc) = account {
        let since_24h_ms = unix_timestamp_ms().saturating_sub(24 * 60 * 60 * 1000);
        let rows: Vec<DelegationGrantRow> = snap
            .statuses
            .iter()
            .filter(|s| {
                s.bot.backing_kind != vibex_core::BotBackingKind::CloudAssistant
                    && s.bot.archived_at_ms.is_none()
            })
            .map(|local_st| {
                let existing_grant = snap.cloud_assistant_grants.iter().find(|g| {
                    g.source_bot_id == local_st.bot.id && g.target_account_id == acc.account_id
                });
                let used_today = snap
                    .cloud_assistant_handoffs
                    .iter()
                    .filter(|h| {
                        h.source_bot_id.as_ref() == Some(&local_st.bot.id)
                            && h.target_account_id == acc.account_id
                            && h.source_origin
                                == vibex_core::CloudAssistantHandoffOrigin::RoutineRun
                            && h.created_at_ms >= since_24h_ms
                            && h.phase != CloudAssistantHandoffPhase::Declined
                    })
                    .count();
                DelegationGrantRow {
                    bot_id: local_st.bot.id.clone(),
                    bot_name: local_st.bot.name.clone(),
                    avatar: local_st.bot.avatar.clone(),
                    auto_approve_handoff: existing_grant.is_some_and(|g| g.auto_approve_handoff),
                    allow_in_routines: existing_grant.is_some_and(|g| g.allow_in_routines),
                    max_routine_runs_day: existing_grant
                        .map(|g| g.max_routine_runs_day.clamp(1, 20))
                        .unwrap_or(5),
                    used_today,
                }
            })
            .collect();

        let mut grants_card = card_box(theme).child(card_section_static_header(
            locale.tr(
                "Local Bot delegation grants",
                "本地 Bot 委派授权",
                "本地 Bot 委派授權",
            ),
            (!rows.is_empty()).then(|| rows.len().to_string()),
            None,
            theme,
        ));
        if rows.is_empty() {
            grants_card = grants_card.child(
                text(locale.tr(
                    "Create a local Bot first to authorize handoffs or scheduled routine delegations.",
                    "创建本地 Bot 后即可在此管理委派与定时任务授权。",
                    "建立本機 Bot 後即可在此管理委派與排程任務授權。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            );
        } else {
            grants_card = grants_card
                .child(render_delegation_scope_section(
                    locale.tr(
                        "Skip handoff confirmation",
                        "免确认发送非敏感委派",
                        "免確認傳送非敏感委派",
                    ),
                    locale.tr(
                        "Choose which local Bots can delegate non-sensitive tasks without prompting.",
                        "选择哪些本地 Bot 可免确认直接委派非敏感任务。",
                        "選擇哪些本機 Bot 可免確認直接委派非敏感任務。",
                    ),
                    DelegationGrantScope::AutoApproveHandoff,
                    &rows,
                    &acc.account_id,
                    locale,
                    theme,
                    &bridge,
                ))
                .child(
                    view()
                        .w_full()
                        .py(px(2.0))
                        .child(view().w_full().h(px(1.0)).bg(theme.border_subtle)),
                )
                .child(render_delegation_scope_section(
                    locale.tr(
                        "Allow in scheduled routines",
                        "允许定时任务委派",
                        "允許定時任務委派",
                    ),
                    locale.tr(
                        "Choose which local Bots may delegate during scheduled routines.",
                        "选择哪些本地 Bot 可在定时任务中自动委派。",
                        "選擇哪些本機 Bot 可在定時任務中自動委派。",
                    ),
                    DelegationGrantScope::AllowInRoutines,
                    &rows,
                    &acc.account_id,
                    locale,
                    theme,
                    &bridge,
                ));

            let routine_rows: Vec<&DelegationGrantRow> =
                rows.iter().filter(|r| r.allow_in_routines).collect();
            if !routine_rows.is_empty() {
                let mut quota_list = view()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(11.0))
                    .bg(theme.capsule_tray_bg())
                    .border_1()
                    .border_color(theme.border_subtle)
                    .gap(px(7.0))
                    .child(
                        text(locale.tr(
                            "Routine daily caps",
                            "定时任务每日配额",
                            "定時任務每日配額",
                        ))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                    );

                for row in routine_rows {
                    let src_dec = row.bot_id.clone();
                    let tgt_dec = acc.account_id.clone();
                    let b_dec = bridge.clone();
                    let src_inc = row.bot_id.clone();
                    let tgt_inc = acc.account_id.clone();
                    let b_inc = bridge.clone();
                    let auto = row.auto_approve_handoff;
                    let allow_routines = row.allow_in_routines;
                    let max_runs = row.max_routine_runs_day;

                    quota_list = quota_list.child(
                        view()
                            .w_full()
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
                                    .gap(px(6.0))
                                    .child(bot_avatar_circle(
                                        &row.avatar,
                                        BotExpressionState::Idle,
                                        16.0,
                                        theme.dark,
                                        false,
                                    ))
                                    .child(
                                        text(row.bot_name.clone())
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        text(locale.tr_fmt(
                                            "{used} / {cap} today",
                                            "今日 {used}/{cap}",
                                            "今日 {used}/{cap}",
                                            &[
                                                ("used", row.used_today.to_string()),
                                                ("cap", max_runs.to_string()),
                                            ],
                                        ))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .flex_shrink_0(),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap(px(4.0))
                                    .child(pill_button(
                                        "-",
                                        None,
                                        theme.surface_card,
                                        theme.border,
                                        theme.fg,
                                        None,
                                        move || {
                                            let next = max_runs.saturating_sub(1).max(1);
                                            if next != max_runs {
                                                b_dec.send(
                                                    BotSpaceCommand::UpdateCloudAssistantHandoffGrant(
                                                        CloudAssistantHandoffGrantRequest {
                                                            source_bot_id: src_dec.clone(),
                                                            target_account_id: tgt_dec.clone(),
                                                            auto_approve_handoff: auto,
                                                            allow_in_routines: allow_routines,
                                                            max_routine_runs_day: next,
                                                        },
                                                    ),
                                                );
                                            }
                                        },
                                    ))
                                    .child(pill_button(
                                        "+",
                                        None,
                                        theme.surface_card,
                                        theme.border,
                                        theme.fg,
                                        None,
                                        move || {
                                            let next = max_runs.saturating_add(1).min(20);
                                            if next != max_runs {
                                                b_inc.send(
                                                    BotSpaceCommand::UpdateCloudAssistantHandoffGrant(
                                                        CloudAssistantHandoffGrantRequest {
                                                            source_bot_id: src_inc.clone(),
                                                            target_account_id: tgt_inc.clone(),
                                                            auto_approve_handoff: auto,
                                                            allow_in_routines: allow_routines,
                                                            max_routine_runs_day: next,
                                                        },
                                                    ),
                                                );
                                            }
                                        },
                                    )),
                            ),
                    );
                }

                grants_card = grants_card.child(quota_list);
            }
        }
        sections.push(grants_card.into_element());

        // Recent delegated handoffs targeting this Cloud Assistant
        let mut recent_handoffs: Vec<&vibex_core::CloudAssistantHandoffRecord> = snap
            .cloud_assistant_handoffs
            .iter()
            .filter(|h| h.target_account_id == acc.account_id)
            .collect();
        recent_handoffs.sort_by_key(|h| std::cmp::Reverse(h.updated_at_ms));
        if !recent_handoffs.is_empty() {
            let mut h_card = card_box(theme).child(card_section_static_header(
                locale.tr("Recent handoffs", "最近委派", "最近委派"),
                Some(recent_handoffs.len().to_string()),
                None,
                theme,
            ));
            for h in recent_handoffs.into_iter().take(6) {
                let (phase_label, phase_color) = match h.phase {
                    CloudAssistantHandoffPhase::AwaitingConsent => (
                        locale.tr("Awaiting confirmation", "等待确认", "等待確認"),
                        theme.warning,
                    ),
                    CloudAssistantHandoffPhase::Dispatching
                    | CloudAssistantHandoffPhase::Running => {
                        (locale.tr("Running", "执行中", "執行中"), theme.primary)
                    }
                    CloudAssistantHandoffPhase::AwaitingApproval => (
                        locale.tr("Needs approval", "待确认", "待確認"),
                        theme.warning,
                    ),
                    CloudAssistantHandoffPhase::Completed => {
                        (locale.tr("Completed", "已完成", "已完成"), theme.success)
                    }
                    CloudAssistantHandoffPhase::Declined => {
                        (locale.tr("Declined", "已拒绝", "已拒絕"), theme.fg_muted)
                    }
                    CloudAssistantHandoffPhase::Canceled => {
                        (locale.tr("Canceled", "已取消", "已取消"), theme.fg_muted)
                    }
                    CloudAssistantHandoffPhase::Expired => {
                        (locale.tr("Expired", "已超时", "已逾時"), theme.danger)
                    }
                    CloudAssistantHandoffPhase::Failed => {
                        (locale.tr("Failed", "失败", "失敗"), theme.danger)
                    }
                };
                let mut item = view()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(9.0))
                    .bg(theme.surface_subtle)
                    .gap(px(5.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                text(h.title.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(badge_pill(
                                phase_label,
                                with_alpha(phase_color, 0.14),
                                phase_color,
                            )),
                    );
                if !h.phase.is_terminal() {
                    let hid = h.handoff_id.clone();
                    let b_cancel = bridge.clone();
                    item = item.child(view().w_full().flex_row().justify_end().child(pill_button(
                        locale.tr("Cancel", "取消", "取消"),
                        Some(icons::x_mark()),
                        theme.surface_card,
                        theme.border,
                        theme.fg_muted,
                        None,
                        move || {
                            b_cancel.send(BotSpaceCommand::CancelCloudAssistantHandoff {
                                handoff_id: hid.clone(),
                            });
                        },
                    )));
                }
                h_card = h_card.child(item);
            }
            sections.push(h_card.into_element());
        }
    }

    // Calm local-isolation boundary card
    sections.push(
        card_box(theme)
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        svg(icons::shield_alert())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme.primary),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(3.0))
                            .child(
                                text(locale.tr(
                                    "Local isolation boundary",
                                    "本地安全隔离",
                                    "本機安全隔離",
                                ))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                            )
                            .child(
                                text(locale.tr(
                                    "Only messages you send or explicitly approve for handoff reach this Cloud Assistant. Local projects, Git repos, terminal, and model credentials remain strictly on your device.",
                                    "仅你主动发送或确认委派的消息会发往云端助手；本地项目目录、Git 仓库、终端与模型密钥绝不会暴露给外部服务。",
                                    "僅你主動發送或確認委派的訊息會傳往雲端助手；本機專案目錄、Git 倉庫、終端與模型金鑰絕不會暴露給外部服務。",
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                            ),
                    ),
            )
            .into_element(),
    );

    let mut col = view().w_full().p(px(14.0)).gap(px(12.0));
    for sec in sections {
        col = col.child(sec);
    }
    col
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use vibex_core::{CloudAssistantCapabilities, CloudAssistantConnectorId};

    use super::*;

    fn sample_connector(
        description: &str,
        locales: &[(&str, &str)],
    ) -> CloudAssistantConnectorSummary {
        let mut description_locales = BTreeMap::new();
        for (k, v) in locales {
            description_locales.insert((*k).to_string(), (*v).to_string());
        }
        CloudAssistantConnectorSummary {
            connector_id: CloudAssistantConnectorId::parse("plugin:acme.cloud:main").unwrap(),
            display_name: "Acme".to_string(),
            description: description.to_string(),
            description_locales,
            auth_kind: CloudAssistantAuthKind::PluginGuided,
            capabilities: CloudAssistantCapabilities::default(),
            account_help_url: None,
            service_home_url: None,
            is_builtin: false,
            plugin_id: Some("acme.cloud".to_string()),
            allowed_hosts: Vec::new(),
            oauth_connected: false,
            icon_data_uri: None,
            icon_light_data_uri: None,
            icon_dark_data_uri: None,
        }
    }

    #[test]
    fn localized_connector_description_prefers_matching_plugin_locale() {
        let summary = sample_connector(
            "English fallback description",
            &[
                ("zh-CN", "简体中文插件介绍"),
                ("ja", "日本語プラグイン説明"),
            ],
        );

        assert_eq!(
            localized_connector_description(&summary, BotSpaceLocale::ZhCn),
            "简体中文插件介绍"
        );
        assert_eq!(
            localized_connector_description(&summary, BotSpaceLocale::ZhTw),
            "简体中文插件介绍"
        );
        assert_eq!(
            localized_connector_description(&summary, BotSpaceLocale::Ja),
            "日本語プラグイン説明"
        );
        assert_eq!(
            localized_connector_description(&summary, BotSpaceLocale::En),
            "English fallback description"
        );
    }

    #[test]
    fn decode_monochrome_svg_data_uri_distinguishes_themed_and_raster_logos() {
        let themed = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjxjaXJjbGUgZmlsbD0iY3VycmVudENvbG9yIi8+PC9zdmc+";
        let colored = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjxjaXJjbGUgZmlsbD0iIzAwMDBmZiIvPjwvc3ZnPg==";

        assert!(decode_monochrome_svg_data_uri(themed).is_some_and(|m| m.contains("currentColor")));
        assert!(decode_monochrome_svg_data_uri(colored).is_none());
        assert!(decode_monochrome_svg_data_uri("data:image/png;base64,AAAA").is_none());
    }

    #[test]
    fn avatar_color_wire_value_preserves_presets_and_custom_hex() {
        assert_eq!(avatar_color_wire_value(BotAvatarColor::Teal), "teal");
        assert_eq!(
            avatar_color_wire_value(BotAvatarColor::Monochrome),
            "monochrome"
        );
        assert_eq!(
            avatar_color_wire_value(BotAvatarColor::Custom {
                r: 0x12,
                g: 0xAB,
                b: 0xEF,
            }),
            "#12ABEF"
        );
    }

    #[test]
    fn delegation_capsule_grant_builders_preserve_orthogonal_flags_and_filter_bulk_noop() {
        let acct = CloudAssistantAccountId::parse("ca_acc_test").unwrap();
        let rows = vec![
            DelegationGrantRow {
                bot_id: BotId::parse("bot_alpha").unwrap(),
                bot_name: "团子".to_string(),
                avatar: BotAvatar::default(),
                auto_approve_handoff: true,
                allow_in_routines: false,
                max_routine_runs_day: 7,
                used_today: 0,
            },
            DelegationGrantRow {
                bot_id: BotId::parse("bot_beta").unwrap(),
                bot_name: "星宝".to_string(),
                avatar: BotAvatar::default(),
                auto_approve_handoff: false,
                allow_in_routines: true,
                max_routine_runs_day: 9,
                used_today: 2,
            },
        ];

        // Single toggle flips only the target scope and preserves the other flag & daily cap.
        let toggle_alpha = build_single_grant_toggle_request(
            &rows[0],
            &acct,
            DelegationGrantScope::AutoApproveHandoff,
        );
        assert!(!toggle_alpha.auto_approve_handoff);
        assert!(!toggle_alpha.allow_in_routines);
        assert_eq!(toggle_alpha.max_routine_runs_day, 7);

        let toggle_beta = build_single_grant_toggle_request(
            &rows[1],
            &acct,
            DelegationGrantScope::AllowInRoutines,
        );
        assert!(!toggle_beta.auto_approve_handoff);
        assert!(!toggle_beta.allow_in_routines);
        assert_eq!(toggle_beta.max_routine_runs_day, 9);

        // Bulk enable all for AutoApproveHandoff emits only for `bot_beta`, preserving routines=true & cap=9.
        let enable_all_auto = build_bulk_grant_toggle_requests(
            &rows,
            &acct,
            DelegationGrantScope::AutoApproveHandoff,
            true,
        );
        assert_eq!(enable_all_auto.len(), 1);
        assert_eq!(enable_all_auto[0].source_bot_id.as_str(), "bot_beta");
        assert!(enable_all_auto[0].auto_approve_handoff);
        assert!(enable_all_auto[0].allow_in_routines);
        assert_eq!(enable_all_auto[0].max_routine_runs_day, 9);

        // Bulk disable all for AllowInRoutines emits only for `bot_beta`, preserving auto=false & cap=9.
        let disable_all_routines = build_bulk_grant_toggle_requests(
            &rows,
            &acct,
            DelegationGrantScope::AllowInRoutines,
            false,
        );
        assert_eq!(disable_all_routines.len(), 1);
        assert_eq!(disable_all_routines[0].source_bot_id.as_str(), "bot_beta");
        assert!(!disable_all_routines[0].auto_approve_handoff);
        assert!(!disable_all_routines[0].allow_in_routines);
        assert_eq!(disable_all_routines[0].max_routine_runs_day, 9);
    }

    #[test]
    fn delegation_tab_mounts_bot_3d_canvas_avatars_inside_capsules() {
        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotBackingKind, BotExecutionPolicy,
            BotLookAroundConfig, BotMemoryConfig, BotPeerLinkPreset, BotRecord, BotReplyStyle,
            CloudAssistantHandoffGrant, SessionToolSettings, WorkspaceId,
        };

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _: Option<Points>) -> Size<Points> {
                Size {
                    width: Points(chars as f32 * 8.0),
                    height: Points(16.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        fn make_bot(
            id: &str,
            name: &str,
            backing: BotBackingKind,
            cloud_account_id: Option<CloudAssistantAccountId>,
        ) -> BotStatusSnapshot {
            let bot_id = BotId::parse(id).unwrap();
            BotStatusSnapshot {
                bot: BotRecord {
                    id: bot_id,
                    slug: id.to_string(),
                    name: name.to_string(),
                    description: String::new(),
                    backing_kind: backing,
                    cloud_assistant_account_id: cloud_account_id,
                    template_id: None,
                    avatar: BotAvatar::default(),
                    reply_style: BotReplyStyle::default(),
                    soul: String::new(),
                    soul_sha256: String::new(),
                    paused: false,
                    first_look_completed: true,
                    default_runtime: None,
                    autonomy_preset: BotAutonomyPreset::default(),
                    safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                    tools: SessionToolSettings::default(),
                    execution_policy: BotExecutionPolicy::default(),
                    allowed_project_ids: Vec::new(),
                    skill_project_ids: Vec::new(),
                    home_workspace_id: WorkspaceId::new(),
                    home_session_id: Some(vibex_core::VibexSessionId::new()),
                    accepted_offers: Vec::new(),
                    memory_config: BotMemoryConfig::default(),
                    look_around: BotLookAroundConfig::default(),
                    peer_link_preset: BotPeerLinkPreset::default(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    archived_at_ms: None,
                },
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                managed_sessions: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: String::new(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
            }
        }

        #[component]
        fn DelegationTabRoot() -> impl IntoElement {
            let account_id = CloudAssistantAccountId::parse("ca_acc_muse").unwrap();
            let cloud_bot = make_bot(
                "bot_muse",
                "Muse",
                BotBackingKind::CloudAssistant,
                Some(account_id.clone()),
            );
            let local_a = make_bot("bot_dango", "团子", BotBackingKind::LocalRuntime, None);
            let local_b = make_bot("bot_star", "星宝", BotBackingKind::LocalRuntime, None);

            let snap = BotSpaceSnapshot {
                locale: BotSpaceLocale::ZhCn,
                statuses: vec![cloud_bot.clone(), local_a.clone(), local_b],
                cloud_assistant_accounts: vec![CloudAssistantAccountView {
                    account_id: account_id.clone(),
                    connector_id: CloudAssistantConnectorId::parse("plugin:acme.muse:main")
                        .unwrap(),
                    connector_display_name: "Muse".to_string(),
                    bot_id: cloud_bot.bot.id.clone(),
                    remote_account_id: "u1".to_string(),
                    display_name: Some("Muse".to_string()),
                    account_email: None,
                    accent_color: None,
                    connection_state: CloudAssistantConnectionState::Ready,
                    state_detail: None,
                    receive_proactive: true,
                    last_synced_at_ms: None,
                    capabilities: CloudAssistantCapabilities::default(),
                    service_home_url: None,
                    active_handoff_count: 0,
                    pending_approval_count: 0,
                    plugin_id: Some("acme.muse".to_string()),
                    plugin_version: Some("1.0.0".to_string()),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                }],
                cloud_assistant_grants: vec![CloudAssistantHandoffGrant {
                    source_bot_id: local_a.bot.id,
                    target_account_id: account_id,
                    auto_approve_handoff: true,
                    allow_in_routines: true,
                    max_routine_runs_day: 5,
                    granted_at_ms: 1,
                    updated_at_ms: 1,
                }],
                ..Default::default()
            };

            let theme = SpaceTheme::from_snapshot(&snap);
            let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
            super::render_cloud_bot_delegation_tab(&snap, &cloud_bot, theme, bridge).into_element()
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(380.0),
                height: Points(720.0),
            },
        );
        let root = Root::new::<DelegationTabRoot>(|| ());
        core.mount_root(&root);

        let mut canvas_count = 0usize;
        for _ in 0..6 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                if let MountItem::Create {
                    kind: ViewKind::Canvas,
                    ..
                } = item
                {
                    canvas_count += 1;
                }
            }
        }

        // 2 local Bots × 2 capsule trays + 1 routine daily-cap row = 5 synchronous 3D Bot canvases.
        assert!(
            canvas_count >= 5,
            "expected at least 5 synchronous 3D Bot avatar canvases across capsules and quota row, got {canvas_count}"
        );
    }

    #[test]
    fn active_cloud_conversations_for_bot_excludes_archived_and_does_not_cap_at_six() {
        use vibex_core::{
            AgentSessionState, BotHomeSessionSummary, CloudAssistantConversationView,
            VibexSessionId,
        };

        let bot_id = BotId::parse("bot_cloud_filter").unwrap();
        let account_id = CloudAssistantAccountId::parse("ca_acc_filter").unwrap();
        let archived_sid = VibexSessionId::parse("session_archived_3").unwrap();

        let mut topics = Vec::new();
        let mut convs = Vec::new();
        for idx in 1..=8 {
            let sid = if idx == 3 {
                archived_sid.clone()
            } else {
                VibexSessionId::parse(format!("session_active_{idx}")).unwrap()
            };
            topics.push(BotHomeSessionSummary {
                bot_id: bot_id.clone(),
                session_id: sid.clone(),
                is_home: idx == 1,
                title: format!("Thread {idx}"),
                state: if idx == 3 {
                    AgentSessionState::Archived
                } else {
                    AgentSessionState::Idle
                },
                unread_count: 0,
                pending_attention_count: 0,
                message_count: 0,
                preview: None,
                created_at_ms: idx * 1_000,
                updated_at_ms: idx * 1_000,
                archived_at_ms: (idx == 3).then_some(99_000),
                pending_context_reset_at_ms: None,
            });
            convs.push(CloudAssistantConversationView {
                account_id: account_id.clone(),
                remote_conversation_id: format!("thread_{idx}"),
                title: format!("Thread {idx}"),
                is_primary: idx == 1,
                session_id: Some(sid),
                updated_at_ms: Some(idx * 1_000),
            });
        }

        let mut snap = BotSpaceSnapshot::default();
        snap.bot_topics.insert(bot_id.clone(), topics);
        snap.cloud_assistant_conversations
            .insert(account_id.clone(), convs);

        let active = active_cloud_conversations_for_bot(&snap, &bot_id, &account_id);
        assert_eq!(
            active.len(),
            7,
            "all 7 non-archived conversations (> 6) must be preserved"
        );
        assert!(
            active
                .iter()
                .all(|c| c.remote_conversation_id != "thread_3"),
            "locally archived conversation must be excluded from active cloud views"
        );
    }
}
