//! Bot Link (`Bot 互联`) presentation helpers and compact 1-step
//! `Bot 互联` (`Link Bot`) pairing dialog.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{
    BotPeerLinkPreset, PeerCollaborationPhase, PeerNeedsYouActionKind, PeerTransportKind,
    PeerTrustTier,
};

use crate::{
    bridge::{
        BotLinkMethodStatus, BotLinkRemoteMethod, BotLinkRemoteMethodOption, BotSpaceBridge,
        BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    },
    controls::{badge_pill, icon_btn, pill_button},
    icons,
    theme::{SpaceTheme, mix_hsla, with_alpha},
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

/// Short plain-language description for each remote method shown in the
/// right-hand detail card (mirrors `Connect a device`).
pub fn remote_method_description(
    method: BotLinkRemoteMethod,
    locale: BotSpaceLocale,
) -> &'static str {
    match method {
        BotLinkRemoteMethod::OfficialRelay => locale.tr(
            "Pair through the encrypted relay built into Vibex; works across networks and NAT.",
            "通过 Vibex 内置的端到端加密中继配对，支持跨网与 NAT 穿透。",
            "透過 Vibex 內建的端到端加密中繼配對，支援跨網與 NAT 穿透。",
        ),
        BotLinkRemoteMethod::LocalNetwork => locale.tr(
            "Discover this computer directly on the same local network without copying a link.",
            "在同一局域网中直接发现本设备，无需复制配对链接。",
            "在同一區域網路中直接探索本裝置，無需複製配對連結。",
        ),
        BotLinkRemoteMethod::TailscaleServe => locale.tr(
            "Pair directly over your Tailscale private network.",
            "通过 Tailscale 私有网络直连配对。",
            "透過 Tailscale 私人網路直連配對。",
        ),
        BotLinkRemoteMethod::DirectHttps => locale.tr(
            "Pair through your self-managed HTTPS endpoint or reverse proxy.",
            "通过你自行管理的 HTTPS 入口或反向代理直连配对。",
            "透過你自行管理的 HTTPS 入口或反向代理直連配對。",
        ),
        BotLinkRemoteMethod::SelfHostedRelay => locale.tr(
            "Pair through your self-hosted E2EE Relay server.",
            "通过你自行部署的端到端加密 Relay 服务配对。",
            "透過你自行部署的端到端加密 Relay 服務配對。",
        ),
    }
}

/// Localized label for a linked peer's transport route.
fn peer_transport_label(kind: PeerTransportKind, locale: BotSpaceLocale) -> &'static str {
    match kind {
        PeerTransportKind::Relay => locale.tr("Relay", "中继", "中繼"),
        PeerTransportKind::Direct => locale.tr("Direct", "直连", "直連"),
        PeerTransportKind::SshTunnel => "SSH",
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

fn hairline_h(theme: SpaceTheme) -> View {
    view().w_full().h(px(1.0)).bg(theme.border_subtle)
}

fn hairline_v(height_px: f32, theme: SpaceTheme) -> View {
    view()
        .w(px(1.0))
        .h(px(height_px))
        .flex_shrink_0()
        .bg(theme.border_subtle)
}

/// Local UI state for the `Bot 互联` (`Bot Link`) pairing dialog.
#[derive(Clone, Copy)]
pub struct ColleagueLinkDialogSignals {
    /// `0` = Create Invite, `1` = Connect to Peer, `2` = Linked Peers.
    pub active_tab: Signal<usize>,
    pub code_input: Signal<String>,
    pub default_preset: Signal<BotPeerLinkPreset>,
    /// Tracks the last copied pairing link so the copy button shows crisp
    /// "Copied" feedback until the link changes or is regenerated.
    pub copied_code: Signal<Option<String>>,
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
            copied_code: signal(None),
        }
    }
}

/// Renders the `Bot 互联` (`Bot Link`) dialog modeled after `Connect a device`,
/// mounted inside `BotMainRoot`.
pub fn render_colleague_link_dialog(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: ColleagueLinkDialogSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let dlg = &snap.colleague_link_dialog;
    let active_tab = sig.active_tab.get().min(2);
    let selected_preset = sig.default_preset.get();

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

    let online_remote_count = methods
        .iter()
        .filter(|m| {
            m.method != BotLinkRemoteMethod::LocalNetwork && m.status == BotLinkMethodStatus::Online
        })
        .count();

    let linked_peers: Vec<&vibex_core::PeerInstanceSummary> = snap
        .peer_instances
        .iter()
        .filter(|p| p.trust_tier == PeerTrustTier::RestrictedPeer)
        .collect();
    let linked_count = linked_peers.len() + snap.inbound_peer_links.len();

    let b_close_backdrop = bridge.clone();
    let b_close_btn = bridge.clone();

    // Top chrome header bar (mirrors `Connect a device`)
    let (status_dot_color, status_summary) = if online_remote_count > 0 {
        (
            theme.success,
            locale.tr_fmt(
                "{count} online",
                "{count} 项在线",
                "{count} 項在線",
                &[("count", online_remote_count.to_string())],
            ),
        )
    } else {
        (
            theme.fg_muted,
            locale
                .tr("Local network only", "仅局域网", "僅區域網")
                .to_string(),
        )
    };

    let header_left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .child(
            svg(icons::link_chain())
                .size(px(16.0))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        )
        .child(
            text(locale.tr("Bot Link", "Bot 互联", "Bot 互聯"))
                .text_size(px(14.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(hairline_v(12.0, theme))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .flex_shrink_0()
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(status_dot_color),
                )
                .child(
                    text(status_summary)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    let header_tab_bg = if theme.dark {
        mix_hsla(theme.surface_elevated, theme.fg, 0.04)
    } else {
        theme.surface_subtle
    };
    let header_tab_active_bg = if theme.dark {
        mix_hsla(theme.surface_elevated, theme.fg, 0.11)
    } else {
        theme.surface_card
    };

    let make_header_tab =
        |idx: usize, icon: ImageSrc, label: &'static str, badge: Option<String>| {
            let is_active = active_tab == idx;
            let mut btn = button()
                .on_press(move || sig.active_tab.set(idx))
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .bg(if is_active {
                    header_tab_active_bg
                } else {
                    Hsla::transparent_black()
                })
                .hover(move |s| {
                    s.bg(if is_active {
                        header_tab_active_bg
                    } else {
                        theme.surface_hover
                    })
                })
                .child(svg(icon).size(px(12.5)).text_color(if is_active {
                    theme.fg
                } else {
                    theme.fg_muted
                }))
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .font_weight(if is_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active { theme.fg } else { theme.fg_muted }),
                );
            if let Some(count_text) = badge {
                btn = btn.child(
                    view()
                        .px(px(5.5))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(if is_active {
                            with_alpha(theme.fg, 0.12)
                        } else {
                            with_alpha(theme.fg, 0.08)
                        })
                        .child(
                            text(count_text)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        ),
                );
            }
            btn
        };

    let header_tabs = view()
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(header_tab_bg)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(make_header_tab(
            0,
            icons::link_chain(),
            locale.tr("Create invite", "发起邀请", "發起邀請"),
            None,
        ))
        .child(make_header_tab(
            1,
            icons::plus(),
            locale.tr("Connect", "连接对方", "連線對方"),
            None,
        ))
        .child(make_header_tab(
            2,
            icons::users(),
            locale.tr("Linked", "已互联", "已互聯"),
            (linked_count > 0).then(|| linked_count.to_string()),
        ));

    let header = view()
        .w_full()
        .px(px(20.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(header_left)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(header_tabs)
                .child(icon_btn(
                    icons::x_mark(),
                    28.0,
                    15.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_close_btn.send(BotSpaceCommand::CloseColleagueLinkDialog),
                )),
        );

    // Tab body
    let body: AnyElement = if active_tab == 0 {
        render_invite_tab(dlg, &methods, locale, theme, bridge.clone(), sig).into_element()
    } else if active_tab == 1 {
        render_connect_tab(dlg, selected_preset, locale, theme, bridge.clone(), sig).into_element()
    } else {
        render_linked_peers_tab(
            &linked_peers,
            &snap.inbound_peer_links,
            locale,
            theme,
            bridge.clone(),
            sig,
        )
        .into_element()
    };

    // Global incoming LAN Bot Link approval banner (visible on every tab)
    let mut incoming_banner: Option<AnyElement> = None;
    if !dlg.incoming_lan_requests.is_empty() {
        let mut req_list = view().w_full().px(px(20.0)).pt(px(12.0)).gap(px(8.0));
        for req in &dlg.incoming_lan_requests {
            let b_approve = bridge.clone();
            let b_reject = bridge.clone();
            let req_id_ok = req.request_id.clone();
            let req_id_no = req.request_id.clone();
            req_list = req_list.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(10.0))
                    .bg(with_alpha(theme.warning, 0.12))
                    .border_1()
                    .border_color(with_alpha(theme.warning, 0.30))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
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
                            .flex_shrink_0()
                            .child(pill_button(
                                locale.tr("Approve", "同意互联", "同意互聯"),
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
        .w(px(740.0))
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
    let dialog_card = dialog_card.child(view().w_full().px(px(20.0)).py(px(18.0)).child(body));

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

/// Tab 0 (`发起邀请`): two-column master–detail view matching `Connect a device`.
fn render_invite_tab(
    dlg: &crate::bridge::BotColleagueLinkDialogState,
    methods: &[BotLinkRemoteMethodOption],
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: ColleagueLinkDialogSignals,
) -> View {
    let selected_method = dlg.selected_invite_method;
    let selected_opt = methods
        .iter()
        .find(|item| item.method == selected_method)
        .or_else(|| methods.first());
    let selected_status = selected_opt
        .map(|item| item.status)
        .unwrap_or(BotLinkMethodStatus::Disabled);
    let selected_origin = selected_opt.and_then(|item| item.origin.as_deref());

    let selected_row_bg = if theme.dark {
        mix_hsla(theme.surface_elevated, theme.fg, 0.085)
    } else {
        theme.surface_card
    };

    // Left rail: 5 flat method rows inheriting configured Remote Access status
    let mut left_rail = view().w(px(228.0)).flex_shrink_0().flex_col().gap(px(2.0));
    for option in methods {
        let method = option.method;
        let is_selected = method == selected_method;
        let b_select = bridge.clone();

        let (dot_color, status_text, status_fg) =
            if method == BotLinkRemoteMethod::LocalNetwork && dlg.lan_window_active {
                (
                    theme.success,
                    locale.tr("Ready on LAN", "广播中", "廣播中"),
                    theme.success,
                )
            } else {
                let c = remote_method_status_color(option.status, theme);
                let fg = match option.status {
                    BotLinkMethodStatus::Online
                    | BotLinkMethodStatus::Connecting
                    | BotLinkMethodStatus::Error => c,
                    BotLinkMethodStatus::OnDemand | BotLinkMethodStatus::Disabled => theme.fg_muted,
                };
                (c, remote_method_status_label(option.status, locale), fg)
            };

        let mut top_line = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .min_w(px(0.0))
            .child(
                text(remote_method_label(method, locale))
                    .min_w(px(0.0))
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
                    })
                    .truncate(),
            );
        if method == BotLinkRemoteMethod::OfficialRelay {
            top_line = top_line.child(
                text(locale.tr("Recommended", "推荐", "推薦"))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            );
        }

        let status_line = view()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(view().size(px(6.0)).rounded_full().bg(dot_color))
            .child(text(status_text).text_size(px(11.0)).text_color(status_fg));

        left_rail = left_rail.child(
            button()
                .w_full()
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(10.0))
                .bg(if is_selected {
                    selected_row_bg
                } else {
                    Hsla::transparent_black()
                })
                .hover(move |s| {
                    s.bg(if is_selected {
                        selected_row_bg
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
                            theme.fg
                        } else {
                            theme.fg_muted
                        }),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(top_line)
                        .child(status_line),
                ),
        );
    }

    // Right detail card
    let (detail_dot, detail_status_text, detail_status_fg) =
        if selected_method == BotLinkRemoteMethod::LocalNetwork && dlg.lan_window_active {
            (
                theme.success,
                locale.tr("Advertising", "广播中", "廣播中"),
                theme.success,
            )
        } else {
            let c = remote_method_status_color(selected_status, theme);
            let fg = match selected_status {
                BotLinkMethodStatus::Online
                | BotLinkMethodStatus::Connecting
                | BotLinkMethodStatus::Error => c,
                BotLinkMethodStatus::OnDemand | BotLinkMethodStatus::Disabled => theme.fg_muted,
            };
            (c, remote_method_status_label(selected_status, locale), fg)
        };

    let mut right_card = view()
        .flex_1()
        .min_w(px(0.0))
        .p(px(18.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(14.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            text(remote_method_label(selected_method, locale))
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(remote_method_description(selected_method, locale))
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .flex_shrink_0()
                        .pt(px(2.0))
                        .child(view().size(px(6.0)).rounded_full().bg(detail_dot))
                        .child(
                            text(detail_status_text)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(detail_status_fg),
                        ),
                ),
        )
        .child(hairline_h(theme));

    if selected_method == BotLinkRemoteMethod::LocalNetwork {
        right_card = right_card
            .child(
                view()
                    .w_full()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr(
                            "How to pair on LAN",
                            "局域网互联步骤",
                            "區域網路互聯步驟",
                        ))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                    )
                    .child(
                        text(locale.tr(
                            "Keep this dialog open so nearby Vibex instances can discover this computer. Ask the other person to open Bot Link → Connect, click Link now next to this device, then verify and approve the 6-digit code here.",
                            "保持此窗口打开，同一局域网内的对方打开「Bot 互联 → 连接对方」，在「发现局域网设备」中点击本设备旁的「发起互联」，随后在此核对 6 位码并同意即可。",
                            "保持此視窗開啟，同一區域網路內的對方開啟「Bot 互聯 → 連線對方」，在「發現區域網裝置」中點擊本裝置旁的「發起互聯」，隨後在此核對 6 位碼並同意即可。",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            )
            .child(render_security_scope_note(locale, theme));
    } else if selected_status != BotLinkMethodStatus::Online {
        let method_name = remote_method_label(selected_method, locale).to_string();
        let notice = match selected_status {
            BotLinkMethodStatus::Connecting => locale.tr_fmt(
                "{name} is connecting. Once online, you can copy a one-time pairing link here, or pick another online method on the left.",
                "「{name}」正在连接中。待变为在线后即可在此复制配对链接，或先从左侧选择其他已在线方式。",
                "「{name}」正在連線中。待變為在線後即可在此複製配對連結，或先從左側選擇其他已在線方式。",
                &[("name", method_name)],
            ),
            BotLinkMethodStatus::Error => locale.tr_fmt(
                "{name} needs attention in Connect a device settings. Check its configuration there or choose another online method on the left.",
                "「{name}」当前状态异常，请先在右上角「连接设备」中排查配置，或从左侧选择其他已在线方式。",
                "「{name}」目前狀態異常，請先在右上角「連接裝置」中排查設定，或從左側選擇其他已在線方式。",
                &[("name", method_name)],
            ),
            _ => locale.tr_fmt(
                "{name} is not enabled yet. Configure and enable it in Connect a device settings, or select an online method on the left.",
                "「{name}」尚未启用。请先在右上角「连接设备」中配置并启用，或直接从左侧选择已在线的方式。",
                "「{name}」尚未啟用。請先在右上角「連接裝置」中設定並啟用，或直接從左側選擇已在線的方式。",
                &[("name", method_name)],
            ),
        };
        right_card = right_card
            .child(text(notice).text_size(px(12.0)).text_color(theme.fg_muted))
            .child(render_security_scope_note(locale, theme));
    } else {
        if let Some(origin) = selected_origin.filter(|o| !o.trim().is_empty()) {
            right_card = right_card.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr("Endpoint", "当前入口", "目前入口"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(
                        text(origin.to_string())
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }

        if let Some(err) = dlg.invite_error.as_deref() {
            right_card = right_card.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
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

        let b_regen = bridge.clone();
        let invite_busy = dlg.invite_busy;

        if let Some(code) = dlg.invite_code.as_ref() {
            let b_copy = bridge.clone();
            let code_copy = code.clone();
            let is_copied = sig.copied_code.get().as_deref() == Some(code.as_str());
            let short_code = if code.chars().count() > 62 {
                let prefix: String = code.chars().take(58).collect();
                format!("{prefix}...")
            } else {
                code.clone()
            };

            right_card = right_card
                .child(
                    view()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr(
                                "One-time pairing link (valid 10 min)",
                                "一次性配对链接（10 分钟内有效）",
                                "一次性配對連結（10 分鐘內有效）",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(10.0))
                                .py(px(9.0))
                                .rounded(px(8.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .child(
                                    text(short_code)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        ),
                )
                .child(render_security_scope_note(locale, theme))
                .child(
                    view()
                        .w_full()
                        .pt(px(2.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            button()
                                .on_press(move || {
                                    sig.copied_code.set(Some(code_copy.clone()));
                                    b_copy.send(BotSpaceCommand::CopyText(code_copy.clone()));
                                })
                                .h(px(34.0))
                                .px(px(14.0))
                                .rounded(px(8.0))
                                .bg(theme.primary)
                                .hover(move |s| s.bg(theme.primary_hover))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(if is_copied {
                                        icons::check()
                                    } else {
                                        icons::copy()
                                    })
                                    .size(px(13.0))
                                    .text_color(theme.primary_fg),
                                )
                                .child(
                                    text(if is_copied {
                                        locale.tr("Copied", "已复制", "已複製")
                                    } else {
                                        locale.tr(
                                            "Copy pairing link",
                                            "复制配对链接",
                                            "複製配對連結",
                                        )
                                    })
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary_fg),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    if !invite_busy {
                                        sig.copied_code.set(None);
                                        b_regen.send(BotSpaceCommand::GenerateColleagueInvite);
                                    }
                                })
                                .h(px(30.0))
                                .px(px(10.0))
                                .rounded(px(8.0))
                                .hover(move |s| s.bg(theme.surface_hover))
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    svg(icons::refresh_cw())
                                        .size(px(12.5))
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(if invite_busy {
                                        locale.tr("Generating", "生成中", "產生中")
                                    } else {
                                        locale.tr("Regenerate", "重新生成", "重新產生")
                                    })
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_secondary),
                                ),
                        ),
                );
        } else {
            right_card = right_card
                .child(render_security_scope_note(locale, theme))
                .child(
                    view()
                        .w_full()
                        .pt(px(2.0))
                        .flex_row()
                        .items_center()
                        .justify_start()
                        .child(
                            button()
                                .on_press(move || {
                                    if !invite_busy {
                                        b_regen.send(BotSpaceCommand::GenerateColleagueInvite);
                                    }
                                })
                                .h(px(34.0))
                                .px(px(14.0))
                                .rounded(px(8.0))
                                .bg(theme.primary)
                                .hover(move |s| s.bg(theme.primary_hover))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg(icons::link_chain())
                                        .size(px(13.0))
                                        .text_color(theme.primary_fg),
                                )
                                .child(
                                    text(if invite_busy {
                                        locale.tr("Generating", "生成中", "產生中")
                                    } else {
                                        locale.tr(
                                            "Create pairing link",
                                            "生成配对链接",
                                            "產生配對連結",
                                        )
                                    })
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary_fg),
                                ),
                        ),
                );
        }
    }

    view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(16.0))
        .child(left_rail)
        .child(right_card)
}

/// Tab 1 (`连接对方`): link input + default permission segmented bar on the left,
/// nearby LAN discovery on the right.
fn render_connect_tab(
    dlg: &crate::bridge::BotColleagueLinkDialogState,
    selected_preset: BotPeerLinkPreset,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: ColleagueLinkDialogSignals,
) -> View {
    let connect_busy = dlg.connect_busy;
    let lan_scanning = dlg.lan_scanning;
    let b_connect_submit = bridge.clone();
    let b_connect_btn = bridge.clone();
    let b_scan = bridge.clone();

    // Left primary card: Pairing link input + Default permission segmented bar
    let mut link_section = view()
        .w_full()
        .gap(px(8.0))
        .child(
            view()
                .gap(px(3.0))
                .child(
                    text(locale.tr(
                        "Connect with pairing link",
                        "通过配对链接连接",
                        "透過配對連結連線",
                    ))
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Paste the one-time Bot Link URL shared by the other side.",
                        "粘贴对方发来的一次性 Bot 互联配对链接，支持跨网与局域网。",
                        "貼上對方發來的一次性 Bot 互聯配對連結，支援跨網與區域網。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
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
                        .rounded(px(8.0))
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
                                    "Paste vibex://open/... pairing link",
                                    "粘贴 vibex://open/... 配对链接",
                                    "貼上 vibex://open/... 配對連結",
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
                                                default_preset: sig.default_preset.get_untracked(),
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
                        .rounded(px(8.0))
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
        link_section = link_section.child(
            text(err.to_string())
                .text_size(px(11.5))
                .text_color(theme.danger),
        );
    }

    // 3-segment permission bar matching `Connect a device`'s `Device permission` bar
    let seg_track_bg = if theme.dark {
        mix_hsla(theme.surface_subtle, theme.surface_elevated, 0.45)
    } else {
        theme.surface_card
    };
    let seg_active_bg = if theme.dark {
        mix_hsla(theme.surface_subtle, theme.fg, 0.11)
    } else {
        theme.surface_elevated
    };

    let mut seg_bar = view()
        .w_full()
        .h(px(32.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(seg_track_bg)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .gap(px(2.0));

    for preset in PAIRING_DEFAULT_PRESETS {
        let is_selected = preset == selected_preset;
        let label = if preset == BotPeerLinkPreset::ReviewBeforeSend {
            locale.tr_fmt(
                "{name} (Rec.)",
                "{name}（推荐）",
                "{name}（推薦）",
                &[("name", peer_link_preset_label(preset, locale).to_string())],
            )
        } else {
            peer_link_preset_label(preset, locale).to_string()
        };
        seg_bar = seg_bar.child(
            button()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .rounded(px(6.0))
                .bg(if is_selected {
                    seg_active_bg
                } else {
                    Hsla::transparent_black()
                })
                .hover(move |s| {
                    s.bg(if is_selected {
                        seg_active_bg
                    } else {
                        theme.surface_hover
                    })
                })
                .items_center()
                .justify_center()
                .on_press(move || sig.default_preset.set(preset))
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .font_weight(if is_selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_selected {
                            theme.fg
                        } else {
                            theme.fg_muted
                        })
                        .truncate(),
                ),
        );
    }

    let permission_section = view()
        .w_full()
        .gap(px(6.0))
        .child(
            text(locale.tr(
                "Default permission for this peer",
                "对此互联对象的默认权限",
                "對此互聯對象的預設權限",
            ))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_secondary),
        )
        .child(seg_bar)
        .child(
            text(peer_link_preset_description(selected_preset, locale))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );

    let left_card = view()
        .flex_1()
        .min_w(px(0.0))
        .p(px(18.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(14.0))
        .child(link_section)
        .child(hairline_h(theme))
        .child(permission_section);

    // Right card: Nearby LAN discovery
    let mut lan_card = view()
        .w(px(252.0))
        .flex_shrink_0()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Nearby on LAN", "发现局域网设备", "發現區域網裝置"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    button()
                        .on_press(move || {
                            if !lan_scanning {
                                b_scan.send(BotSpaceCommand::RefreshLanNearbyColleagues);
                            }
                        })
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(theme.surface_hover))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            svg(icons::refresh_cw())
                                .size(px(11.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(if lan_scanning {
                                locale.tr("Scanning", "扫描中", "掃描中")
                            } else {
                                locale.tr("Refresh", "刷新", "重新整理")
                            })
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                        ),
                ),
        );

    if let Some(verify_code) = dlg.active_lan_verification_code.as_deref() {
        let peer_name = dlg
            .active_lan_peer_name
            .as_deref()
            .unwrap_or_else(|| locale.tr("Peer device", "对方设备", "對方裝置"));
        lan_card = lan_card.child(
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
                        "Waiting for {name} · Code",
                        "等待 {name} 同意 · 6 位核对码",
                        "等待 {name} 同意 · 6 位核對碼",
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
        lan_card = lan_card.child(
            text(if lan_scanning {
                locale.tr(
                    "Searching your local network for nearby Vibex instances.",
                    "正在局域网中搜索已开启 Bot 互联的设备。",
                    "正在區域網路中搜尋已開啟 Bot 互聯的裝置。",
                )
            } else {
                locale.tr(
                    "No nearby devices advertising on LAN right now. Ask the other person to open Bot Link, or paste their pairing link on the left.",
                    "暂未发现同局域网设备。可让对方打开「Bot 互联」窗口，或在左侧直接粘贴配对链接。",
                    "暫未發現同區域網裝置。可讓對方開啟「Bot 互聯」視窗，或在左側直接貼上配對連結。",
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
            lan_card = lan_card.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .gap(px(2.0))
                            .child(
                                text(nearby.display_name.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(origin_text)
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(
                        button()
                            .w_full()
                            .h(px(28.0))
                            .rounded(px(7.0))
                            .bg(if can_direct_connect {
                                theme.primary
                            } else {
                                theme.surface_subtle
                            })
                            .hover(move |s| {
                                s.bg(if can_direct_connect {
                                    theme.primary_hover
                                } else {
                                    theme.surface_hover
                                })
                            })
                            .items_center()
                            .justify_center()
                            .on_press(move || {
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
                                            "Ask {name} to share their one-time Bot Link pairing link and paste it on the left.",
                                            "请让 {name} 复制一次性 Bot 互联配对链接并粘贴到左侧连接。",
                                            "請讓 {name} 複製一次性 Bot 互聯配對連結並貼上到左側連線。",
                                            &[("name", peer_name.clone())],
                                        ),
                                    });
                                }
                            })
                            .child(
                                text(if connect_busy {
                                    locale.tr("Connecting", "握手中", "握手中")
                                } else {
                                    locale.tr("Link now", "发起互联", "發起互聯")
                                })
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if can_direct_connect {
                                    theme.primary_fg
                                } else {
                                    theme.fg_secondary
                                }),
                            ),
                    ),
            );
        }
    }

    view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(16.0))
        .child(left_card)
        .child(lan_card)
}

/// Tab 2 (`已互联`): linked peer Bots management list (mirrors `Paired devices`),
/// including both bidirectional/outbound `RestrictedPeer` instances and passive
/// one-way inbound `PeerBotOnly` grants.
fn render_linked_peers_tab(
    linked_peers: &[&vibex_core::PeerInstanceSummary],
    inbound_links: &[vibex_core::InboundPeerLinkSummary],
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: ColleagueLinkDialogSignals,
) -> View {
    if linked_peers.is_empty() && inbound_links.is_empty() {
        return view()
            .w_full()
            .p(px(28.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(svg(icons::users()).size(px(22.0)).text_color(theme.fg_muted))
            .child(
                text(locale.tr(
                    "No linked Bots yet",
                    "暂未互联其他 Bot",
                    "暫未互聯其他 Bot",
                ))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
            )
            .child(
                text(locale.tr(
                    "Switch to Create invite to share your pairing link, or Connect to paste a link from another Vibex instance.",
                    "切换到「发起邀请」分享你的配对链接，或在「连接对方」粘贴对方发来的链接建立互联。",
                    "切換到「發起邀請」分享你的配對連結，或在「連線對方」貼上對方發來的連結建立互聯。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .child(
                button()
                    .mt(px(4.0))
                    .h(px(32.0))
                    .px(px(14.0))
                    .rounded(px(8.0))
                    .bg(theme.primary)
                    .hover(move |s| s.bg(theme.primary_hover))
                    .items_center()
                    .justify_center()
                    .on_press(move || sig.active_tab.set(1))
                    .child(
                        text(locale.tr("Connect to a peer", "去连接对方", "去連線對方"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary_fg),
                    ),
            );
    }

    let mut list = view()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .flex_col();

    for (idx, peer) in linked_peers.iter().enumerate() {
        let b_disc = bridge.clone();
        let instance_id = peer.instance_id.clone();
        let status_color = if peer.online {
            theme.success
        } else {
            theme.fg_muted
        };
        let status_label = if peer.online {
            locale.tr("Online", "在线", "在線")
        } else {
            locale.tr("Offline", "离线", "離線")
        };
        let transport_label = peer_transport_label(peer.transport_kind, locale);
        let preset_label = peer_link_preset_label(peer.default_peer_link_preset, locale);

        if idx > 0 {
            list = list.child(hairline_h(theme));
        }
        list = list.child(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    view()
                                        .size(px(7.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(status_color),
                                )
                                .child(
                                    text(peer.display_name.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(badge_pill(
                                    transport_label,
                                    theme.surface_card,
                                    theme.fg_muted,
                                )),
                        )
                        .child(
                            text(format!(
                                "{status_label} · {}：{preset_label}",
                                locale.tr("Default permission", "默认权限", "預設權限")
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    button()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .hover(move |s| s.bg(with_alpha(theme.danger, 0.12)))
                        .items_center()
                        .justify_center()
                        .on_press(move || {
                            b_disc.send(BotSpaceCommand::DisconnectColleague {
                                instance_id: instance_id.clone(),
                            });
                        })
                        .child(
                            text(locale.tr("Disconnect", "断开互联", "斷開互聯"))
                                .text_size(px(12.0))
                                .text_color(theme.danger),
                        ),
                ),
        );
    }

    for (in_idx, inbound) in inbound_links.iter().enumerate() {
        let b_revoke = bridge.clone();
        let dev_id = inbound.device_id.clone();
        let status_color = if inbound.online {
            theme.success
        } else {
            theme.fg_muted
        };
        let status_label = if inbound.online {
            locale.tr("Connected", "已连接", "已連線")
        } else {
            locale.tr("Paired", "已授权", "已授權")
        };
        if !linked_peers.is_empty() || in_idx > 0 {
            list = list.child(hairline_h(theme));
        }
        list = list.child(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    view()
                                        .size(px(7.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(status_color),
                                )
                                .child(
                                    text(inbound.display_name.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(badge_pill(
                                    locale.tr("Inbound", "单向来访", "單向來訪"),
                                    theme.surface_card,
                                    theme.fg_muted,
                                )),
                        )
                        .child(
                            text(format!(
                                "{status_label} · {}",
                                locale.tr(
                                    "Peer connected via your invite link",
                                    "对方通过你的邀请链接连入本机",
                                    "對方透過你的邀請連結連入本機",
                                )
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    button()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .hover(move |s| s.bg(with_alpha(theme.danger, 0.12)))
                        .items_center()
                        .justify_center()
                        .on_press(move || {
                            b_revoke.send(BotSpaceCommand::RevokeInboundPeerLink {
                                device_id: dev_id.clone(),
                            });
                        })
                        .child(
                            text(locale.tr("Revoke", "撤销授权", "撤銷授權"))
                                .text_size(px(12.0))
                                .text_color(theme.danger),
                        ),
                ),
        );
    }

    list
}

/// Dedicated human-to-peer-Bot direct chat surface (`BotSpaceViewTarget::PeerBot`).
/// Allows the user to ask a linked external Bot directly without routing through
/// a local Bot, while preserving the peer owner's 4-tier permission policy and
/// isolated `PeerConsult` execution boundary.
pub fn render_peer_bot_direct_chat(
    snap: &BotSpaceSnapshot,
    instance_id: &str,
    remote_bot_id: &vibex_core::BotId,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    draft_sig: Signal<String>,
) -> View {
    let locale = snap.locale;
    let peer = snap
        .peer_instances
        .iter()
        .find(|p| p.instance_id == instance_id);
    let peer_name = peer
        .map(|p| p.display_name.clone())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| instance_id.to_string());
    let peer_online = peer.is_some_and(|p| p.online);

    let remote_bot = snap
        .remote_peer_bots
        .get(instance_id)
        .and_then(|bots| bots.iter().find(|b| &b.bot_id == remote_bot_id));
    let bot_name = remote_bot
        .map(|b| b.name.clone())
        .unwrap_or_else(|| remote_bot_id.as_str().to_string());
    let remote_avatar = crate::avatar::resolve_peer_bot_avatar(
        &format!("peer:{instance_id}:{}", remote_bot_id.as_str()),
        remote_bot,
    );
    let bot_desc = crate::controls::resolved_peer_bot_description(
        remote_bot.map(|b| b.description.as_str()).unwrap_or(""),
        &bot_name,
        &remote_avatar,
        locale,
    );

    let has_messages = !snap.peer_direct_messages.is_empty();
    let sending = snap.peer_direct_sending;

    let b_clear = bridge.clone();
    let clear_iid = instance_id.to_string();
    let clear_bid = remote_bot_id.clone();

    let mut header = view()
        .w_full()
        .px(px(20.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(crate::avatar::bot_avatar_circle(
                    &remote_avatar,
                    vibex_core::BotExpressionState::Idle,
                    32.0,
                    theme.dark,
                    false,
                ))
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
                                    text(bot_name.clone())
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(badge_pill(
                                    locale.tr("Peer direct chat", "外部互联直聊", "外部互聯直聊"),
                                    with_alpha(theme.primary, 0.13),
                                    theme.primary,
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(view().size(px(6.0)).rounded_full().bg(if peer_online {
                                    theme.success
                                } else {
                                    theme.fg_muted
                                }))
                                .child(
                                    text(format!(
                                        "{} · {}",
                                        locale.tr_fmt(
                                            "From {peer}",
                                            "来自 {peer}",
                                            "來自 {peer}",
                                            &[("peer", peer_name.clone())],
                                        ),
                                        if peer_online {
                                            locale.tr("Online", "在线", "在線")
                                        } else {
                                            locale.tr("Offline", "离线", "離線")
                                        }
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                                ),
                        ),
                ),
        );

    if has_messages {
        header = header.child(
            button()
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .on_press(move || {
                    b_clear.send(BotSpaceCommand::ClearPeerDirectChat {
                        instance_id: clear_iid.clone(),
                        bot_id: clear_bid.clone(),
                    });
                })
                .child(
                    svg(icons::trash())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr("Clear", "清空记录", "清空記錄"))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    let timeline_body: AnyElement = if !has_messages {
        view()
            .w_full()
            .flex_1()
            .px(px(24.0))
            .py(px(40.0))
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(crate::avatar::bot_avatar_circle(
                &remote_avatar,
                vibex_core::BotExpressionState::Idle,
                56.0,
                theme.dark,
                false,
            ))
            .child(
                text(bot_name.clone())
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            )
            .child(
                text(bot_desc)
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted)
                    .text_center(),
            )
            .child(
                view()
                    .max_w(px(440.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .child(
                        text(locale.tr(
                            "Direct read-only chat with this linked external Bot. Your questions are sent straight to it and follow its owner's Bot Link permission policy.",
                            "这是你与该外部互联 Bot 的独立直聊会话。消息会直接发给对方 Bot，并遵循对方主人的互联权限（只传话 / 先审后发 / 信任互联）。",
                            "這是你與該外部互聯 Bot 的獨立直聊會話。訊息會直接發給對方 Bot，並遵循對方主人的互聯權限（只傳話 / 先審後發 / 信任互聯）。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .text_center(),
                    ),
            )
            .into_element()
    } else {
        let mut msg_list = view()
            .w_full()
            .max_w(px(760.0))
            .px(px(24.0))
            .py(px(18.0))
            .gap(px(16.0));
        for msg in &snap.peer_direct_messages {
            let (badge_label, badge_tone) =
                peer_collaboration_phase_badge(msg.phase, 1, 1, &peer_name, locale);
            let (badge_bg, badge_fg) = phase_tone_colors(badge_tone, theme);

            // User prompt bubble (right aligned)
            msg_list = msg_list.child(
                view().w_full().flex_row().justify_end().child(
                    view()
                        .max_w(relative(0.76))
                        .px(px(13.0))
                        .py(px(9.0))
                        .rounded(px(14.0))
                        .bg(theme.primary)
                        .child(
                            text(msg.prompt_text.clone())
                                .text_size(px(13.0))
                                .text_color(theme.primary_fg),
                        ),
                ),
            );

            // Remote Bot reply / live status bubble (left aligned)
            let mut reply_card = view()
                .max_w(relative(0.80))
                .px(px(13.0))
                .py(px(10.0))
                .rounded(px(14.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .gap(px(6.0));

            if let Some(reply) = msg
                .reply_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                reply_card = reply_card.child(
                    text(reply.to_string())
                        .text_size(px(13.0))
                        .text_color(theme.fg),
                );
            } else {
                reply_card = reply_card.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(badge_pill(badge_label, badge_bg, badge_fg)),
                );
                if let Some(err) = msg
                    .error_text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    reply_card = reply_card.child(
                        text(err.to_string())
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                    );
                }
            }

            msg_list = msg_list.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .gap(px(9.0))
                    .child(crate::avatar::bot_avatar_circle(
                        &remote_avatar,
                        if msg.phase.is_terminal() {
                            vibex_core::BotExpressionState::Idle
                        } else {
                            vibex_core::BotExpressionState::Working
                        },
                        28.0,
                        theme.dark,
                        !msg.phase.is_terminal(),
                    ))
                    .child(reply_card),
            );
        }

        scroll()
            .w_full()
            .flex_1()
            .child(view().w_full().items_center().child(msg_list))
            .into_element()
    };

    let b_submit = bridge.clone();
    let b_btn = bridge.clone();
    let send_iid_sub = instance_id.to_string();
    let send_bid_sub = remote_bot_id.clone();
    let send_name_sub = bot_name.clone();
    let send_iid_btn = instance_id.to_string();
    let send_bid_btn = remote_bot_id.clone();
    let send_name_btn = bot_name.clone();

    let placeholder = if peer_online {
        locale.tr_fmt(
            "Ask {bot} directly",
            "直接向 {bot} 提问",
            "直接向 {bot} 提問",
            &[("bot", bot_name.clone())],
        )
    } else {
        locale
            .tr(
                "Peer instance is currently offline",
                "对方实例当前离线，暂无法发送",
                "對方實例目前離線，暫無法傳送",
            )
            .to_string()
    };

    let composer = view()
        .w_full()
        .px(px(20.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(theme.border_subtle)
        .items_center()
        .child(
            view()
                .w_full()
                .max_w(px(760.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(38.0))
                        .px(px(12.0))
                        .rounded(px(10.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border)
                        .justify_center()
                        .child(
                            input()
                                .w_full()
                                .min_w(px(0.0))
                                .value(move || draft_sig.get())
                                .placeholder(placeholder)
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| draft_sig.set(v.to_string()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_string();
                                    if peer_online && !sending && !trimmed.is_empty() {
                                        draft_sig.set(String::new());
                                        b_submit.send(BotSpaceCommand::SendPeerDirectMessage {
                                            instance_id: send_iid_sub.clone(),
                                            bot_id: send_bid_sub.clone(),
                                            remote_bot_name: send_name_sub.clone(),
                                            text: trimmed,
                                        });
                                    }
                                }),
                        ),
                )
                .child(
                    button()
                        .disabled(!peer_online || sending)
                        .on_press(move || {
                            let trimmed = draft_sig.get_untracked().trim().to_string();
                            if peer_online && !sending && !trimmed.is_empty() {
                                draft_sig.set(String::new());
                                b_btn.send(BotSpaceCommand::SendPeerDirectMessage {
                                    instance_id: send_iid_btn.clone(),
                                    bot_id: send_bid_btn.clone(),
                                    remote_bot_name: send_name_btn.clone(),
                                    text: trimmed,
                                });
                            }
                        })
                        .h(px(38.0))
                        .px(px(16.0))
                        .rounded(px(10.0))
                        .bg(if peer_online && !sending {
                            theme.primary
                        } else {
                            theme.surface_subtle
                        })
                        .hover(move |s| {
                            if peer_online && !sending {
                                s.bg(theme.primary_hover)
                            } else {
                                s
                            }
                        })
                        .items_center()
                        .justify_center()
                        .child(
                            text(if sending {
                                locale.tr("Sending", "发送中", "傳送中")
                            } else {
                                locale.tr("Send", "发送", "傳送")
                            })
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if peer_online && !sending {
                                theme.primary_fg
                            } else {
                                theme.fg_muted
                            }),
                        ),
                ),
        );

    view()
        .size_full()
        .flex_col()
        .bg(theme.canvas_bg)
        .child(header)
        .child(timeline_body)
        .child(composer)
}

fn render_security_scope_note(locale: BotSpaceLocale, theme: SpaceTheme) -> View {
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
                "Grants restricted Bot Link access only. Local files, terminal, and your private chats remain isolated.",
                "仅授权受限 Bot 互联权限，不开放本地文件、终端或私人会话读取权限。",
                "僅授權受限 Bot 互聯權限，不開放本機檔案、終端或私人會話讀取權限。",
            ))
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        )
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
