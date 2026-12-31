//! Native Shell (`nsh`) Remote Device Pairing & Paired Devices surface.
//!
//! 100% borderless tonal design featuring a GPU-accelerated NSH Canvas QR
//! renderer (integer-pixel-aligned modules with a 4-module quiet zone), live
//! countdown progress, unified connection method list, transport & permission
//! segmented selectors, LAN 6-digit verification tiles, compact hairline-divided
//! paired device management, content-adaptive height reporting, and inline
//! borderless confirmation sheets (zero nested GPUI dialogs).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures_util::StreamExt as _;
use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_nsh_ui::HoverHighlightState;

use crate::{
    controls::{
        SegmentOption, danger_btn, empty_state, ghost_btn, icon_badge, icon_btn, pagination_bar,
        primary_btn, secondary_btn, segmented_control, status_pill, tonal_banner, tonal_card,
        tonal_switch, tonal_tile, tonal_tooltip,
    },
    icons,
    theme::{
        TopbarAppearance, TopbarLocale, TopbarTheme, TopbarThemePalette, apply_ui_font, mix_hsla,
        with_alpha,
    },
};

/// Semantic accent tone for connection methods, devices, and pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PairingTone {
    #[default]
    Muted,
    Primary,
    Success,
    Warning,
    Danger,
}

impl PairingTone {
    pub fn color(self, theme: TopbarTheme) -> Hsla {
        match self {
            Self::Muted => theme.fg_muted,
            Self::Primary => theme.primary,
            Self::Success => theme.success,
            Self::Warning => theme.warning,
            Self::Danger => theme.danger,
        }
    }
}

/// Active top-level page inside the Mobile Pairing modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobilePairingPage {
    #[default]
    Setup,
    Pairing,
    Devices,
}

/// Connection entry identifiers mirrored from `remote_access_pairing.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobileConnectionEntryKind {
    #[default]
    OfficialRelay,
    LocalNetwork,
    TailscaleServe,
    Direct,
    SelfHostedRelay,
}

/// Pairing permission level (mirrors `RemoteDevicePermissionLevel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobilePairingPermission {
    #[default]
    ReadOnly,
    ApproveOnly,
    FullControl,
}

impl MobilePairingPermission {
    pub fn index(self) -> usize {
        match self {
            Self::ReadOnly => 0,
            Self::ApproveOnly => 1,
            Self::FullControl => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            0 => Self::ReadOnly,
            1 => Self::ApproveOnly,
            _ => Self::FullControl,
        }
    }
}

/// Pure, GPUI-free integer-pixel QR code matrix painted natively on NSH Canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCodeMatrix {
    pub modules: usize,
    pub quiet_zone: usize,
    pub module_scale: usize,
    pub size_px: u32,
    pub dark: Arc<[bool]>,
}

/// One connection method row in the Setup master list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionEntryItem {
    pub kind: MobileConnectionEntryKind,
    pub name: String,
    pub description: String,
    pub status_label: String,
    pub status_tone: PairingTone,
    pub recommended: bool,
    pub unavailable: bool,
    pub unavailable_pill: Option<String>,
    pub advanced: bool,
    pub enabled: bool,
    pub ready: bool,
    pub can_repair: bool,
    pub recovery_label: Option<String>,
    pub confirm_port: Option<u16>,
    pub origin_value: Option<String>,
    pub origin_placeholder: Option<String>,
    pub detail_note: Option<String>,
    pub error_message: Option<String>,
}

/// One selectable transport entry inside an active QR pairing offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOfferTransportOption {
    pub index: usize,
    pub label: String,
}

/// Active QR pairing offer projected to NSH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOfferSnapshot {
    pub qr: Option<QrCodeMatrix>,
    pub transport_options: Vec<PairingOfferTransportOption>,
    pub selected_transport_index: usize,
    pub permission: MobilePairingPermission,
    pub remaining_seconds: u64,
    pub total_seconds: u64,
    pub countdown_label: String,
    pub claimed: bool,
    pub expired: bool,
    pub canceled: bool,
    pub can_copy_link: bool,
    pub can_regenerate: bool,
}

/// One pending LAN pairing request waiting for user approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanPairingRequestItem {
    pub request_id: String,
    pub device_name: String,
    pub platform: Option<String>,
    pub remote_addr: Option<String>,
}

/// Active LAN or Zero-Config LAN pairing window projected to NSH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanPairingWindowSnapshot {
    pub zero_config: bool,
    pub verification_code: String,
    pub remaining_seconds: u64,
    pub total_seconds: u64,
    pub countdown_label: String,
    pub permission: MobilePairingPermission,
    pub requests: Vec<LanPairingRequestItem>,
    pub expired: bool,
}

/// Classified device form factor for a paired client row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PairedDeviceKind {
    #[default]
    Phone,
    Desktop,
    Terminal,
}

impl PairedDeviceKind {
    /// Classifies a paired device from live Android virtual-screen capability
    /// and its display name. A live `vscreen_supported` signal always
    /// identifies a phone even if the user renamed it.
    pub fn classify(display_name: &str, vscreen_supported: bool) -> Self {
        if vscreen_supported {
            return Self::Phone;
        }
        let lower = display_name.to_ascii_lowercase();
        let has_token = |needle: &str| {
            lower
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|tok| tok == needle)
        };
        if lower.contains("terminal")
            || display_name.contains("终端")
            || display_name.contains("終端")
            || has_token("tui")
            || has_token("cli")
        {
            Self::Terminal
        } else if lower.contains("desktop")
            || lower.contains("macbook")
            || lower.contains("imac")
            || lower.contains("macos")
            || lower.contains("windows")
            || lower.contains("linux")
            || lower.contains("laptop")
            || lower.contains("workstation")
            || display_name.contains("桌面")
            || has_token("mac")
            || has_token("pc")
        {
            Self::Desktop
        } else {
            Self::Phone
        }
    }
}

/// One paired device row on the Devices page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDeviceItem {
    pub device_id: String,
    pub name: String,
    pub device_kind: PairedDeviceKind,
    pub permission_label: String,
    pub status_label: String,
    pub status_tone: PairingTone,
    pub activity_label: String,
    pub online: bool,
    pub revoked: bool,
    pub phone_control_present: bool,
    pub phone_control_allowed: bool,
    pub phone_vscreen_pill: Option<(String, PairingTone)>,
    pub mutation_busy: bool,
}

/// Complete immutable snapshot pushed from `RemoteAccessPairing` to `MobilePairingRoot`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MobilePairingSnapshot {
    pub revision: u64,
    pub locale: TopbarLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<TopbarThemePalette>,
    pub appearance: TopbarAppearance,
    pub page: MobilePairingPage,
    pub overall_status_label: String,
    pub overall_status_tone: PairingTone,
    pub loading: bool,
    pub busy: bool,
    pub error_message: Option<String>,
    pub selected_entry: MobileConnectionEntryKind,
    pub permission: MobilePairingPermission,
    pub entries: Vec<ConnectionEntryItem>,
    pub any_remote_enabled: bool,
    pub can_start_pairing: bool,
    pub active_offer: Option<PairingOfferSnapshot>,
    pub active_lan_window: Option<LanPairingWindowSnapshot>,
    pub tailscale_port_prompt: Option<u16>,
    pub devices: Vec<PairedDeviceItem>,
    pub devices_loading: bool,
    pub total_device_count: usize,
    pub online_device_count: usize,
    pub device_page: usize,
    pub device_total_pages: usize,
    pub device_summary: String,
    pub remote_target_label: Option<String>,
    pub active_transport_entries: Vec<MobileConnectionEntryKind>,
}

/// Commands emitted from `MobilePairingRoot` back to `RemoteAccessPairing`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobilePairingCommand {
    OpenDocs,
    Close,
    SelectPage(MobilePairingPage),
    SelectEntry(MobileConnectionEntryKind),
    SetPermission(MobilePairingPermission),
    EnableMethod {
        entry: MobileConnectionEntryKind,
        origin: Option<String>,
    },
    ConfirmTailscalePort(u16),
    DismissTailscalePortPrompt,
    DisableMethod(MobileConnectionEntryKind),
    RepairMethod(MobileConnectionEntryKind),
    DisableAll,
    StartPairing,
    SelectOfferTransport(usize),
    CopyPairingLink,
    RegenerateOffer,
    CancelOffer,
    DismissOffer,
    CancelLanWindow {
        zero_config: bool,
    },
    ApproveLanRequest {
        zero_config: bool,
        request_id: String,
    },
    RejectLanRequest {
        zero_config: bool,
        request_id: String,
    },
    RefreshDevices,
    SelectDevicePage(usize),
    SetPhoneControlAllowed {
        device_id: String,
        allowed: bool,
    },
    RenameDevice {
        device_id: String,
        name: String,
    },
    RevokeDevice(String),
    RestoreDevice(String),
    DeleteDevice(String),
    ReportContentHeight {
        page: MobilePairingPage,
        height_px: u16,
    },
}

/// Typed bidirectional bridge between GPUI and `MobilePairingRoot`.
pub struct MobilePairingBridge {
    latest: Mutex<MobilePairingSnapshot>,
    subscribers: Mutex<Vec<UnboundedSender<MobilePairingSnapshot>>>,
    command_tx: UnboundedSender<MobilePairingCommand>,
    reduced_motion: AtomicBool,
}

impl MobilePairingBridge {
    pub fn new(
        initial: MobilePairingSnapshot,
    ) -> (Arc<Self>, UnboundedReceiver<MobilePairingCommand>) {
        let (command_tx, command_rx) = mpsc::unbounded();
        let reduced = initial.appearance.reduced_motion;
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            subscribers: Mutex::new(Vec::new()),
            command_tx,
            reduced_motion: AtomicBool::new(reduced),
        });
        (bridge, command_rx)
    }

    pub fn latest_snapshot(&self) -> MobilePairingSnapshot {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: MobilePairingSnapshot) {
        self.reduced_motion
            .store(snapshot.appearance.reduced_motion, Ordering::Relaxed);
        *self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot.clone();
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<MobilePairingSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    pub fn send(&self, cmd: MobilePairingCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PairingConfirmModal {
    None,
    DisableAll,
    DisableMethodRisky {
        entry: MobileConnectionEntryKind,
        name: String,
    },
    TailscalePort(u16),
    RenameDevice {
        device_id: String,
    },
    RevokeDevice {
        device_id: String,
        name: String,
    },
    RestoreDevice {
        device_id: String,
        name: String,
    },
    DeleteDevice {
        device_id: String,
        name: String,
        revoked: bool,
    },
}

fn use_pairing_bridge() -> (Arc<MobilePairingBridge>, Signal<MobilePairingSnapshot>) {
    let bridge: Arc<MobilePairingBridge> = engine_context::<Arc<MobilePairingBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| MobilePairingBridge::new(MobilePairingSnapshot::default()).0);

    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    (bridge, snapshot)
}

/// Root NSH component mounted inside the desktop device pairing modal.
#[component]
pub fn MobilePairingRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_pairing_bridge();

    let viewport_width = signal(760.0_f32);
    let header_height = signal(0.0_f32);
    let nav_height = signal(0.0_f32);
    let body_height = signal(0.0_f32);
    let last_reported_height = signal(Option::<(MobilePairingPage, u16)>::None);
    let direct_origin_draft = signal(String::new());
    let relay_origin_draft = signal(String::new());
    let origins_seeded = signal(false);
    let copied_link = signal(false);
    let confirm_modal = signal(PairingConfirmModal::None);
    let rename_draft = signal(String::new());

    // Seed origin input drafts from initial snapshot when available.
    effect(move || {
        let snap = snapshot.get();
        if !origins_seeded.get_untracked() && !snap.entries.is_empty() {
            for e in &snap.entries {
                if let Some(val) = e.origin_value.as_ref() {
                    match e.kind {
                        MobileConnectionEntryKind::Direct => direct_origin_draft.set(val.clone()),
                        MobileConnectionEntryKind::SelfHostedRelay => {
                            relay_origin_draft.set(val.clone())
                        }
                        _ => {}
                    }
                }
            }
            origins_seeded.set(true);
        }
        // Reset copied badge whenever offer disappears.
        if snap.active_offer.is_none() && copied_link.get_untracked() {
            copied_link.set(false);
        }
    });

    // Report intrinsic content height back to the GPUI dialog host so the
    // dialog resizes snugly to its active page instead of leaving blank space.
    let b_height = bridge.clone();
    effect(move || {
        let snap = snapshot.get();
        let hh = header_height.get();
        let nh = nav_height.get();
        let bh = body_height.get();
        let modal_open = confirm_modal.get() != PairingConfirmModal::None
            || snap.tailscale_port_prompt.is_some();

        if hh <= 0.0 || bh <= 0.0 {
            return;
        }

        let mut total = (hh + 1.0 + nh + bh).ceil();
        if modal_open {
            total = total.max(360.0);
        }
        let height_px = total.clamp(220.0, 1200.0) as u16;

        let should_emit = match last_reported_height.get_untracked() {
            Some((prev_page, prev_h)) => {
                prev_page != snap.page || (prev_h as i32 - height_px as i32).abs() >= 2
            }
            None => true,
        };
        if should_emit {
            last_reported_height.set(Some((snap.page, height_px)));
            b_height.send(MobilePairingCommand::ReportContentHeight {
                page: snap.page,
                height_px,
            });
        }
    });

    let b_esc = bridge.clone();
    on_key("Escape", move |_| {
        if confirm_modal.get_untracked() != PairingConfirmModal::None {
            confirm_modal.set(PairingConfirmModal::None);
            return;
        }
        let snap = snapshot.get_untracked();
        if snap.tailscale_port_prompt.is_some() {
            b_esc.send(MobilePairingCommand::DismissTailscalePortPrompt);
            return;
        }
        b_esc.send(MobilePairingCommand::Close);
    });

    let setup_hover = HoverHighlightState::new();
    let b_render = bridge.clone();
    let body_content = dynamic(move || {
        let snap = snapshot.get();
        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
        let locale = snap.locale;
        let vw = viewport_width.get();
        let wide_header = vw >= 600.0;

        let has_active_pairing = snap.active_offer.is_some() || snap.active_lan_window.is_some();
        let active_tab = match snap.page {
            MobilePairingPage::Devices => 1,
            MobilePairingPage::Setup | MobilePairingPage::Pairing => 0,
        };
        let device_badge = (snap.total_device_count > 0).then(|| {
            if snap.online_device_count > 0 {
                format!("{}/{}", snap.online_device_count, snap.total_device_count)
            } else {
                snap.total_device_count.to_string()
            }
        });

        let make_page_tabs = |full_width: bool, height: f32| {
            let b_tab = b_render.clone();
            segmented_control(
                vec![
                    SegmentOption {
                        label: locale.tr("Connect", "连接配对", "連接配對").to_string(),
                        badge: None,
                        icon: Some(icons::qr_code()),
                    },
                    SegmentOption {
                        label: locale
                            .tr("Paired devices", "已配对设备", "已配對裝置")
                            .to_string(),
                        badge: device_badge.clone(),
                        icon: Some(icons::devices()),
                    },
                ],
                active_tab,
                false,
                full_width,
                false,
                height,
                theme,
                move |idx| {
                    let target = if idx == 1 {
                        MobilePairingPage::Devices
                    } else if has_active_pairing {
                        MobilePairingPage::Pairing
                    } else {
                        MobilePairingPage::Setup
                    };
                    b_tab.send(MobilePairingCommand::SelectPage(target));
                },
            )
        };

        // Top chrome header bar
        let b_docs = b_render.clone();
        let b_close = b_render.clone();
        let docs_tip = locale.tr(
            "Remote pairing documentation",
            "远程配对文档",
            "遠端配對文件",
        );
        let close_tip = locale.tr("Close", "关闭", "關閉");

        let overall_color = snap.overall_status_tone.color(theme);
        let overall_text_color = match snap.overall_status_tone {
            PairingTone::Warning | PairingTone::Danger => overall_color,
            _ => theme.fg_muted,
        };

        let mut header_left = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w(px(0.0))
            .child(
                svg(icons::devices())
                    .size(px(16.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_secondary),
            )
            .child(
                text(locale.tr("Connect a device", "连接设备", "連接裝置"))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(
                icon_btn(
                    icons::help_circle(),
                    22.0,
                    13.5,
                    theme.fg_muted,
                    None,
                    false,
                    theme,
                    move || b_docs.send(MobilePairingCommand::OpenDocs),
                )
                .tooltip(tonal_tooltip(docs_tip, theme)),
            );

        if !snap.overall_status_label.trim().is_empty() {
            header_left = header_left.child(hairline_v(12.0, theme)).child(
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
                            .bg(overall_color),
                    )
                    .child(
                        text(snap.overall_status_label.clone())
                            .text_size(px(11.5))
                            .text_color(overall_text_color)
                            .truncate(),
                    ),
            );
        }

        let mut header_right = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0();
        if wide_header {
            header_right = header_right.child(make_page_tabs(false, 30.0));
        }
        header_right = header_right.child(
            icon_btn(
                icons::x_mark(),
                28.0,
                15.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_close.send(MobilePairingCommand::Close),
            )
            .tooltip(tonal_tooltip(close_tip, theme)),
        );

        let header = view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .py(px(12.0))
            .on_layout(move |b: &Bounds<Points>| {
                let h = b.size.height.0;
                if (header_height.get_untracked() - h).abs() > 0.5 {
                    header_height.set(h);
                }
            })
            .child(header_left)
            .child(header_right);

        // Optional contextual strip (narrow-mode tabs, remote scope banner, resume pairing banner, error banner)
        let show_resume = has_active_pairing && snap.page != MobilePairingPage::Pairing;
        let remote_target = snap
            .remote_target_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let error_text = snap
            .error_message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let has_nav_content =
            !wide_header || remote_target.is_some() || show_resume || error_text.is_some();

        let mut nav_band =
            view()
                .flex_col()
                .w_full()
                .flex_shrink_0()
                .on_layout(move |b: &Bounds<Points>| {
                    let h = b.size.height.0;
                    if (nav_height.get_untracked() - h).abs() > 0.5 {
                        nav_height.set(h);
                    }
                });

        if has_nav_content {
            nav_band = nav_band.px(px(20.0)).pt(px(10.0)).pb(px(2.0)).gap(px(8.0));

            if !wide_header {
                nav_band = nav_band.child(make_page_tabs(true, 32.0));
            }

            if let Some(target_name) = remote_target {
                let scope_msg = match locale {
                    TopbarLocale::ZhCn => format!(
                        "正在管理远程实例「{target_name}」— 此处配置作用于该远程主机，不会修改本机设置。"
                    ),
                    TopbarLocale::ZhTw => format!(
                        "正在管理遠端實例「{target_name}」— 此處設定作用於該遠端主機，不會修改本機設定。"
                    ),
                    _ => format!(
                        "Managing remote instance \"{target_name}\" — Changes apply to this remote host, not your local machine."
                    ),
                };
                nav_band = nav_band.child(tonal_banner(
                    icons::globe(),
                    theme.primary,
                    scope_msg,
                    None,
                    theme,
                    None,
                ));
            }

            if show_resume {
                let b_resume = b_render.clone();
                let countdown = snap
                    .active_offer
                    .as_ref()
                    .map(|o| o.countdown_label.clone())
                    .or_else(|| {
                        snap.active_lan_window
                            .as_ref()
                            .map(|w| w.countdown_label.clone())
                    })
                    .unwrap_or_default();
                let label = if countdown.is_empty() {
                    locale
                        .tr(
                            "Pairing session active",
                            "配对会话进行中",
                            "配對工作階段進行中",
                        )
                        .to_string()
                } else {
                    format!(
                        "{} · {countdown}",
                        locale.tr(
                            "Pairing session active",
                            "配对会话进行中",
                            "配對工作階段進行中"
                        )
                    )
                };
                nav_band = nav_band.child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .w_full()
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(9.0))
                        .bg(theme.tinted_plate(theme.primary))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(view().size(px(6.5)).rounded_full().bg(theme.primary))
                                .child(
                                    text(label)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(primary_btn(
                            locale.tr("Return to pairing", "返回配对", "返回配對"),
                            None,
                            false,
                            26.0,
                            theme,
                            move || {
                                b_resume.send(MobilePairingCommand::SelectPage(
                                    MobilePairingPage::Pairing,
                                ))
                            },
                        )),
                );
            }

            if let Some(err) = error_text {
                nav_band = nav_band.child(tonal_banner(
                    icons::alert_triangle(),
                    theme.danger,
                    err.to_string(),
                    None,
                    theme,
                    None,
                ));
            }
        }

        // Page body
        let page_view = match snap.page {
            MobilePairingPage::Setup => {
                setup_hover.clear_layouts();
                setup_hover
                    .set_suppressed(setup_hover.hovered_row() == Some(snap.selected_entry as u32));
                render_setup_page(
                    &snap,
                    vw,
                    theme,
                    setup_hover,
                    direct_origin_draft,
                    relay_origin_draft,
                    confirm_modal,
                    b_render.clone(),
                )
            }
            MobilePairingPage::Pairing => {
                setup_hover.reset();
                render_pairing_page(&snap, vw, theme, copied_link, b_render.clone())
            }
            MobilePairingPage::Devices => {
                setup_hover.reset();
                render_devices_page(
                    &snap,
                    vw,
                    theme,
                    confirm_modal,
                    rename_draft,
                    b_render.clone(),
                )
            }
        };

        let page_container = view()
            .flex_col()
            .w_full()
            .px(px(20.0))
            .pt(px(14.0))
            .pb(px(18.0))
            .on_layout(move |b: &Bounds<Points>| {
                let h = b.size.height.0;
                if (body_height.get_untracked() - h).abs() > 0.5 {
                    body_height.set(h);
                }
            })
            .child(page_view);

        let shell = view()
            .relative()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.shell_bg())
            .child(header)
            .child(hairline_h(theme))
            .child(nav_band)
            .child(
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .smooth_wheel(true)
                    .child(page_container),
            );

        apply_ui_font(shell, &snap.appearance).into_element()
    });

    // Keep confirmation / rename modals outside `body_content` and keyed ONLY
    // on modal identity + theme/locale so background pairing/heartbeat snapshot
    // updates never tear down the modal, replay `modal_scrim`'s entrance
    // animation, or drop text input focus.
    let modal_chrome_memo = computed(move || {
        snapshot.with(|snap| {
            (
                snap.tailscale_port_prompt,
                snap.theme_palette,
                snap.dark_mode,
                snap.locale,
                snap.appearance.clone(),
            )
        })
    });
    let b_modal = bridge;
    let modal_layer = dynamic(move || {
        let (tailscale_port_prompt, theme_palette, dark_mode, locale, appearance) =
            modal_chrome_memo.get();
        let active_modal = confirm_modal.get();
        if tailscale_port_prompt.is_none() && active_modal == PairingConfirmModal::None {
            return view().size(px(0.0)).into_element();
        }
        let theme = TopbarTheme::from_optional(theme_palette, dark_mode);
        let overlay = if let Some(port) = tailscale_port_prompt {
            render_tailscale_port_overlay(port, locale, theme, b_modal.clone())
        } else {
            render_confirm_modal_overlay(
                &active_modal,
                locale,
                theme,
                confirm_modal,
                rename_draft,
                b_modal.clone(),
            )
        };
        apply_ui_font(overlay, &appearance).into_element()
    });

    view()
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (viewport_width.get_untracked() - w).abs() > 2.0 {
                viewport_width.set(w);
            }
        })
        .child(body_content)
        .child(modal_layer)
}

fn hairline_h(theme: TopbarTheme) -> View {
    let color = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.07 });
    view().w_full().h(px(1.0)).flex_shrink_0().bg(color)
}

fn hairline_v(height_px: f32, theme: TopbarTheme) -> View {
    let color = with_alpha(theme.fg, if theme.dark { 0.10 } else { 0.09 });
    view().w(px(1.0)).h(px(height_px)).flex_shrink_0().bg(color)
}

/// Low-emphasis destructive button: quiet muted text at rest, soft danger wash
/// and danger text only on hover so lists never look like pink warning blocks.
fn quiet_danger_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let hover_bg = theme.status_pill_bg(theme.danger);
    let rest_fg = theme.fg_muted;
    let danger_fg = theme.danger;

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(rgba(0x00000000))
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).text_color(danger_fg))
        .active(|s| s.opacity(0.82))
        .text_color(rest_fg);

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.0)).flex_shrink_0());
    }

    btn.child(
        text(label.into())
            .text_size(px(11.5))
            .font_weight(FontWeight::NORMAL)
            .truncate(),
    )
}

/// Compact destructive icon button: muted icon at rest, soft danger wash on hover.
fn quiet_danger_icon_btn(
    icon: ImageSrc,
    box_px: f32,
    icon_px: f32,
    disabled: bool,
    theme: TopbarTheme,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let hover_bg = theme.status_pill_bg(theme.danger);
    let rest_fg = theme.fg_muted;
    let danger_fg = theme.danger;

    button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(box_px))
        .flex_shrink_0()
        .rounded(px(7.0))
        .items_center()
        .justify_center()
        .bg(rgba(0x00000000))
        .text_color(rest_fg)
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).text_color(danger_fg))
        .active(|s| s.opacity(0.82))
        .child(svg(icon).size(px(icon_px)).flex_shrink_0())
}

fn device_kind_icon(kind: PairedDeviceKind) -> ImageSrc {
    match kind {
        PairedDeviceKind::Phone => icons::smartphone(),
        PairedDeviceKind::Desktop => icons::monitor(),
        PairedDeviceKind::Terminal => icons::terminal(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_setup_page(
    snap: &MobilePairingSnapshot,
    viewport_width: f32,
    theme: TopbarTheme,
    hover_highlight: HoverHighlightState,
    direct_origin_draft: Signal<String>,
    relay_origin_draft: Signal<String>,
    confirm_modal: Signal<PairingConfirmModal>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let two_col = viewport_width >= 580.0;

    // Unified flat left rail showing all connection methods together (no collapse).
    let mut left_rail = view()
        .relative()
        .flex_col()
        .gap(px(2.0))
        .flex_shrink_0()
        .on_mouse_leave(move |_: &MouseEvent| hover_highlight.leave())
        .child(hover_highlight.indicator(0.0, 9.0, theme.hover_row_bg()));
    left_rail = if two_col {
        left_rail.w(px(228.0))
    } else {
        left_rail.w_full()
    };

    for entry in &snap.entries {
        left_rail = left_rail.child(render_connection_entry_row(
            entry,
            entry.kind == snap.selected_entry,
            hover_highlight,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // Right pane: selected entry detail + permission + CTA
    let selected_item = snap
        .entries
        .iter()
        .find(|e| e.kind == snap.selected_entry)
        .or_else(|| snap.entries.first());

    let right_pane = if let Some(entry) = selected_item {
        render_setup_detail_pane(
            snap,
            entry,
            theme,
            direct_origin_draft,
            relay_origin_draft,
            confirm_modal,
            bridge,
        )
    } else {
        tonal_card(theme).p(px(20.0)).child(empty_state(
            icons::wifi(),
            locale.tr(
                "Loading connection methods",
                "正在加载连接方式",
                "正在載入連線方式",
            ),
            None,
            theme,
        ))
    };

    if two_col {
        view()
            .flex_row()
            .items_start()
            .gap(px(16.0))
            .w_full()
            .child(left_rail)
            .child(view().flex_1().min_w(px(0.0)).child(right_pane))
    } else {
        view()
            .flex_col()
            .gap(px(12.0))
            .w_full()
            .child(left_rail)
            .child(right_pane)
    }
}

fn connection_entry_icon(kind: MobileConnectionEntryKind) -> ImageSrc {
    match kind {
        MobileConnectionEntryKind::OfficialRelay => icons::cloud(),
        MobileConnectionEntryKind::LocalNetwork => icons::wifi(),
        MobileConnectionEntryKind::TailscaleServe => icons::shield_check(),
        MobileConnectionEntryKind::Direct => icons::globe(),
        MobileConnectionEntryKind::SelfHostedRelay => icons::server(),
    }
}

fn render_connection_entry_row(
    entry: &ConnectionEntryItem,
    selected: bool,
    hover_highlight: HoverHighlightState,
    locale: TopbarLocale,
    theme: TopbarTheme,
    bridge: Arc<MobilePairingBridge>,
) -> impl IntoElement {
    let kind = entry.kind;
    let disabled = entry.unavailable;
    let selected_bg = if theme.is_frosted_shell() {
        with_alpha(theme.fg, if theme.dark { 0.095 } else { 0.065 })
    } else if theme.dark {
        mix_hsla(theme.shell_bg(), theme.fg, 0.085)
    } else {
        theme.card_bg()
    };
    let base_bg = if selected {
        selected_bg
    } else {
        rgba(0x00000000).into()
    };
    let icon_fg = if selected {
        theme.primary
    } else {
        theme.fg_muted
    };

    let mut top_line = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .w_full()
        .min_w(px(0.0))
        .child(
            text(entry.name.clone())
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    theme.fg
                } else {
                    theme.fg_secondary
                })
                .truncate(),
        );

    if entry.recommended && !entry.unavailable {
        top_line = top_line.child(
            text(locale.tr("Recommended", "推荐", "推薦"))
                .flex_shrink_0()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.primary),
        );
    }

    let badge_label = entry
        .unavailable_pill
        .clone()
        .unwrap_or_else(|| entry.status_label.clone());
    let dot_color = if entry.unavailable {
        theme.danger
    } else {
        entry.status_tone.color(theme)
    };
    let status_text_color = if entry.unavailable {
        theme.danger
    } else {
        match entry.status_tone {
            PairingTone::Success | PairingTone::Warning | PairingTone::Danger => dot_color,
            _ => theme.fg_muted,
        }
    };

    let row_key = kind as u32;
    button()
        .disabled(disabled)
        .on_layout(move |bounds: &Bounds<Points>| {
            hover_highlight.record_row_layout(row_key, None, bounds);
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            if disabled {
                hover_highlight.leave();
            } else {
                hover_highlight.enter(row_key, selected);
            }
        })
        .on_press(move || {
            if !disabled {
                hover_highlight.suppress_at(row_key);
                bridge.send(MobilePairingCommand::SelectEntry(kind));
            }
        })
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(9.0))
        .bg(base_bg)
        .opacity(if disabled { 0.50 } else { 1.0 })
        .child(
            svg(connection_entry_icon(kind))
                .size(px(16.0))
                .flex_shrink_0()
                .text_color(icon_fg),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(top_line)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            view()
                                .size(px(5.5))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(dot_color),
                        )
                        .child(
                            text(badge_label)
                                .text_size(px(11.0))
                                .text_color(status_text_color)
                                .truncate(),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_setup_detail_pane(
    snap: &MobilePairingSnapshot,
    entry: &ConnectionEntryItem,
    theme: TopbarTheme,
    direct_origin_draft: Signal<String>,
    relay_origin_draft: Signal<String>,
    confirm_modal: Signal<PairingConfirmModal>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let kind = entry.kind;
    let is_lan = kind == MobileConnectionEntryKind::LocalNetwork;
    let uses_origin_input = matches!(
        kind,
        MobileConnectionEntryKind::Direct | MobileConnectionEntryKind::SelfHostedRelay
    );

    let mut card = tonal_card(theme).p(px(16.0)).gap(px(14.0));

    // Title + inline status + contextual method control (Enable / Repair / Disable)
    let status_text = entry
        .unavailable_pill
        .clone()
        .unwrap_or_else(|| entry.status_label.clone());
    let status_color = if entry.unavailable {
        theme.danger
    } else {
        entry.status_tone.color(theme)
    };

    let mut header_right = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    header_right = header_right.child(
        view()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .pr(px(2.0))
            .child(
                view()
                    .size(px(6.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(status_color),
            )
            .child(
                text(status_text)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(match entry.status_tone {
                        PairingTone::Muted if !entry.unavailable => theme.fg_muted,
                        _ => status_color,
                    }),
            ),
    );

    if !is_lan && !entry.unavailable {
        if !entry.enabled && !uses_origin_input {
            let b_en = bridge.clone();
            header_right = header_right.child(secondary_btn(
                locale.tr("Enable", "启用", "啟用"),
                Some(icons::power()),
                snap.busy,
                true,
                26.0,
                theme,
                move || {
                    b_en.send(MobilePairingCommand::EnableMethod {
                        entry: kind,
                        origin: None,
                    });
                },
            ));
        } else if entry.enabled {
            if entry.can_repair {
                let b_rep = bridge.clone();
                let label = entry
                    .recovery_label
                    .clone()
                    .unwrap_or_else(|| locale.tr("Repair", "修复", "修復").to_string());
                header_right = header_right.child(secondary_btn(
                    label,
                    Some(icons::refresh()),
                    snap.busy,
                    true,
                    26.0,
                    theme,
                    move || b_rep.send(MobilePairingCommand::RepairMethod(kind)),
                ));
            }
            let b_dis = bridge.clone();
            let risky_disable = snap.active_transport_entries.contains(&kind);
            let entry_name_for_modal = entry.name.clone();
            header_right = header_right.child(ghost_btn(
                locale.tr("Disable", "停用", "停用"),
                None,
                false,
                snap.busy,
                26.0,
                theme,
                move || {
                    if risky_disable {
                        confirm_modal.set(PairingConfirmModal::DisableMethodRisky {
                            entry: kind,
                            name: entry_name_for_modal.clone(),
                        });
                    } else {
                        b_dis.send(MobilePairingCommand::DisableMethod(kind));
                    }
                },
            ));
        }
    }

    card = card.child(
        view()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        text(entry.name.clone())
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(entry.description.clone())
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(header_right),
    );

    // Optional method-specific error or quiet note
    if let Some(err) = entry
        .error_message
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        card = card.child(tonal_banner(
            icons::alert_triangle(),
            theme.danger,
            err.to_string(),
            None,
            theme,
            None,
        ));
    } else if let Some(note) = entry
        .detail_note
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        card = card.child(
            text(note.to_string())
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    // Tailscale HTTPS port confirmation strip
    if let Some(port) = entry.confirm_port {
        let port_label = entry.origin_value.clone().unwrap_or_else(|| {
            locale.tr_fmt(
                "HTTPS port {port}",
                "HTTPS 端口 {port}",
                "HTTPS 連接埠 {port}",
                &[("port", port.to_string())],
            )
        });
        card = card.child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .w_full()
                .px(px(11.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .bg(theme.tinted_plate(theme.warning))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            svg(icons::alert_triangle())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.warning),
                        )
                        .child(
                            text(port_label)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(theme.fg),
                        ),
                )
                .child(secondary_btn(
                    locale.tr("Review", "确认", "確認"),
                    Some(icons::check_circle()),
                    snap.busy,
                    true,
                    26.0,
                    theme,
                    move || confirm_modal.set(PairingConfirmModal::TailscalePort(port)),
                )),
        );
    }

    // Origin editor for Direct HTTPS & Self-Hosted Relay
    if uses_origin_input {
        let draft_sig = if kind == MobileConnectionEntryKind::Direct {
            direct_origin_draft
        } else {
            relay_origin_draft
        };
        let placeholder = entry
            .origin_placeholder
            .clone()
            .unwrap_or_else(|| "https://example.com".to_string());
        let b_save = bridge.clone();
        card = card.child(
            view()
                .flex_col()
                .gap(px(6.0))
                .w_full()
                .child(
                    text(if kind == MobileConnectionEntryKind::Direct {
                        locale.tr("HTTPS origin", "HTTPS 地址", "HTTPS 位址")
                    } else {
                        locale.tr("Relay origin", "Relay 地址", "Relay 位址")
                    })
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .w_full()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .h(px(32.0))
                                .px(px(10.0))
                                .rounded(px(8.0))
                                .flex_row()
                                .items_center()
                                .bg(theme.recessed_input_bg(true))
                                .child(
                                    input()
                                        .w_full()
                                        .value(move || draft_sig.get())
                                        .placeholder(placeholder)
                                        .placeholder_color(theme.fg_muted)
                                        .caret_color(theme.primary)
                                        .text_size(px(12.5))
                                        .text_color(theme.fg)
                                        .on_change(move |v: &str| draft_sig.set(v.to_string())),
                                ),
                        )
                        .child(secondary_btn(
                            if entry.enabled {
                                locale.tr("Update", "更新", "更新")
                            } else {
                                locale.tr("Enable", "启用", "啟用")
                            },
                            None,
                            snap.busy,
                            true,
                            32.0,
                            theme,
                            move || {
                                b_save.send(MobilePairingCommand::EnableMethod {
                                    entry: kind,
                                    origin: Some(draft_sig.get_untracked()),
                                });
                            },
                        )),
                ),
        );
    }

    card = card.child(hairline_h(theme));

    // Permission selector (shared across all methods)
    card = card.child(render_permission_selector(
        snap.permission,
        snap.busy,
        true,
        locale,
        theme,
        bridge.clone(),
    ));

    // Primary pairing CTA + quiet hover-only Disable All
    let b_start = bridge.clone();
    let start_label = if is_lan {
        locale.tr("Start local pairing", "开始局域网配对", "開始區域網路配對")
    } else {
        locale.tr("Create pairing code", "生成配对码", "產生配對碼")
    };
    let start_icon = if is_lan {
        icons::wifi()
    } else {
        icons::qr_code()
    };

    let mut footer_row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .w_full()
        .pt(px(2.0))
        .child(primary_btn(
            start_label,
            Some(start_icon),
            snap.busy || !snap.can_start_pairing || entry.unavailable,
            34.0,
            theme,
            move || b_start.send(MobilePairingCommand::StartPairing),
        ));

    if snap.any_remote_enabled {
        footer_row = footer_row.child(quiet_danger_btn(
            locale.tr("Disable all", "全部停用", "全部停用"),
            None,
            snap.busy,
            28.0,
            theme,
            move || confirm_modal.set(PairingConfirmModal::DisableAll),
        ));
    }

    card.child(footer_row)
}

fn render_permission_selector(
    permission: MobilePairingPermission,
    disabled: bool,
    on_card: bool,
    locale: TopbarLocale,
    theme: TopbarTheme,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let desc = match permission {
        MobilePairingPermission::ReadOnly => locale.tr(
            "View sessions, files, and status without sending commands or approvals.",
            "仅可查看会话、文件与状态，无法发送指令或审批操作。",
            "僅可檢視工作階段、檔案與狀態，無法傳送指令或核准操作。",
        ),
        MobilePairingPermission::ApproveOnly => locale.tr(
            "View sessions and approve or reject tool calls from paired devices.",
            "查看会话并在已配对设备上审批或拒绝工具调用。",
            "檢視工作階段並在已配對裝置上核准或拒絕工具呼叫。",
        ),
        MobilePairingPermission::FullControl => locale.tr(
            "Send messages, approve tool calls, and control workspaces remotely.",
            "可在已配对设备上发送消息、审批工具调用并完整操作工作区。",
            "可在已配對裝置上傳送訊息、核准工具呼叫並完整操作工作區。",
        ),
    };

    view()
        .flex_col()
        .gap(px(6.0))
        .w_full()
        .child(
            text(locale.tr("Device permission", "设备权限", "裝置權限"))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .child(segmented_control(
            vec![
                SegmentOption {
                    label: locale.tr("Read only", "只读", "唯讀").to_string(),
                    badge: None,
                    icon: None,
                },
                SegmentOption {
                    label: locale.tr("Approve only", "仅审批", "僅核准").to_string(),
                    badge: None,
                    icon: None,
                },
                SegmentOption {
                    label: locale
                        .tr("Full control", "完全控制", "完整控制")
                        .to_string(),
                    badge: None,
                    icon: None,
                },
            ],
            permission.index(),
            on_card,
            true,
            disabled,
            30.0,
            theme,
            move |idx| {
                bridge.send(MobilePairingCommand::SetPermission(
                    MobilePairingPermission::from_index(idx),
                ));
            },
        ))
        .child(text(desc).text_size(px(11.5)).text_color(theme.fg_muted))
}

fn render_pairing_page(
    snap: &MobilePairingSnapshot,
    viewport_width: f32,
    theme: TopbarTheme,
    copied_link: Signal<bool>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    if let Some(offer) = snap.active_offer.as_ref() {
        return render_qr_offer_sheet(snap, offer, viewport_width, theme, copied_link, bridge);
    }
    if let Some(window) = snap.active_lan_window.as_ref() {
        return render_lan_window_sheet(snap, window, theme, bridge);
    }

    let locale = snap.locale;
    let b_back = bridge;
    tonal_card(theme)
        .p(px(24.0))
        .items_center()
        .gap(px(12.0))
        .child(empty_state(
            icons::qr_code(),
            locale.tr(
                "No active pairing session",
                "当前没有进行中的配对会话",
                "目前沒有進行中的配對工作階段",
            ),
            None,
            theme,
        ))
        .child(secondary_btn(
            locale.tr("Back to setup", "返回设置", "返回設定"),
            Some(icons::chevron_left()),
            false,
            true,
            32.0,
            theme,
            move || b_back.send(MobilePairingCommand::SelectPage(MobilePairingPage::Setup)),
        ))
}

/// GPU-accelerated NSH Canvas QR code renderer with exact integer-pixel module
/// scaling and horizontal run-length merging to minimize draw calls.
fn render_qr_canvas(matrix: QrCodeMatrix) -> impl IntoElement {
    let size_px = matrix.size_px as f32;
    canvas(move || {
        let mut p = Painter::new();
        let total = matrix.size_px as f32;
        p = p
            .begin_path()
            .rect(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(total), px(total)),
            ))
            .fill_color(rgb(0xFFFFFF))
            .fill();

        let scale = matrix.module_scale as f32;
        let qz = matrix.quiet_zone as f32;
        let n = matrix.modules;
        for row in 0..n {
            let row_offset = row * n;
            let mut col = 0usize;
            while col < n {
                if matrix.dark.get(row_offset + col).copied().unwrap_or(false) {
                    let start = col;
                    while col < n && matrix.dark.get(row_offset + col).copied().unwrap_or(false) {
                        col += 1;
                    }
                    let x = (start as f32 + qz) * scale;
                    let y = (row as f32 + qz) * scale;
                    let w = ((col - start) as f32) * scale;
                    p = p
                        .begin_path()
                        .rect(Bounds::new(point(px(x), px(y)), size(px(w), px(scale))))
                        .fill_color(rgb(0x000000))
                        .fill();
                } else {
                    col += 1;
                }
            }
        }
        p
    })
    .size(px(size_px))
}

fn render_qr_offer_sheet(
    snap: &MobilePairingSnapshot,
    offer: &PairingOfferSnapshot,
    viewport_width: f32,
    theme: TopbarTheme,
    copied_link: Signal<bool>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let terminal = offer.claimed || offer.expired || offer.canceled;

    let mut card = tonal_card(theme).p(px(16.0)).gap(px(14.0));

    // Top row: Back + title + quiet countdown
    let b_back = bridge.clone();
    let timer_tone = if offer.claimed {
        theme.success
    } else if offer.expired || offer.canceled {
        theme.danger
    } else if offer.remaining_seconds <= 15 {
        theme.warning
    } else {
        theme.primary
    };

    card = card.child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .w_full()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon_btn(
                        icons::chevron_left(),
                        26.0,
                        15.0,
                        theme.fg_secondary,
                        None,
                        false,
                        theme,
                        move || {
                            b_back.send(MobilePairingCommand::SelectPage(MobilePairingPage::Setup))
                        },
                    ))
                    .child(
                        text(locale.tr(
                            "Scan or use pairing link",
                            "扫码或使用链接配对",
                            "掃碼或使用連結配對",
                        ))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .flex_shrink_0()
                    .child(view().size(px(6.0)).rounded_full().bg(timer_tone))
                    .child(
                        text(offer.countdown_label.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(timer_tone),
                    ),
            ),
    );

    // Subtle countdown progress bar (when live)
    if !terminal && offer.total_seconds > 0 {
        let ratio = (offer.remaining_seconds as f32 / offer.total_seconds as f32).clamp(0.0, 1.0);
        card = card.child(
            view()
                .w_full()
                .h(px(3.0))
                .rounded_full()
                .overflow_hidden()
                .bg(theme.segmented_track(true))
                .child(
                    view()
                        .h_full()
                        .w(percentage(ratio.clamp(0.0, 1.0)))
                        .rounded_full()
                        .bg(timer_tone),
                ),
        );
    }

    // Build shared route + permission controls
    let build_route_selector = |bridge: Arc<MobilePairingBridge>| -> Option<View> {
        if offer.transport_options.len() <= 1 {
            return None;
        }
        let active_pos = offer
            .transport_options
            .iter()
            .position(|o| o.index == offer.selected_transport_index)
            .unwrap_or(0);
        let indices: Vec<usize> = offer.transport_options.iter().map(|o| o.index).collect();
        let options = offer
            .transport_options
            .iter()
            .map(|o| SegmentOption {
                label: o.label.clone(),
                badge: None,
                icon: None,
            })
            .collect();
        Some(
            view()
                .flex_col()
                .gap(px(5.0))
                .w_full()
                .child(
                    text(locale.tr("Connection route", "连接线路", "連線路由"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(segmented_control(
                    options,
                    active_pos,
                    true,
                    true,
                    snap.busy || terminal,
                    30.0,
                    theme,
                    move |pos| {
                        if let Some(&idx) = indices.get(pos) {
                            bridge.send(MobilePairingCommand::SelectOfferTransport(idx));
                        }
                    },
                )),
        )
    };

    let side_by_side =
        !terminal && offer.qr.as_ref().is_some_and(|m| m.size_px <= 300) && viewport_width >= 600.0;

    if offer.claimed {
        card = card.child(
            view()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .w_full()
                .py(px(24.0))
                .px(px(16.0))
                .rounded(px(10.0))
                .bg(theme.tinted_plate(theme.success))
                .child(icon_badge(
                    icons::check(),
                    40.0,
                    20.0,
                    with_alpha(theme.success, if theme.dark { 0.24 } else { 0.16 }),
                    theme.success,
                ))
                .child(
                    text(locale.tr("Device paired", "设备配对成功", "裝置配對成功"))
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "The paired device now has encrypted access to this runtime.",
                        "该设备已与当前运行时建立加密连接。",
                        "該裝置已與目前執行環境建立加密連線。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary)
                    .text_center(),
                ),
        );
    } else if offer.expired || offer.canceled {
        card = card.child(empty_state(
            icons::qr_code(),
            if offer.expired {
                locale.tr("Pairing code expired", "配对码已过期", "配對碼已過期")
            } else {
                locale.tr("Pairing canceled", "配对已取消", "配對已取消")
            },
            Some(
                locale
                    .tr(
                        "Generate a fresh code or link to pair another device.",
                        "重新生成新的配对码或链接以继续配对。",
                        "重新產生新的配對碼或連結以繼續配對。",
                    )
                    .to_string(),
            ),
            theme,
        ));
    } else if let Some(matrix) = offer.qr.clone() {
        let frame_px = matrix.size_px as f32 + 16.0;
        let qr_frame = view()
            .size(px(frame_px))
            .flex_shrink_0()
            .p(px(8.0))
            .rounded(px(12.0))
            .items_center()
            .justify_center()
            .bg(rgb(0xFFFFFF))
            .shadow_sm()
            .child(render_qr_canvas(matrix));

        let hint_text = locale.tr(
            "Scan with mobile, or copy the pairing link to connect another desktop or terminal client.",
            "使用移动端扫码，或复制配对链接在其他桌面端 / 终端客户端中连接。",
            "使用行動端掃碼，或複製配對連結在其他桌面端 / 終端用戶端中連線。",
        );

        let is_copied = copied_link.get();
        let copy_cta = offer.can_copy_link.then(|| {
            let b_copy = bridge.clone();
            primary_btn(
                if is_copied {
                    locale.tr("Copied pairing link", "已复制配对链接", "已複製配對連結")
                } else {
                    locale.tr("Copy pairing link", "复制配对链接", "複製配對連結")
                },
                Some(if is_copied {
                    icons::check()
                } else {
                    icons::link()
                }),
                snap.busy,
                32.0,
                theme,
                move || {
                    copied_link.set(true);
                    b_copy.send(MobilePairingCommand::CopyPairingLink);
                },
            )
        });

        if side_by_side {
            let mut right_col = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(12.0))
                .child(
                    text(hint_text)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                );
            if let Some(btn) = copy_cta {
                right_col = right_col.child(view().flex_row().child(btn));
            }
            if let Some(route_sel) = build_route_selector(bridge.clone()) {
                right_col = right_col.child(route_sel);
            }
            right_col = right_col.child(render_permission_selector(
                offer.permission,
                snap.busy || terminal,
                true,
                locale,
                theme,
                bridge.clone(),
            ));

            card = card.child(
                view()
                    .flex_row()
                    .items_start()
                    .gap(px(18.0))
                    .w_full()
                    .child(qr_frame)
                    .child(right_col),
            );
        } else {
            let mut qr_col = view()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .w_full()
                .child(qr_frame)
                .child(
                    text(hint_text)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .text_center(),
                );
            if let Some(btn) = copy_cta {
                qr_col = qr_col.child(btn);
            }
            card = card.child(qr_col);
            if let Some(route_sel) = build_route_selector(bridge.clone()) {
                card = card.child(route_sel);
            }
            card = card.child(render_permission_selector(
                offer.permission,
                snap.busy || terminal,
                true,
                locale,
                theme,
                bridge.clone(),
            ));
        }
    }

    if terminal {
        if let Some(route_sel) = build_route_selector(bridge.clone()) {
            card = card.child(route_sel);
        }
        card = card.child(render_permission_selector(
            offer.permission,
            true,
            true,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    card = card.child(hairline_h(theme));

    // Action bar
    let mut actions = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .w_full();

    if offer.claimed {
        let b_done = bridge.clone();
        let b_regen = bridge;
        actions = actions
            .child(secondary_btn(
                locale.tr("Pair another device", "配对另一台设备", "配對另一台裝置"),
                Some(icons::refresh()),
                snap.busy || !offer.can_regenerate,
                true,
                32.0,
                theme,
                move || b_regen.send(MobilePairingCommand::RegenerateOffer),
            ))
            .child(primary_btn(
                locale.tr("Done", "完成", "完成"),
                Some(icons::check()),
                false,
                32.0,
                theme,
                move || b_done.send(MobilePairingCommand::DismissOffer),
            ));
    } else {
        let b_regen = bridge.clone();
        let b_cancel = bridge;
        actions = actions
            .child(secondary_btn(
                locale.tr("Regenerate", "重新生成", "重新產生"),
                Some(icons::refresh()),
                snap.busy || !offer.can_regenerate,
                true,
                30.0,
                theme,
                move || {
                    copied_link.set(false);
                    b_regen.send(MobilePairingCommand::RegenerateOffer);
                },
            ))
            .child(ghost_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                false,
                snap.busy,
                30.0,
                theme,
                move || b_cancel.send(MobilePairingCommand::CancelOffer),
            ));
    }

    card.child(actions)
}

fn render_lan_window_sheet(
    snap: &MobilePairingSnapshot,
    window: &LanPairingWindowSnapshot,
    theme: TopbarTheme,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let zero_config = window.zero_config;
    let code_font = snap.appearance.code_font_shared();
    let timer_tone = if window.expired {
        theme.danger
    } else if window.remaining_seconds <= 15 {
        theme.warning
    } else {
        theme.primary
    };

    let mut card = tonal_card(theme).p(px(16.0)).gap(px(14.0));

    let b_back = bridge.clone();
    card = card.child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .w_full()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon_btn(
                        icons::chevron_left(),
                        26.0,
                        15.0,
                        theme.fg_secondary,
                        None,
                        false,
                        theme,
                        move || {
                            b_back.send(MobilePairingCommand::SelectPage(MobilePairingPage::Setup))
                        },
                    ))
                    .child(
                        text(locale.tr(
                            "Local network pairing",
                            "局域网发现配对",
                            "區域網路探索配對",
                        ))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .flex_shrink_0()
                    .child(view().size(px(6.0)).rounded_full().bg(timer_tone))
                    .child(
                        text(window.countdown_label.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(timer_tone),
                    ),
            ),
    );

    // 6-digit verification code display in crisp tonal digit tiles once a device connects
    let digits: Vec<char> = window
        .verification_code
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if !digits.is_empty() {
        let mut code_row = view()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .w_full()
            .py(px(8.0));
        for (idx, ch) in digits.iter().enumerate() {
            if idx == 3 {
                code_row = code_row.child(view().w(px(10.0)));
            }
            let mut digit_txt = text(ch.to_string())
                .text_size(px(22.0))
                .font_weight(FontWeight::BOLD)
                .tabular_nums()
                .text_color(theme.fg);
            if let Some(cf) = code_font.clone() {
                digit_txt = digit_txt.font_family(cf);
            }
            code_row = code_row.child(
                view()
                    .w(px(38.0))
                    .h(px(46.0))
                    .rounded(px(9.0))
                    .items_center()
                    .justify_center()
                    .bg(theme.tile_bg())
                    .shadow_sm()
                    .child(digit_txt),
            );
        }

        card = card.child(
            view()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .w_full()
                .child(code_row)
                .child(
                    text(locale.tr(
                        "Confirm this 6-digit code matches the one shown on the connecting device before approving.",
                        "批准前，请确认该 6 位验证码与待连接设备上显示的一致。",
                        "核准前，請確認此 6 位數驗證碼與待連線裝置上顯示的一致。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .text_center(),
                ),
        );
    } else {
        card = card.child(
            text(locale.tr(
                "Open Vibex on another device on the same Wi-Fi network and select this computer. A 6-digit verification code will appear once it connects.",
                "在同一 Wi-Fi 下打开另一台设备上的 Vibex 并选择本机，连接后此处将显示 6 位验证码。",
                "在相同 Wi-Fi 下開啟另一台裝置上的 Vibex 並選擇本機，連線後此處將顯示 6 位數驗證碼。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .text_center(),
        );
    }

    if zero_config {
        card = card.child(render_permission_selector(
            window.permission,
            snap.busy || window.expired,
            true,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // Incoming pairing requests
    if window.requests.is_empty() {
        card = card.child(
            tonal_tile(theme)
                .px(px(14.0))
                .py(px(12.0))
                .items_center()
                .child(
                    text(locale.tr(
                        "Waiting for an incoming pairing request",
                        "正在等待设备发起配对请求",
                        "正在等待裝置發起配對請求",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
    } else {
        let mut req_list = tonal_tile(theme).overflow_hidden();
        for (idx, req) in window.requests.iter().enumerate() {
            if idx > 0 {
                req_list = req_list.child(view().w_full().px(px(12.0)).child(hairline_h(theme)));
            }
            let rid_a = req.request_id.clone();
            let rid_r = req.request_id.clone();
            let b_app = bridge.clone();
            let b_rej = bridge.clone();
            let sub = [req.platform.as_deref(), req.remote_addr.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");

            req_list = req_list.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(req.device_name.clone())
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(sub)
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(ghost_btn(
                                locale.tr("Reject", "拒绝", "拒絕"),
                                None,
                                false,
                                snap.busy,
                                28.0,
                                theme,
                                move || {
                                    b_rej.send(MobilePairingCommand::RejectLanRequest {
                                        zero_config,
                                        request_id: rid_r.clone(),
                                    })
                                },
                            ))
                            .child(primary_btn(
                                locale.tr("Approve", "批准", "核准"),
                                Some(icons::check()),
                                snap.busy,
                                28.0,
                                theme,
                                move || {
                                    b_app.send(MobilePairingCommand::ApproveLanRequest {
                                        zero_config,
                                        request_id: rid_a.clone(),
                                    })
                                },
                            )),
                    ),
            );
        }
        card = card.child(req_list);
    }

    let b_cancel = bridge;
    card.child(
        view()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .child(ghost_btn(
                locale.tr("Cancel pairing", "取消配对", "取消配對"),
                None,
                false,
                snap.busy,
                30.0,
                theme,
                move || b_cancel.send(MobilePairingCommand::CancelLanWindow { zero_config }),
            )),
    )
}

fn render_devices_page(
    snap: &MobilePairingSnapshot,
    viewport_width: f32,
    theme: TopbarTheme,
    confirm_modal: Signal<PairingConfirmModal>,
    rename_draft: Signal<String>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let compact = viewport_width < 560.0;

    let b_ref = bridge.clone();
    let refresh_tip = locale.tr("Refresh devices", "刷新设备列表", "重新整理裝置清單");
    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .w_full()
        .child(
            text(snap.device_summary.clone())
                .text_size(px(12.0))
                .tabular_nums()
                .text_color(theme.fg_muted),
        )
        .child(
            icon_btn(
                icons::refresh(),
                26.0,
                14.0,
                theme.fg_muted,
                None,
                snap.devices_loading,
                theme,
                move || b_ref.send(MobilePairingCommand::RefreshDevices),
            )
            .tooltip(tonal_tooltip(refresh_tip, theme)),
        );

    let mut col = view().flex_col().w_full().gap(px(10.0)).child(header);

    if snap.devices.is_empty() {
        col = col.child(tonal_card(theme).child(empty_state(
            icons::devices(),
            locale.tr("No paired devices yet", "暂无已配对设备", "尚無已配對裝置"),
            Some(
                locale
                    .tr(
                        "Switch to Connect to scan a QR code, copy a pairing link, or use local network discovery.",
                        "切换到「连接配对」，通过扫码、复制配对链接或局域网发现配对其他设备。",
                        "切換至「連接配對」，透過掃碼、複製配對連結或區域網路探索配對其他裝置。",
                    )
                    .to_string(),
            ),
            theme,
        )));
        return col;
    }

    // Single calm grouped surface with hairline-divided rows (zero patchwork blocks).
    let mut list_card = tonal_card(theme).overflow_hidden();
    for (idx, dev) in snap.devices.iter().enumerate() {
        if idx > 0 {
            list_card = list_card.child(view().w_full().px(px(14.0)).child(hairline_h(theme)));
        }
        list_card = list_card.child(render_paired_device_row(
            dev,
            compact,
            locale,
            theme,
            confirm_modal,
            rename_draft,
            bridge.clone(),
        ));
    }
    col = col.child(list_card);

    if snap.device_total_pages > 1 {
        let b_page = bridge;
        col = col.child(pagination_bar(
            snap.device_page,
            snap.device_total_pages,
            locale.tr("Previous page", "上一页", "上一頁"),
            locale.tr("Next page", "下一页", "下一頁"),
            theme,
            move |page| b_page.send(MobilePairingCommand::SelectDevicePage(page)),
        ));
    }

    col
}

#[allow(clippy::too_many_arguments)]
fn render_paired_device_row(
    dev: &PairedDeviceItem,
    compact: bool,
    locale: TopbarLocale,
    theme: TopbarTheme,
    confirm_modal: Signal<PairingConfirmModal>,
    rename_draft: Signal<String>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let icon_color = if dev.online {
        theme.success
    } else {
        theme.fg_muted
    };

    // Line 1: Device name + earned status indicator (online dot or revoked label only)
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

    if dev.online {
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
                    text(dev.status_label.clone())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                ),
        );
    } else if dev.revoked {
        title_line = title_line.child(
            text(dev.status_label.clone())
                .flex_shrink_0()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.danger),
        );
    }

    // Line 2: Permission + activity metadata in one quiet typographic line
    let meta_text = if dev.activity_label.trim().is_empty() {
        dev.permission_label.clone()
    } else if dev.permission_label.trim().is_empty() {
        dev.activity_label.clone()
    } else {
        format!("{} · {}", dev.permission_label, dev.activity_label)
    };

    let mut meta_line = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_w(px(0.0))
        .child(
            text(meta_text)
                .min_w(px(0.0))
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if dev.device_kind == PairedDeviceKind::Phone
        && let Some((pill_text, pill_tone)) = dev.phone_vscreen_pill.as_ref()
    {
        meta_line = meta_line.child(status_pill(
            pill_text.clone(),
            pill_tone.color(theme),
            false,
            theme,
        ));
    }

    let identity = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .child(
            svg(device_kind_icon(dev.device_kind))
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
                .gap(px(2.0))
                .child(title_line)
                .child(meta_line),
        );

    // Trailing controls: inline Phone control switch (phone-type devices only) + quiet Rename / Revoke-or-Restore / Delete
    let mut controls = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0();

    if dev.device_kind == PairedDeviceKind::Phone && dev.phone_control_present {
        let did = dev.device_id.clone();
        let b_phone = bridge;
        controls = controls
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .pr(px(4.0))
                    .child(
                        text(locale.tr("Phone control", "手机控制", "手機控制"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(tonal_switch(
                        dev.phone_control_allowed,
                        dev.mutation_busy || dev.revoked,
                        theme,
                        move |next| {
                            b_phone.send(MobilePairingCommand::SetPhoneControlAllowed {
                                device_id: did.clone(),
                                allowed: next,
                            });
                        },
                    )),
            )
            .child(hairline_v(16.0, theme));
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

    controls = controls.child(
        icon_btn(
            icons::pencil(),
            26.0,
            13.5,
            theme.fg_muted,
            None,
            dev.mutation_busy,
            theme,
            move || {
                rename_draft.set(name_ren.clone());
                confirm_modal.set(PairingConfirmModal::RenameDevice {
                    device_id: did_ren.clone(),
                });
            },
        )
        .tooltip(tonal_tooltip(rename_tip, theme)),
    );

    if dev.revoked {
        controls = controls.child(ghost_btn(
            locale.tr("Restore", "恢复", "恢復"),
            Some(icons::rotate_ccw()),
            false,
            dev.mutation_busy,
            26.0,
            theme,
            move || {
                confirm_modal.set(PairingConfirmModal::RestoreDevice {
                    device_id: did_rev.clone(),
                    name: name_rev.clone(),
                });
            },
        ));
    } else {
        controls = controls.child(quiet_danger_btn(
            locale.tr("Revoke", "撤销", "撤銷"),
            None,
            dev.mutation_busy,
            26.0,
            theme,
            move || {
                confirm_modal.set(PairingConfirmModal::RevokeDevice {
                    device_id: did_rev.clone(),
                    name: name_rev.clone(),
                });
            },
        ));
    }

    controls = controls.child(
        quiet_danger_icon_btn(
            icons::trash(),
            26.0,
            13.5,
            dev.mutation_busy,
            theme,
            move || {
                confirm_modal.set(PairingConfirmModal::DeleteDevice {
                    device_id: did_del.clone(),
                    name: name_del.clone(),
                    revoked: is_revoked,
                });
            },
        )
        .tooltip(tonal_tooltip(delete_tip, theme)),
    );

    let hover_bg = if theme.dark {
        mix_hsla(theme.card_bg(), theme.fg, 0.045)
    } else {
        mix_hsla(theme.card_bg(), theme.fg, 0.032)
    };

    if compact {
        view()
            .flex_col()
            .gap(px(8.0))
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .transition_all()
            .duration(100.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(identity)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .w_full()
                    .child(controls),
            )
    } else {
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .transition_all()
            .duration(100.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(identity)
            .child(controls)
    }
}

fn render_tailscale_port_overlay(
    port: u16,
    locale: TopbarLocale,
    theme: TopbarTheme,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let b_cancel = bridge.clone();
    let b_confirm = bridge;
    let body = format!(
        "{} ({port})",
        locale.tr(
            "Tailscale Serve needs an alternate HTTPS port because the default port is already in use.",
            "默认端口已被占用，Tailscale Serve 需要使用备用 HTTPS 端口。",
            "預設連接埠已被佔用，Tailscale Serve 需要使用備用 HTTPS 連接埠。",
        )
    );

    modal_scrim(
        theme,
        move || b_cancel.send(MobilePairingCommand::DismissTailscalePortPrompt),
        tonal_card(theme)
            .w(px(400.0))
            .max_w(percentage(0.92))
            .p(px(18.0))
            .gap(px(12.0))
            .bg(theme.surface_elevated)
            .shadow_lg()
            .child(
                text(locale.tr(
                    "Use alternate Tailscale port?",
                    "使用备用 Tailscale 端口？",
                    "使用備用 Tailscale 連接埠？",
                ))
                .text_size(px(14.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
            )
            .child(
                text(body)
                    .text_size(px(12.5))
                    .text_color(theme.fg_secondary),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(secondary_btn(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        false,
                        false,
                        32.0,
                        theme,
                        {
                            let b_c = b_confirm.clone();
                            move || b_c.send(MobilePairingCommand::DismissTailscalePortPrompt)
                        },
                    ))
                    .child(primary_btn(
                        locale.tr("Use port", "使用该端口", "使用該連接埠"),
                        None,
                        false,
                        32.0,
                        theme,
                        move || b_confirm.send(MobilePairingCommand::ConfirmTailscalePort(port)),
                    )),
            ),
    )
}

fn render_confirm_modal_overlay(
    modal: &PairingConfirmModal,
    locale: TopbarLocale,
    theme: TopbarTheme,
    confirm_modal: Signal<PairingConfirmModal>,
    rename_draft: Signal<String>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let dialog_card = match modal {
        PairingConfirmModal::TailscalePort(port) => {
            let port = *port;
            let b_ok = bridge;
            let body = locale.tr_fmt(
                "Tailscale Serve needs confirmation to expose this desktop on HTTPS port {port}. Confirm to continue.",
                "Tailscale Serve 需要确认通过 HTTPS 端口 {port} 暴露当前桌面实例。确认后将立即启用该端口。",
                "Tailscale Serve 需要確認透過 HTTPS 連接埠 {port} 公開目前桌面實例。確認後將立即啟用該連接埠。",
                &[("port", port.to_string())],
            );
            tonal_card(theme)
                .w(px(400.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr(
                        "Confirm Tailscale HTTPS port",
                        "确认 Tailscale HTTPS 端口",
                        "確認 Tailscale HTTPS 連接埠",
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(body)
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(primary_btn(
                            locale.tr("Use port", "使用该端口", "使用該連接埠"),
                            None,
                            false,
                            32.0,
                            theme,
                            move || {
                                confirm_modal.set(PairingConfirmModal::None);
                                b_ok.send(MobilePairingCommand::ConfirmTailscalePort(port));
                            },
                        )),
                )
        }
        PairingConfirmModal::DisableMethodRisky { entry, name } => {
            let entry_kind = *entry;
            let b_ok = bridge;
            let body_msg = match locale {
                TopbarLocale::ZhCn => format!(
                    "你当前正通过「{name}」连接此远程实例。停用该方式后当前远程会话可能会立即断开，需通过其他已启用路径或直接在远程主机重新开启。"
                ),
                TopbarLocale::ZhTw => format!(
                    "你目前正透過「{name}」連線此遠端實例。停用該方式後目前遠端工作階段可能會立即中斷，需透過其他已啟用路徑或直接在遠端主機重新開啟。"
                ),
                _ => format!(
                    "You are currently connected to this remote instance via {name}. Disabling it may disconnect your active remote session until another route or the host re-enables access."
                ),
            };
            tonal_card(theme)
                .w(px(420.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr(
                        "Disable active connection route?",
                        "停用当前正在使用的连接方式？",
                        "停用目前正在使用的連線方式？",
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(body_msg)
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(danger_btn(
                            locale.tr("Disable route", "确认停用", "確認停用"),
                            None,
                            true,
                            false,
                            32.0,
                            theme,
                            move || {
                                confirm_modal.set(PairingConfirmModal::None);
                                b_ok.send(MobilePairingCommand::DisableMethod(entry_kind));
                            },
                        )),
                )
        }
        PairingConfirmModal::DisableAll => {
            let remote_target_label = bridge.latest_snapshot().remote_target_label;
            let b_ok = bridge;
            let body_msg = if let Some(target_name) = remote_target_label.as_deref() {
                match locale {
                    TopbarLocale::ZhCn => format!(
                        "将关闭远程实例「{target_name}」的 Relay、Tailscale Serve 与直连 HTTPS。这可能会立即断开你当前的远程连接，直到在远程主机上重新启用。"
                    ),
                    TopbarLocale::ZhTw => format!(
                        "將關閉遠端實例「{target_name}」的 Relay、Tailscale Serve 與直連 HTTPS。這可能會立即中斷你目前的遠端連線，直到在遠端主機上重新啟用。"
                    ),
                    _ => format!(
                        "Turns off Relay, Tailscale Serve, and Direct HTTPS on \"{target_name}\". This may immediately disconnect your current remote session until re-enabled on that host."
                    ),
                }
            } else {
                locale
                    .tr(
                        "Turns off Relay, Tailscale Serve, and Direct HTTPS. Connected devices will disconnect until you re-enable a route.",
                        "将关闭 Relay、Tailscale Serve 与直连 HTTPS。已连接设备将断开，直到你重新启用任一方式。",
                        "將關閉 Relay、Tailscale Serve 與直連 HTTPS。已連線裝置將中斷，直到你重新啟用任一方式。",
                    )
                    .to_string()
            };
            tonal_card(theme)
                .w(px(400.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr(
                        "Disable all remote access?",
                        "停用所有远程访问方式？",
                        "停用所有遠端存取方式？",
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(body_msg)
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(danger_btn(
                            locale.tr("Disable all", "全部停用", "全部停用"),
                            None,
                            true,
                            false,
                            32.0,
                            theme,
                            move || {
                                confirm_modal.set(PairingConfirmModal::None);
                                b_ok.send(MobilePairingCommand::DisableAll);
                            },
                        )),
                )
        }
        PairingConfirmModal::RenameDevice { device_id } => {
            let did_sub = device_id.clone();
            let did_btn = device_id.clone();
            let b_sub = bridge.clone();
            let b_btn = bridge;

            tonal_card(theme)
                .w(px(400.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr("Rename device", "重命名设备", "重新命名裝置"))
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(36.0))
                        .px(px(10.0))
                        .rounded(px(9.0))
                        .flex_row()
                        .items_center()
                        .bg(theme.recessed_input_bg(false))
                        .child(
                            input()
                                .w_full()
                                .auto_focus(true)
                                .value(move || rename_draft.get())
                                .placeholder(locale.tr("Device name", "设备名称", "裝置名稱"))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| rename_draft.set(v.to_string()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_string();
                                    if !trimmed.is_empty() {
                                        confirm_modal.set(PairingConfirmModal::None);
                                        b_sub.send(MobilePairingCommand::RenameDevice {
                                            device_id: did_sub.clone(),
                                            name: trimmed,
                                        });
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(dynamic(move || {
                            let can_save = !rename_draft.get().trim().is_empty();
                            let b_save = b_btn.clone();
                            let did_save = did_btn.clone();
                            primary_btn(
                                locale.tr("Save", "保存", "儲存"),
                                None,
                                !can_save,
                                32.0,
                                theme,
                                move || {
                                    let trimmed = rename_draft.get_untracked().trim().to_string();
                                    if !trimmed.is_empty() {
                                        confirm_modal.set(PairingConfirmModal::None);
                                        b_save.send(MobilePairingCommand::RenameDevice {
                                            device_id: did_save.clone(),
                                            name: trimmed,
                                        });
                                    }
                                },
                            )
                            .into_element()
                        })),
                )
        }
        PairingConfirmModal::RevokeDevice { device_id, name } => {
            let did = device_id.clone();
            let b_ok = bridge;
            tonal_card(theme)
                .w(px(400.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr_fmt(
                        "Revoke access for “{name}”?",
                        "确定撤销“{name}”的访问权限？",
                        "確定撤銷「{name}」的存取權限？",
                        &[("name", name.clone())],
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Immediately disconnects this device and blocks further requests until restored.",
                        "将立即断开该设备连接，在恢复前阻止其继续访问。",
                        "將立即中斷該裝置連線，在恢復前阻止其繼續存取。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(danger_btn(
                            locale.tr("Revoke", "撤销", "撤銷"),
                            None,
                            true,
                            false,
                            32.0,
                            theme,
                            move || {
                                confirm_modal.set(PairingConfirmModal::None);
                                b_ok.send(MobilePairingCommand::RevokeDevice(did.clone()));
                            },
                        )),
                )
        }
        PairingConfirmModal::RestoreDevice { device_id, name } => {
            let did = device_id.clone();
            let b_ok = bridge;
            tonal_card(theme)
                .w(px(400.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr_fmt(
                        "Restore access for “{name}”?",
                        "确定恢复“{name}”的访问权限？",
                        "確定恢復「{name}」的存取權限？",
                        &[("name", name.clone())],
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Allows this device to reconnect with its existing credential without pairing again.",
                        "允许该设备使用原有凭据重新连接，无需再次配对。",
                        "允許該裝置使用原有憑證重新連線，無需再次配對。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(primary_btn(
                            locale.tr("Restore", "恢复", "恢復"),
                            Some(icons::rotate_ccw()),
                            false,
                            32.0,
                            theme,
                            move || {
                                confirm_modal.set(PairingConfirmModal::None);
                                b_ok.send(MobilePairingCommand::RestoreDevice(did.clone()));
                            },
                        )),
                )
        }
        PairingConfirmModal::DeleteDevice {
            device_id,
            name,
            revoked,
        } => {
            let did = device_id.clone();
            let b_ok = bridge;
            let body = if *revoked {
                locale.tr(
                    "Removes this revoked device record from the list. Existing audit history is kept.",
                    "将从列表中移除该已撤销设备的记录，原有审计历史仍会保留。",
                    "將從清單中移除該已撤銷裝置的記錄，原有稽核歷史仍會保留。",
                )
            } else {
                locale.tr(
                    "This device still holds access. Deleting it revokes the grant, disconnects it, and removes the record while audit history is kept.",
                    "该设备仍拥有访问权限。删除将撤销其授权、断开连接并移除记录，原有审计历史仍会保留。",
                    "該裝置仍擁有存取權限。刪除將撤銷其授權、中斷連線並移除記錄，原有稽核歷史仍會保留。",
                )
            };
            tonal_card(theme)
                .w(px(420.0))
                .max_w(percentage(0.92))
                .p(px(18.0))
                .gap(px(12.0))
                .bg(theme.surface_elevated)
                .shadow_lg()
                .child(
                    text(locale.tr_fmt(
                        "Delete device “{name}”?",
                        "确定删除设备“{name}”？",
                        "確定刪除裝置「{name}」？",
                        &[("name", name.clone())],
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.danger),
                )
                .child(
                    text(body)
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            32.0,
                            theme,
                            move || confirm_modal.set(PairingConfirmModal::None),
                        ))
                        .child(danger_btn(
                            locale.tr("Delete", "删除", "刪除"),
                            Some(icons::trash()),
                            true,
                            false,
                            32.0,
                            theme,
                            move || {
                                confirm_modal.set(PairingConfirmModal::None);
                                b_ok.send(MobilePairingCommand::DeleteDevice(did.clone()));
                            },
                        )),
                )
        }
        PairingConfirmModal::None => view(),
    };

    modal_scrim(
        theme,
        move || confirm_modal.set(PairingConfirmModal::None),
        dialog_card,
    )
}

fn modal_scrim(theme: TopbarTheme, on_dismiss: impl Fn() + 'static, card: View) -> View {
    use nsh_core::animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec};

    let scrim = if theme.dark {
        rgba(0x000000A6)
    } else {
        rgba(0x0F172A66)
    };
    let mut overlay = view()
        .absolute()
        .inset(px(0.0))
        .z_index(40)
        .items_center()
        .justify_center()
        .bg(scrim)
        .on_press(move |_: &PressEvent| on_dismiss());
    let mut card = card.on_press(|_ev: &PressEvent| {});
    if !reduce_motion() {
        let scrim_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(180.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::Opacity, [0.0, 1.0]),
        );
        let card_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(220.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::Opacity, [0.0, 1.0])
            .values(MotionChannel::ScaleX, [0.98, 1.0])
            .values(MotionChannel::ScaleY, [0.98, 1.0])
            .values(MotionChannel::TranslateY, [-6.0, 0.0]),
        );
        overlay = overlay.bind_motion(&scrim_motion);
        card = card.bind_motion(&card_motion);
    }
    overlay.child(card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_pairing_bridge_recovers_from_poisoned_mutexes() {
        let initial = MobilePairingSnapshot {
            revision: 1,
            overall_status_label: "Ready".to_string(),
            ..Default::default()
        };
        let (bridge, _cmd_rx) = MobilePairingBridge::new(initial.clone());

        let poison_latest = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_latest.latest.lock().unwrap();
            panic!("poison latest");
        })
        .join();
        assert!(bridge.latest.lock().is_err());

        let poison_subs = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_subs.subscribers.lock().unwrap();
            panic!("poison subscribers");
        })
        .join();
        assert!(bridge.subscribers.lock().is_err());

        assert_eq!(bridge.latest_snapshot(), initial);

        let mut rx = bridge.subscribe_snapshots();
        assert_eq!(rx.try_recv().unwrap(), initial);

        let updated = MobilePairingSnapshot {
            revision: 2,
            overall_status_label: "Pairing".to_string(),
            ..Default::default()
        };
        bridge.push_snapshot(updated.clone());
        assert_eq!(bridge.latest_snapshot(), updated);
        assert_eq!(rx.try_recv().unwrap(), updated);
    }
}
