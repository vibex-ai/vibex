//! Bot Link (`Bot 互联`) presentation helpers and compact 1-step
//! `Bot 互联` (`Link Bot`) pairing dialog.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{BotPeerLinkPreset, PeerCollaborationPhase, PeerNeedsYouActionKind};

use crate::{
    bridge::{
        BotLinkMethodStatus, BotLinkRemoteMethod, BotLinkRemoteMethodOption, BotSpaceBridge,
        BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    },
    controls::{badge_pill, choice_pill, icon_btn, pill_button, segmented_tabs},
    icons,
    theme::{SpaceTheme, with_alpha},
};

/// Ordered 4-preset list rendered in Bot Settings.
pub const ALL_PEER_LINK_PRESETS: [BotPeerLinkPreset; 4] = [
    BotPeerLinkPreset::Off,
    BotPeerLinkPreset::RelayOnly,
    BotPeerLinkPreset::ReviewBeforeSend,
    BotPeerLinkPreset::TrustedAuto,
];

/// Ordered 3-preset list offered as default colleague permission during pairing.
pub const PAIRING_DEFAULT_PRESETS: [BotPeerLinkPreset; 3] = [
    BotPeerLinkPreset::RelayOnly,
    BotPeerLinkPreset::ReviewBeforeSend,
    BotPeerLinkPreset::TrustedAuto,
];

/// Exact user-facing label for each `BotPeerLinkPreset` per Surface Spec §1.2.
pub fn peer_link_preset_label(preset: BotPeerLinkPreset, locale: BotSpaceLocale) -> &'static str {
    match preset {
        BotPeerLinkPreset::Off => locale.tr("Off", "不互联", "不互聯"),
        BotPeerLinkPreset::RelayOnly => locale.tr("Relay Only", "只传话", "只傳話"),
        BotPeerLinkPreset::ReviewBeforeSend => locale.tr("Review First", "先审后发", "先審後發"),
        BotPeerLinkPreset::TrustedAuto => locale.tr("Trusted Link", "信任互联", "信任互聯"),
    }
}

/// Dynamic plain-language explanation shown directly below the 4-chip preset row.
pub fn peer_link_preset_description(
    preset: BotPeerLinkPreset,
    locale: BotSpaceLocale,
) -> &'static str {
    match preset {
        BotPeerLinkPreset::Off => locale.tr(
            "Hidden from linked Bots; private to you.",
            "不参与 Bot 互联，只有我能用。",
            "不參與 Bot 互聯，只有我能用。",
        ),
        BotPeerLinkPreset::RelayOnly => locale.tr(
            "Forwards questions to you; never replies automatically.",
            "只替我收问题，必须由我本人回答。",
            "只替我收問題，必須由我本人回答。",
        ),
        BotPeerLinkPreset::ReviewBeforeSend => locale.tr(
            "Drafts replies from work context and waits for your approval to send.",
            "Bot 先查资料起草，我点确认后再发回。",
            "Bot 先查資料起草，我點確認後再發回。",
        ),
        BotPeerLinkPreset::TrustedAuto => locale.tr(
            "Replies and negotiates within work scope; asks you when uncertain or before local edits.",
            "能查到的工作信息直接回，拿不准再问我。",
            "能查到的工作資訊直接回，拿不準再問我。",
        ),
    }
}

/// Semantic tone for rendering a [`PeerCollaborationPhase`] badge without relying
/// on color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerPhaseTone {
    Neutral,
    Info,
    Warning,
    Success,
    Danger,
}

/// Localized status label and semantic tone for inline Collaboration Cards and
/// the isolated `来访记录` visit drawer.
pub fn peer_collaboration_phase_badge(
    phase: PeerCollaborationPhase,
    round_index: u8,
    max_rounds: u8,
    peer_label: &str,
    locale: BotSpaceLocale,
) -> (String, PeerPhaseTone) {
    match phase {
        PeerCollaborationPhase::Dispatching => (
            locale.tr("Sending", "发送中", "傳送中").to_string(),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Running => (
            locale
                .tr("Checking", "对方 Bot 查询中", "對方 Bot 查詢中")
                .to_string(),
            PeerPhaseTone::Info,
        ),
        PeerCollaborationPhase::Negotiating => {
            let r = round_index.max(1);
            let m = max_rounds.max(r);
            (
                locale.tr_fmt(
                    "Negotiating {round}/{max}",
                    "正在多轮对齐 (第 {round}/{max} 轮)",
                    "正在多輪對齊 (第 {round}/{max} 輪)",
                    &[("round", r.to_string()), ("max", m.to_string())],
                ),
                PeerPhaseTone::Info,
            )
        }
        PeerCollaborationPhase::AwaitingOwnerReply => (
            locale.tr_fmt(
                "Waiting on {peer}",
                "等待 {peer} 回复",
                "等待 {peer} 回覆",
                &[("peer", peer_label.to_string())],
            ),
            PeerPhaseTone::Warning,
        ),
        PeerCollaborationPhase::DraftReady => (
            locale
                .tr("Draft awaiting review", "待审发草稿", "待審發草稿")
                .to_string(),
            PeerPhaseTone::Warning,
        ),
        PeerCollaborationPhase::AwaitingConsensusApproval => (
            locale
                .tr("Review consensus", "待双方确认共识", "待雙方確認共識")
                .to_string(),
            PeerPhaseTone::Warning,
        ),
        PeerCollaborationPhase::ClaimedQueued => (
            locale.tr_fmt(
                "Claimed by {peer} · queued",
                "{peer} 已接下 · 待处理",
                "{peer} 已接下 · 待處理",
                &[("peer", peer_label.to_string())],
            ),
            PeerPhaseTone::Info,
        ),
        PeerCollaborationPhase::ClaimedWorking => (
            locale.tr_fmt(
                "Claimed by {peer} · working",
                "{peer} 已接下 · 处理中",
                "{peer} 已接下 · 處理中",
                &[("peer", peer_label.to_string())],
            ),
            PeerPhaseTone::Info,
        ),
        PeerCollaborationPhase::Completed => (
            locale
                .tr("Completed", "协作已完成", "協作已完成")
                .to_string(),
            PeerPhaseTone::Success,
        ),
        PeerCollaborationPhase::Declined => (
            locale
                .tr("Declined", "对方已婉拒", "對方已婉拒")
                .to_string(),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Canceled => (
            locale.tr("Canceled", "已取消", "已取消").to_string(),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Expired => (
            locale.tr("Expired", "已超时过期", "已逾時過期").to_string(),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Failed => (
            locale.tr("Failed", "协作失败", "協作失敗").to_string(),
            PeerPhaseTone::Danger,
        ),
    }
}

/// Short localized label describing an inbound peer visit's current state in `来访记录`.
pub fn inbound_visit_status_label(
    phase: PeerCollaborationPhase,
    locale: BotSpaceLocale,
) -> (&'static str, PeerPhaseTone) {
    match phase {
        PeerCollaborationPhase::Completed => (
            locale.tr("Replied", "已回复", "已回覆"),
            PeerPhaseTone::Success,
        ),
        PeerCollaborationPhase::DraftReady => (
            locale.tr("Draft review", "待审发", "待審發"),
            PeerPhaseTone::Warning,
        ),
        PeerCollaborationPhase::AwaitingOwnerReply => (
            locale.tr("Waiting on you", "等待你回复", "等待你回覆"),
            PeerPhaseTone::Warning,
        ),
        PeerCollaborationPhase::AwaitingConsensusApproval => (
            locale.tr("Consensus", "待确认共识", "待確認共識"),
            PeerPhaseTone::Warning,
        ),
        PeerCollaborationPhase::ClaimedQueued | PeerCollaborationPhase::ClaimedWorking => (
            locale.tr("Claimed", "已转交处理", "已轉交處理"),
            PeerPhaseTone::Info,
        ),
        PeerCollaborationPhase::Declined => (
            locale.tr("Declined", "已婉拒", "已婉拒"),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Canceled => (
            locale.tr("Canceled", "已取消", "已取消"),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Expired => (
            locale.tr("Expired", "已过期", "已過期"),
            PeerPhaseTone::Neutral,
        ),
        PeerCollaborationPhase::Failed => {
            (locale.tr("Failed", "失败", "失敗"), PeerPhaseTone::Danger)
        }
        PeerCollaborationPhase::Dispatching
        | PeerCollaborationPhase::Running
        | PeerCollaborationPhase::Negotiating => (
            locale.tr("In progress", "进行中", "進行中"),
            PeerPhaseTone::Info,
        ),
    }
}

/// Short localized badge for a responder `Needs you` peer decision kind.
pub fn peer_needs_you_kind_label(
    kind: PeerNeedsYouActionKind,
    locale: BotSpaceLocale,
) -> &'static str {
    match kind {
        PeerNeedsYouActionKind::ReviewOutboundDraft => {
            locale.tr("Review draft", "先审后发", "先審後發")
        }
        PeerNeedsYouActionKind::AnswerColleagueQuestion => {
            locale.tr("Bot Link ask", "互联来问", "互聯來問")
        }
        PeerNeedsYouActionKind::ApproveConsensus => {
            locale.tr("Approve consensus", "共识确认", "共識確認")
        }
        PeerNeedsYouActionKind::ClaimHandoffTask => {
            locale.tr("Task handoff", "任务交接", "任務交接")
        }
    }
}

pub fn phase_tone_colors(tone: PeerPhaseTone, theme: SpaceTheme) -> (Hsla, Hsla) {
    match tone {
        PeerPhaseTone::Neutral => (theme.surface_subtle, theme.fg_secondary),
        PeerPhaseTone::Info => (with_alpha(theme.primary, 0.13), theme.primary),
        PeerPhaseTone::Warning => (with_alpha(theme.warning, 0.15), theme.warning),
        PeerPhaseTone::Success => (with_alpha(theme.success, 0.14), theme.success),
        PeerPhaseTone::Danger => (with_alpha(theme.danger, 0.14), theme.danger),
    }
}

/// Localized label for each selectable remote method in Bot Link invite.
pub fn remote_method_label(method: BotLinkRemoteMethod, locale: BotSpaceLocale) -> &'static str {
    match method {
        BotLinkRemoteMethod::OfficialRelay => {
            locale.tr("Official relay", "官方中继服务", "官方中繼服務")
        }
        BotLinkRemoteMethod::LocalNetwork => {
            locale.tr("Local network pairing", "局域网配对", "區域網路配對")
        }
        BotLinkRemoteMethod::TailscaleServe => "Tailscale Serve",
        BotLinkRemoteMethod::DirectHttps => {
            locale.tr("Direct HTTPS", "自管 Direct HTTPS", "自管 Direct HTTPS")
        }
        BotLinkRemoteMethod::SelfHostedRelay => {
            locale.tr("Self-hosted Relay", "自建 Relay", "自建 Relay")
        }
    }
}

/// Localized status label inherited from Remote Access configuration.
pub fn remote_method_status_label(
    status: BotLinkMethodStatus,
    locale: BotSpaceLocale,
) -> &'static str {
    match status {
        BotLinkMethodStatus::Online => locale.tr("Online", "在线", "在線"),
        BotLinkMethodStatus::OnDemand => locale.tr("On demand", "按需开启", "按需開啟"),
        BotLinkMethodStatus::Connecting => locale.tr("Connecting", "连接中", "連線中"),
        BotLinkMethodStatus::Error => locale.tr("Needs attention", "异常", "異常"),
        BotLinkMethodStatus::Disabled => locale.tr("Not enabled", "未启用", "未啟用"),
    }
}

fn remote_method_icon(method: BotLinkRemoteMethod) -> ImageSrc {
    match method {
        BotLinkRemoteMethod::OfficialRelay => icons::cloud(),
        BotLinkRemoteMethod::LocalNetwork => icons::wifi(),
        BotLinkRemoteMethod::TailscaleServe => icons::shield(),
        BotLinkRemoteMethod::DirectHttps => icons::globe(),
        BotLinkRemoteMethod::SelfHostedRelay => icons::server(),
    }
}

fn remote_method_status_color(status: BotLinkMethodStatus, theme: SpaceTheme) -> Hsla {
    match status {
        BotLinkMethodStatus::Online => theme.success,
        BotLinkMethodStatus::Connecting => theme.warning,
        BotLinkMethodStatus::Error => theme.danger,
        BotLinkMethodStatus::OnDemand | BotLinkMethodStatus::Disabled => theme.fg_muted,
    }
}

/// Local UI state for the compact 1-step `Bot 互联` dialog.
#[derive(Clone, Copy)]
pub struct ColleagueLinkDialogSignals {
    /// `0` = LAN & Pairing Code, `1` = Create Invite.
    pub active_tab: Signal<usize>,
    pub code_input: Signal<String>,
    pub default_preset: Signal<BotPeerLinkPreset>,
}

impl Default for ColleagueLinkDialogSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl ColleagueLinkDialogSignals {
    pub fn new() -> Self {
        Self {
            active_tab: signal(0usize),
            code_input: signal(String::new()),
            default_preset: signal(BotPeerLinkPreset::ReviewBeforeSend),
        }
    }
}

/// Renders the compact 1-step `Bot 互联` (`Bot Link`) pairing dialog
/// mounted inside `BotMainRoot`.
pub fn render_colleague_link_dialog(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: ColleagueLinkDialogSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let dlg = &snap.colleague_link_dialog;
    let active_tab = sig.active_tab.get().min(1);
    let selected_preset = sig.default_preset.get();

    let b_close_backdrop = bridge.clone();
    let b_close_btn = bridge.clone();

    let header = view()
        .w_full()
        .px(px(18.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            svg(icons::link_chain())
                                .size(px(15.0))
                                .text_color(theme.primary),
                        )
                        .child(
                            text(locale.tr("Bot Link", "Bot 互联", "Bot 互聯"))
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    text(locale.tr(
                        "Pair external Bots for cross-instance questions, alignment, and task handoffs.",
                        "配对其他人的 Bot，方便跨端提问、多轮协商对齐与任务交接。",
                        "配對其他人的 Bot，方便跨端提問、多輪協商對齊與任務交接。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            26.0,
            13.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || b_close_btn.send(BotSpaceCommand::CloseColleagueLinkDialog),
        ));

    let tabs = view()
        .w_full()
        .px(px(18.0))
        .pt(px(12.0))
        .child(segmented_tabs(
            &[
                (
                    locale.tr(
                        "LAN & Pairing Code",
                        "局域网发现 / 配对码",
                        "區域網發現 / 配對碼",
                    ),
                    0,
                ),
                (
                    locale.tr("Create Invite", "生成互联邀请码", "產生互聯邀請碼"),
                    1,
                ),
            ],
            active_tab,
            theme,
            move |idx| sig.active_tab.set(idx),
        ));

    let tab_body: AnyElement = if active_tab == 0 {
        let b_scan = bridge.clone();
        let b_connect_submit = bridge.clone();
        let b_connect_btn = bridge.clone();
        let connect_busy = dlg.connect_busy;
        let lan_scanning = dlg.lan_scanning;

        let mut lan_box = view()
            .w_full()
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(8.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr("Nearby on LAN", "发现局域网设备", "發現區域網裝置"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(pill_button(
                        if lan_scanning {
                            locale.tr("Scanning", "扫描中", "掃描中")
                        } else {
                            locale.tr("Refresh", "刷新", "重新整理")
                        },
                        Some(icons::refresh_cw()),
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        None,
                        move || {
                            if !lan_scanning {
                                b_scan.send(BotSpaceCommand::RefreshLanNearbyColleagues);
                            }
                        },
                    )),
            );

        if let Some(verify_code) = dlg.active_lan_verification_code.as_deref() {
            let peer_name = dlg
                .active_lan_peer_name
                .as_deref()
                .unwrap_or_else(|| locale.tr("Peer device", "对方设备", "對方裝置"));
            lan_box = lan_box.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .bg(with_alpha(theme.primary, 0.12))
                    .border_1()
                    .border_color(with_alpha(theme.primary, 0.28))
                    .gap(px(4.0))
                    .child(
                        text(locale.tr_fmt(
                            "Waiting for {name} to approve · Verification code",
                            "正在等待 {name} 同意互联 · 6 位核对码",
                            "正在等待 {name} 同意互聯 · 6 位核對碼",
                            &[("name", peer_name.to_string())],
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.primary),
                    )
                    .child(
                        text(verify_code.to_string())
                            .text_size(px(18.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.fg),
                    ),
            );
        }

        if dlg.lan_colleagues.is_empty() {
            lan_box = lan_box.child(
                text(if lan_scanning {
                    locale.tr(
                        "Looking for nearby Vibex instances on your local network.",
                        "正在局域网中搜索已开启 Bot 互联的设备。",
                        "正在區域網路中搜尋已開啟 Bot 互聯的裝置。",
                    )
                } else {
                    locale.tr(
                        "No nearby devices advertising on LAN right now. Ask the other side to open Bot Link or paste their pairing code below.",
                        "暂未在局域网发现已开启互联的设备，可让对方打开 Bot 互联窗口，或直接粘贴下方配对码连接。",
                        "暫未在區域網路發現已開啟互聯的裝置，可讓對方開啟 Bot 互聯視窗，或直接貼上下方配對碼連線。",
                    )
                })
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            );
        } else {
            for nearby in &dlg.lan_colleagues {
                let b_lan = bridge.clone();
                let peer_name = nearby.display_name.clone();
                let direct_origin = nearby.direct_origin.clone();
                let server_id = nearby.server_id.clone();
                let server_pubkey = nearby.server_identity_public_key.clone();
                let zero_config = nearby.zero_config;
                let origin_text = direct_origin
                    .clone()
                    .unwrap_or_else(|| format!("port {}", nearby.port));
                let can_direct_connect = direct_origin.is_some()
                    && (!zero_config || (server_id.is_some() && server_pubkey.is_some()));
                lan_box = lan_box.child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .bg(theme.surface_card)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            text(nearby.display_name.clone())
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(badge_pill(
                                            locale.tr("LAN", "局域网直连", "區域網直連"),
                                            with_alpha(theme.success, 0.14),
                                            theme.success,
                                        )),
                                )
                                .child(
                                    text(origin_text)
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(pill_button(
                            if connect_busy {
                                locale.tr("Connecting", "握手中", "握手中")
                            } else {
                                locale.tr("Link now", "发起互联", "發起互聯")
                            },
                            Some(icons::link_chain()),
                            if can_direct_connect {
                                theme.primary
                            } else {
                                theme.surface_subtle
                            },
                            if can_direct_connect {
                                theme.primary_hover
                            } else {
                                theme.surface_hover
                            },
                            if can_direct_connect {
                                theme.primary_fg
                            } else {
                                theme.fg
                            },
                            None,
                            move || {
                                if connect_busy {
                                    return;
                                }
                                if let Some(origin) = direct_origin.clone()
                                    && can_direct_connect
                                {
                                    b_lan.send(BotSpaceCommand::ConnectLanPeer {
                                        display_name: peer_name.clone(),
                                        direct_origin: origin,
                                        zero_config,
                                        server_id: server_id.clone(),
                                        server_identity_public_key: server_pubkey.clone(),
                                        default_preset: sig.default_preset.get_untracked(),
                                    });
                                } else {
                                    b_lan.send(BotSpaceCommand::ShowActionError {
                                        message: locale.tr_fmt(
                                            "Ask {name} to share their one-time Bot Link pairing code and paste it below.",
                                            "请让 {name} 复制一次性 Bot 互联邀请码并粘贴到下方连接。",
                                            "請讓 {name} 複製一次性 Bot 互聯邀請碼並貼上到下方連線。",
                                            &[("name", peer_name.clone())],
                                        ),
                                    });
                                }
                            },
                        )),
                );
            }
        }

        let mut code_section = view()
            .w_full()
            .gap(px(6.0))
            .child(
                text(locale.tr("Pairing code or link", "配对码或链接", "配對碼或連結"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(34.0))
                            .px(px(10.0))
                            .rounded(px(9.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border)
                            .justify_center()
                            .child(
                                input()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .value(move || sig.code_input.get())
                                    .placeholder(locale.tr(
                                        "Paste Bot Link pairing code or link",
                                        "粘贴对方发来的 Bot 互联配对码或链接",
                                        "貼上對方發來的 Bot 互聯配對碼或連結",
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.primary)
                                    .text_size(px(12.0))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| sig.code_input.set(v.to_string()))
                                    .on_submit(move |v: &str| {
                                        if !connect_busy && !v.trim().is_empty() {
                                            b_connect_submit.send(
                                                BotSpaceCommand::ConnectColleagueByCode {
                                                    code: v.trim().to_string(),
                                                    default_preset: sig
                                                        .default_preset
                                                        .get_untracked(),
                                                },
                                            );
                                        }
                                    }),
                            ),
                    )
                    .child(
                        button()
                            .on_press(move || {
                                let code = sig.code_input.get_untracked().trim().to_string();
                                if !connect_busy && !code.is_empty() {
                                    b_connect_btn.send(BotSpaceCommand::ConnectColleagueByCode {
                                        code,
                                        default_preset: sig.default_preset.get_untracked(),
                                    });
                                }
                            })
                            .h(px(34.0))
                            .px(px(14.0))
                            .rounded(px(9.0))
                            .bg(theme.primary)
                            .hover(move |s| s.bg(theme.primary_hover))
                            .items_center()
                            .justify_center()
                            .child(
                                text(if connect_busy {
                                    locale.tr("Connecting", "连接中", "連線中")
                                } else {
                                    locale.tr("Connect", "连接", "連線")
                                })
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.primary_fg),
                            ),
                    ),
            );

        if let Some(err) = dlg.connect_error.as_deref() {
            code_section = code_section.child(
                text(err.to_string())
                    .text_size(px(11.5))
                    .text_color(theme.danger),
            );
        }

        view()
            .w_full()
            .gap(px(14.0))
            .child(lan_box)
            .child(code_section)
            .into_element()
    } else {
        let b_regen = bridge.clone();
        let invite_busy = dlg.invite_busy;
        let selected_method = dlg.selected_invite_method;
        let methods: Vec<BotLinkRemoteMethodOption> = if dlg.remote_methods.is_empty() {
            BotLinkRemoteMethod::ALL
                .into_iter()
                .map(|method| BotLinkRemoteMethodOption {
                    method,
                    status: if method == BotLinkRemoteMethod::LocalNetwork {
                        BotLinkMethodStatus::OnDemand
                    } else {
                        BotLinkMethodStatus::Disabled
                    },
                    origin: None,
                })
                .collect()
        } else {
            dlg.remote_methods.clone()
        };
        let selected_status = methods
            .iter()
            .find(|item| item.method == selected_method)
            .map(|item| item.status)
            .unwrap_or(BotLinkMethodStatus::Disabled);

        let mut invite_col = view().w_full().gap(px(12.0));

        // Remote transport selector inheriting configured Remote Access statuses
        let mut method_list = view().w_full().gap(px(4.0));
        for option in &methods {
            let method = option.method;
            let is_selected = method == selected_method;
            let status_color = remote_method_status_color(option.status, theme);
            let b_select = bridge.clone();

            let mut title_row = view().flex_row().items_center().gap(px(6.0)).child(
                text(remote_method_label(method, locale))
                    .text_size(px(12.5))
                    .font_weight(if is_selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_selected {
                        theme.fg
                    } else {
                        theme.fg_secondary
                    }),
            );
            if method == BotLinkRemoteMethod::OfficialRelay {
                title_row = title_row.child(badge_pill(
                    locale.tr("Recommended", "推荐", "推薦"),
                    with_alpha(theme.primary, 0.14),
                    theme.primary,
                ));
            }

            let status_text =
                if method == BotLinkRemoteMethod::LocalNetwork && dlg.lan_window_active {
                    locale.tr("Ready on LAN", "已开启 · 等待发现", "已開啟 · 等待發現")
                } else {
                    remote_method_status_label(option.status, locale)
                };
            let dot_color = if method == BotLinkRemoteMethod::LocalNetwork && dlg.lan_window_active
            {
                theme.success
            } else {
                status_color
            };

            let mut status_row = view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(view().size(px(6.0)).rounded(px(99.0)).bg(dot_color))
                .child(text(status_text).text_size(px(11.0)).text_color(dot_color));
            if let Some(origin) = option.origin.as_deref().filter(|o| !o.is_empty())
                && option.status == BotLinkMethodStatus::Online
            {
                status_row = status_row.child(
                    text(format!("· {origin}"))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            }

            let row_bg = if is_selected {
                theme.surface_card
            } else {
                Hsla::transparent_black()
            };
            let row_border = if is_selected {
                with_alpha(theme.primary, 0.36)
            } else {
                Hsla::transparent_black()
            };

            method_list = method_list.child(
                button()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(row_bg)
                    .border_1()
                    .border_color(row_border)
                    .hover(move |s| {
                        s.bg(if is_selected {
                            theme.surface_card
                        } else {
                            theme.surface_hover
                        })
                    })
                    .on_press(move || {
                        b_select.send(BotSpaceCommand::SelectColleagueInviteMethod { method });
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        svg(remote_method_icon(method))
                            .size(px(15.0))
                            .flex_shrink_0()
                            .text_color(if is_selected {
                                theme.primary
                            } else {
                                theme.fg_muted
                            }),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(title_row)
                            .child(status_row),
                    ),
            );
        }

        invite_col = invite_col.child(
            view()
                .w_full()
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .gap(px(6.0))
                .child(
                    view().px(px(6.0)).pt(px(2.0)).child(
                        text(locale.tr(
                            "Connection method (inherited from Remote Access)",
                            "配对方式（继承已配置的远程访问状态）",
                            "配對方式（繼承已設定的遠端存取狀態）",
                        ))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                    ),
                )
                .child(method_list),
        );

        if selected_method == BotLinkRemoteMethod::LocalNetwork {
            invite_col = invite_col.child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "Local network discovery",
                                    "局域网直接发现配对",
                                    "區域網路直接探索配對",
                                ))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                            )
                            .child(badge_pill(
                                if dlg.lan_window_active {
                                    locale.tr("Advertising", "广播中", "廣播中")
                                } else {
                                    locale.tr("On demand", "按需开启", "按需開啟")
                                },
                                if dlg.lan_window_active {
                                    with_alpha(theme.success, 0.14)
                                } else {
                                    theme.surface_card
                                },
                                if dlg.lan_window_active {
                                    theme.success
                                } else {
                                    theme.fg_muted
                                },
                            )),
                    )
                    .child(
                        text(locale.tr(
                            "No pairing link needed on the same LAN. Ask the other person to open Bot Link and click Link now next to this device, then approve the 6-digit code here.",
                            "同一局域网下无需复制配对链接。让对方打开「Bot 互联」窗口，在「发现局域网设备」中点击本设备旁的「发起互联」，随后在此窗口核对 6 位码并同意即可。",
                            "同一區域網路下無需複製配對連結。讓對方開啟「Bot 互聯」視窗，在「發現區域網裝置」中點擊本裝置旁的「發起互聯」，隨後在此視窗核對 6 位碼並同意即可。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    ),
            );
        } else if selected_status != BotLinkMethodStatus::Online {
            let method_name = remote_method_label(selected_method, locale).to_string();
            let notice = match selected_status {
                BotLinkMethodStatus::Connecting => locale.tr_fmt(
                    "{name} is still connecting. Wait until it is online or select another online method above.",
                    "「{name}」正在连接中，待状态变为在线后即可生成配对链接，或先选择上方其他已在线方式。",
                    "「{name}」正在連線中，待狀態變為在線後即可產生配對連結，或先選擇上方其他已在線方式。",
                    &[("name", method_name)],
                ),
                BotLinkMethodStatus::Error => locale.tr_fmt(
                    "{name} needs attention in Remote Access settings. Check it there or pick another online method above.",
                    "「{name}」当前状态异常，请先在「远程访问」设置中排查，或选择上方其他已在线方式。",
                    "「{name}」目前狀態異常，請先在「遠端存取」設定中排查，或選擇上方其他已在線方式。",
                    &[("name", method_name)],
                ),
                _ => locale.tr_fmt(
                    "{name} is not enabled yet. Turn it on in Remote Access settings first, or choose an online method above.",
                    "「{name}」尚未启用，请先在「远程访问」设置中开启，或选择上方已在线的方式。",
                    "「{name}」尚未啟用，請先在「遠端存取」設定中開啟，或選擇上方已在線的方式。",
                    &[("name", method_name)],
                ),
            };
            invite_col = invite_col.child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .child(text(notice).text_size(px(11.5)).text_color(theme.fg_muted)),
            );
        } else {
            if let Some(err) = dlg.invite_error.as_deref() {
                invite_col = invite_col.child(
                    view()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(with_alpha(theme.danger, 0.11))
                        .border_1()
                        .border_color(with_alpha(theme.danger, 0.28))
                        .child(
                            text(err.to_string())
                                .text_size(px(11.5))
                                .text_color(theme.danger),
                        ),
                );
            }

            if let Some(code) = dlg.invite_code.as_ref() {
                let b_copy = bridge.clone();
                let code_copy = code.clone();
                let short_code = if code.chars().count() > 68 {
                    let prefix: String = code.chars().take(64).collect();
                    format!("{prefix}...")
                } else {
                    code.clone()
                };

                invite_col = invite_col.child(
                    view()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_subtle)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .gap(px(8.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    text(locale.tr(
                                        "One-time pairing link (valid 10 min)",
                                        "一次性配对链接（10 分钟内有效）",
                                        "一次性配對連結（10 分鐘內有效）",
                                    ))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                                )
                                .child(badge_pill(
                                    remote_method_label(selected_method, locale),
                                    with_alpha(theme.primary, 0.14),
                                    theme.primary,
                                )),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(8.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .child(
                                    text(short_code)
                                        .text_size(px(11.0))
                                        .text_color(theme.fg_secondary)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    button()
                                        .on_press(move || {
                                            b_copy
                                                .send(BotSpaceCommand::CopyText(code_copy.clone()));
                                        })
                                        .h(px(30.0))
                                        .px(px(12.0))
                                        .rounded(px(8.0))
                                        .bg(theme.primary)
                                        .hover(move |s| s.bg(theme.primary_hover))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            svg(icons::copy())
                                                .size(px(12.0))
                                                .text_color(theme.primary_fg),
                                        )
                                        .child(
                                            text(locale.tr(
                                                "Copy link",
                                                "复制配对链接",
                                                "複製配對連結",
                                            ))
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.primary_fg),
                                        ),
                                )
                                .child(pill_button(
                                    locale.tr("Regenerate", "重新生成", "重新產生"),
                                    Some(icons::refresh_cw()),
                                    theme.surface_card,
                                    theme.surface_hover,
                                    theme.fg_secondary,
                                    None,
                                    move || {
                                        if !invite_busy {
                                            b_regen.send(BotSpaceCommand::GenerateColleagueInvite);
                                        }
                                    },
                                )),
                        ),
                );
            } else {
                invite_col = invite_col.child(
                    view()
                        .w_full()
                        .p(px(14.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            text(if invite_busy {
                                locale.tr(
                                    "Generating one-time Bot Link pairing link.",
                                    "正在生成一次性 Bot 互联配对链接。",
                                    "正在產生一次性 Bot 互聯配對連結。",
                                )
                            } else {
                                locale.tr(
                                    "Generate a 10-minute pairing link to share with another Bot.",
                                    "生成一个 10 分钟有效的互联配对链接分享给对方。",
                                    "產生一個 10 分鐘有效的互聯配對連結分享給對方。",
                                )
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        )
                        .child(pill_button(
                            locale.tr("Generate link", "生成链接", "產生連結"),
                            Some(icons::link_chain()),
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                if !invite_busy {
                                    b_regen.send(BotSpaceCommand::GenerateColleagueInvite);
                                }
                            },
                        )),
                );
            }
        }

        invite_col = invite_col.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::shield_alert())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr(
                        "Grants restricted Bot Link access only. Local files, code edits, and your chats remain private.",
                        "仅授权受限 Bot 互联权限，不开放本地文件或会话读取权限。",
                        "僅授權受限 Bot 互聯權限，不開放本機檔案或會話讀取權限。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
        );

        invite_col.into_element()
    };

    // Shared Bottom Strip: Default Permission for This Colleague
    let mut preset_row = view().flex_row().flex_wrap().items_center().gap(px(6.0));
    for preset in PAIRING_DEFAULT_PRESETS {
        let is_selected = preset == selected_preset;
        let label = if preset == BotPeerLinkPreset::ReviewBeforeSend {
            locale.tr_fmt(
                "{name} (Recommended)",
                "{name}（推荐）",
                "{name}（推薦）",
                &[("name", peer_link_preset_label(preset, locale).to_string())],
            )
        } else {
            peer_link_preset_label(preset, locale).to_string()
        };
        preset_row = preset_row.child(choice_pill(
            label,
            is_selected,
            theme.primary,
            with_alpha(theme.primary, 0.14),
            theme,
            move || {
                sig.default_preset.set(preset);
            },
        ));
    }

    let bottom_strip = view()
        .w_full()
        .px(px(18.0))
        .py(px(12.0))
        .border_t_1()
        .border_color(theme.border_subtle)
        .bg(theme.surface_subtle)
        .gap(px(6.0))
        .child(
            text(locale.tr(
                "Default Bot Link permission for this peer",
                "对此互联对象的默认权限",
                "對此互聯對象的預設權限",
            ))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg),
        )
        .child(preset_row)
        .child(
            text(peer_link_preset_description(selected_preset, locale))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );

    let mut incoming_banner: Option<AnyElement> = None;
    if !dlg.incoming_lan_requests.is_empty() {
        let mut req_list = view().w_full().px(px(18.0)).pt(px(12.0)).gap(px(8.0));
        for req in &dlg.incoming_lan_requests {
            let b_approve = bridge.clone();
            let b_reject = bridge.clone();
            let req_id_ok = req.request_id.clone();
            let req_id_no = req.request_id.clone();
            req_list = req_list.child(
                view()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(with_alpha(theme.warning, 0.12))
                    .border_1()
                    .border_color(with_alpha(theme.warning, 0.30))
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr_fmt(
                                    "Incoming LAN Bot Link from {name}",
                                    "收到来自 {name} 的局域网 Bot 互联请求",
                                    "收到來自 {name} 的區域網 Bot 互聯請求",
                                    &[("name", req.display_name.clone())],
                                ))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                            )
                            .child(badge_pill(
                                format!(
                                    "{} {}",
                                    locale.tr("Code", "核对码", "核對碼"),
                                    req.verification_code
                                ),
                                with_alpha(theme.primary, 0.14),
                                theme.primary,
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(pill_button(
                                locale.tr("Approve link", "同意互联", "同意互聯"),
                                Some(icons::check()),
                                theme.primary,
                                theme.primary_hover,
                                theme.primary_fg,
                                None,
                                move || {
                                    b_approve.send(BotSpaceCommand::DecideIncomingLanLink {
                                        request_id: req_id_ok.clone(),
                                        approve: true,
                                    });
                                },
                            ))
                            .child(pill_button(
                                locale.tr("Decline", "拒绝", "拒絕"),
                                None,
                                theme.surface_card,
                                theme.surface_hover,
                                theme.fg_secondary,
                                None,
                                move || {
                                    b_reject.send(BotSpaceCommand::DecideIncomingLanLink {
                                        request_id: req_id_no.clone(),
                                        approve: false,
                                    });
                                },
                            )),
                    ),
            );
        }
        incoming_banner = Some(req_list.into_element());
    }

    let mut dialog_card = view()
        .w(px(476.0))
        .max_w(relative(0.92))
        .rounded(px(16.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.border)
        .shadow_xl()
        .overflow_hidden()
        .on_press_down(|_ev: &PressEvent| {})
        .on_press(|_ev: &PressEvent| {})
        .child(header);
    if let Some(banner) = incoming_banner {
        dialog_card = dialog_card.child(banner);
    }
    let dialog_card = dialog_card
        .child(tabs)
        .child(view().w_full().px(px(18.0)).py(px(14.0)).child(tab_body))
        .child(bottom_strip);

    view()
        .absolute()
        .inset(px(0.0))
        .z_index(45)
        .bg(theme.scrim)
        .items_center()
        .justify_center()
        .on_press_down(move |_ev: &PressEvent| {
            b_close_backdrop.send(BotSpaceCommand::CloseColleagueLinkDialog);
        })
        .child(dialog_card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_link_preset_copy_matches_surface_spec_and_has_no_ellipses() {
        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for preset in ALL_PEER_LINK_PRESETS {
                let label = peer_link_preset_label(preset, locale);
                let desc = peer_link_preset_description(preset, locale);
                assert!(!label.is_empty());
                assert!(!desc.is_empty());
                assert!(!label.contains('…') && !label.contains("..."));
                assert!(!label.contains("同事") && !label.to_lowercase().contains("colleague"));
                assert!(!desc.contains("同事") && !desc.to_lowercase().contains("colleague"));
            }
            for kind in [
                PeerNeedsYouActionKind::ReviewOutboundDraft,
                PeerNeedsYouActionKind::AnswerColleagueQuestion,
                PeerNeedsYouActionKind::ApproveConsensus,
                PeerNeedsYouActionKind::ClaimHandoffTask,
            ] {
                let lbl = peer_needs_you_kind_label(kind, locale);
                assert!(!lbl.is_empty());
                assert!(!lbl.contains("同事") && !lbl.to_lowercase().contains("colleague"));
            }
        }
        assert_eq!(
            peer_link_preset_label(BotPeerLinkPreset::Off, BotSpaceLocale::ZhCn),
            "不互联"
        );
        assert_eq!(
            peer_link_preset_label(BotPeerLinkPreset::RelayOnly, BotSpaceLocale::ZhCn),
            "只传话"
        );
        assert_eq!(
            peer_link_preset_label(BotPeerLinkPreset::ReviewBeforeSend, BotSpaceLocale::ZhCn),
            "先审后发"
        );
        assert_eq!(
            peer_link_preset_label(BotPeerLinkPreset::TrustedAuto, BotSpaceLocale::ZhCn),
            "信任互联"
        );
    }

    #[test]
    fn phase_badge_communicates_explicit_text_for_all_phases() {
        let (neg, tone) = peer_collaboration_phase_badge(
            PeerCollaborationPhase::Negotiating,
            2,
            5,
            "老王",
            BotSpaceLocale::ZhCn,
        );
        assert_eq!(neg, "正在多轮对齐 (第 2/5 轮)");
        assert_eq!(tone, PeerPhaseTone::Info);

        let (wait, tone) = peer_collaboration_phase_badge(
            PeerCollaborationPhase::AwaitingOwnerReply,
            1,
            5,
            "老王",
            BotSpaceLocale::ZhCn,
        );
        assert_eq!(wait, "等待 老王 回复");
        assert_eq!(tone, PeerPhaseTone::Warning);
    }

    #[test]
    fn remote_method_labels_and_transport_segments_cover_all_five_entries() {
        assert_eq!(
            BotLinkRemoteMethod::OfficialRelay.invite_transport_segment(),
            Some("self_hosted_relay")
        );
        assert_eq!(
            BotLinkRemoteMethod::LocalNetwork.invite_transport_segment(),
            None
        );
        assert_eq!(
            BotLinkRemoteMethod::TailscaleServe.invite_transport_segment(),
            Some("tailnet")
        );
        assert_eq!(
            BotLinkRemoteMethod::DirectHttps.invite_transport_segment(),
            Some("direct")
        );
        assert_eq!(
            BotLinkRemoteMethod::SelfHostedRelay.invite_transport_segment(),
            Some("self_hosted_relay")
        );
        assert_eq!(
            remote_method_label(BotLinkRemoteMethod::OfficialRelay, BotSpaceLocale::ZhCn),
            "官方中继服务"
        );
        assert_eq!(
            remote_method_label(BotLinkRemoteMethod::LocalNetwork, BotSpaceLocale::ZhCn),
            "局域网配对"
        );
        assert_eq!(
            remote_method_label(BotLinkRemoteMethod::DirectHttps, BotSpaceLocale::ZhCn),
            "自管 Direct HTTPS"
        );
        assert_eq!(
            remote_method_label(BotLinkRemoteMethod::SelfHostedRelay, BotSpaceLocale::ZhCn),
            "自建 Relay"
        );
        assert_eq!(
            remote_method_status_label(BotLinkMethodStatus::Online, BotSpaceLocale::ZhCn),
            "在线"
        );
        assert_eq!(
            remote_method_status_label(BotLinkMethodStatus::OnDemand, BotSpaceLocale::ZhCn),
            "按需开启"
        );
        assert_eq!(
            remote_method_status_label(BotLinkMethodStatus::Disabled, BotSpaceLocale::ZhCn),
            "未启用"
        );
    }
}
