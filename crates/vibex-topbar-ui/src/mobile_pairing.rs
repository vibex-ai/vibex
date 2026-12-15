//! Native Shell (`nsh`) Mobile Device Pairing & Paired Devices surface.
//!
//! 100% borderless tonal color-block design featuring a GPU-accelerated NSH
//! Canvas QR renderer (integer-pixel-aligned modules with a 4-module quiet
//! zone), live countdown progress, transport & permission segmented selectors,
//! LAN / Zero-Config 6-digit verification tiles, paginated device management
//! with Phone Virtual Screen toggles, and inline borderless confirmation sheets
//! (zero nested GPUI dialogs).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures_util::StreamExt as _;
use nsh_base::{button, input};
use nsh_core::prelude::*;

use crate::{
    controls::{
        SegmentOption, danger_btn, empty_state, ghost_btn, icon_badge, icon_btn, neutral_badge,
        pagination_bar, primary_btn, secondary_btn, segmented_control, status_pill, tonal_banner,
        tonal_card, tonal_switch, tonal_tile, tonal_tooltip,
    },
    icons,
    theme::{
        TopbarAppearance, TopbarLocale, TopbarTheme, TopbarThemePalette, apply_ui_font, with_alpha,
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

/// One paired mobile device row on the Devices page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDeviceItem {
    pub device_id: String,
    pub name: String,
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
            .expect("mobile pairing snapshot lock poisoned")
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: MobilePairingSnapshot) {
        self.reduced_motion
            .store(snapshot.appearance.reduced_motion, Ordering::Relaxed);
        if let Ok(mut guard) = self.latest.lock() {
            *guard = snapshot.clone();
        }
        if let Ok(mut subs) = self.subscribers.lock() {
            subs.retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
        }
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<MobilePairingSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        if let Ok(mut subs) = self.subscribers.lock() {
            subs.push(tx);
        }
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

/// Root NSH component mounted inside the desktop Pair Mobile Device modal.
#[component]
pub fn MobilePairingRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_pairing_bridge();

    let viewport_width = signal(760.0_f32);
    let advanced_expanded = signal(false);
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
        // Auto-expand "Other ways to connect" if user or backend selected an advanced entry.
        if matches!(
            snap.selected_entry,
            MobileConnectionEntryKind::Direct | MobileConnectionEntryKind::SelfHostedRelay
        ) {
            advanced_expanded.set(true);
        }
        // Reset copied badge whenever offer disappears.
        if snap.active_offer.is_none() && copied_link.get_untracked() {
            copied_link.set(false);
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

    let b_render = bridge.clone();
    let body_content = dynamic(move || {
        let snap = snapshot.get();
        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
        let locale = snap.locale;
        let vw = viewport_width.get();

        // Top header bar
        let b_docs = b_render.clone();
        let b_close = b_render.clone();
        let docs_tip = locale.tr(
            "Mobile pairing documentation",
            "移动设备配对文档",
            "行動裝置配對文件",
        );
        let close_tip = locale.tr("Close", "关闭", "關閉");

        let header = view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .pt(px(18.0))
            .pb(px(12.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .child(icon_badge(
                        icons::smartphone(),
                        32.0,
                        16.0,
                        theme.status_pill_bg(theme.primary),
                        theme.primary,
                    ))
                    .child(
                        text(locale.tr("Connect a mobile device", "连接移动设备", "連接行動裝置"))
                            .text_size(px(15.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        icon_btn(
                            icons::help_circle(),
                            24.0,
                            14.0,
                            theme.fg_muted,
                            None,
                            false,
                            theme,
                            move || b_docs.send(MobilePairingCommand::OpenDocs),
                        )
                        .tooltip(tonal_tooltip(docs_tip, theme)),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(status_pill(
                        snap.overall_status_label.clone(),
                        snap.overall_status_tone.color(theme),
                        true,
                        theme,
                    ))
                    .child(
                        icon_btn(
                            icons::x_mark(),
                            28.0,
                            15.0,
                            theme.fg_muted,
                            Some(theme.card_bg()),
                            false,
                            theme,
                            move || b_close.send(MobilePairingCommand::Close),
                        )
                        .tooltip(tonal_tooltip(close_tip, theme)),
                    ),
            );

        // Mode tabs + optional active pairing resume strip
        let has_active_pairing = snap.active_offer.is_some() || snap.active_lan_window.is_some();
        let active_tab = match snap.page {
            MobilePairingPage::Devices => 1,
            MobilePairingPage::Setup | MobilePairingPage::Pairing => 0,
        };
        let b_tab = b_render.clone();
        let device_badge = (snap.total_device_count > 0).then(|| {
            if snap.online_device_count > 0 {
                format!("{}/{}", snap.online_device_count, snap.total_device_count)
            } else {
                snap.total_device_count.to_string()
            }
        });

        let mut nav_band = view()
            .flex_col()
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .pb(px(12.0))
            .gap(px(8.0))
            .child(segmented_control(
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
                        badge: device_badge,
                        icon: Some(icons::smartphone()),
                    },
                ],
                active_tab,
                false,
                true,
                false,
                34.0,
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
            ));

        // Resume strip when user switches away from an active pairing session
        if has_active_pairing && snap.page != MobilePairingPage::Pairing {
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
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .bg(theme.tinted_plate(theme.primary))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(view().size(px(7.0)).rounded_full().bg(theme.primary))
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
                            b_resume
                                .send(MobilePairingCommand::SelectPage(MobilePairingPage::Pairing))
                        },
                    )),
            );
        }

        // Inline actionable error banner
        if let Some(err) = snap
            .error_message
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            nav_band = nav_band.child(tonal_banner(
                icons::alert_triangle(),
                theme.danger,
                err.to_string(),
                None,
                theme,
                None,
            ));
        }

        // Page body
        let page_view = match snap.page {
            MobilePairingPage::Setup => render_setup_page(
                &snap,
                vw,
                theme,
                advanced_expanded,
                direct_origin_draft,
                relay_origin_draft,
                confirm_modal,
                b_render.clone(),
            ),
            MobilePairingPage::Pairing => {
                render_pairing_page(&snap, theme, copied_link, b_render.clone())
            }
            MobilePairingPage::Devices => {
                render_devices_page(&snap, theme, confirm_modal, rename_draft, b_render.clone())
            }
        };

        let mut shell = view()
            .relative()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.shell_bg())
            .child(header)
            .child(nav_band)
            .child(
                scroll().flex_1().min_h(px(0.0)).w_full().child(
                    view()
                        .flex_col()
                        .w_full()
                        .px(px(20.0))
                        .pb(px(20.0))
                        .child(page_view),
                ),
            );

        // Inline borderless confirmation overlay (Tailscale port OR local modal)
        if let Some(port) = snap.tailscale_port_prompt {
            shell = shell.child(render_tailscale_port_overlay(
                port,
                locale,
                theme,
                b_render.clone(),
            ));
        } else {
            let active_modal = confirm_modal.get();
            if active_modal != PairingConfirmModal::None {
                shell = shell.child(render_confirm_modal_overlay(
                    &active_modal,
                    locale,
                    theme,
                    confirm_modal,
                    rename_draft,
                    b_render.clone(),
                ));
            }
        }

        apply_ui_font(shell, &snap.appearance).into_element()
    });

    view()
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
}

#[allow(clippy::too_many_arguments)]
fn render_setup_page(
    snap: &MobilePairingSnapshot,
    viewport_width: f32,
    theme: TopbarTheme,
    advanced_expanded: Signal<bool>,
    direct_origin_draft: Signal<String>,
    relay_origin_draft: Signal<String>,
    confirm_modal: Signal<PairingConfirmModal>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let two_col = viewport_width >= 600.0;

    // Left rail: primary methods + collapsible advanced methods
    let primary_entries: Vec<&ConnectionEntryItem> =
        snap.entries.iter().filter(|e| !e.advanced).collect();
    let advanced_entries: Vec<&ConnectionEntryItem> =
        snap.entries.iter().filter(|e| e.advanced).collect();

    let mut left_rail = view().flex_col().gap(px(6.0)).flex_shrink_0();
    left_rail = if two_col {
        left_rail.w(px(252.0))
    } else {
        left_rail.w_full()
    };

    let mut primary_group = tonal_card(theme).p(px(5.0)).gap(px(4.0));
    for entry in primary_entries {
        primary_group = primary_group.child(render_connection_entry_row(
            entry,
            entry.kind == snap.selected_entry,
            locale,
            theme,
            bridge.clone(),
        ));
    }
    left_rail = left_rail.child(primary_group);

    if !advanced_entries.is_empty() {
        let selected_is_advanced = matches!(
            snap.selected_entry,
            MobileConnectionEntryKind::Direct | MobileConnectionEntryKind::SelfHostedRelay
        );
        let expanded = advanced_expanded.get() || selected_is_advanced;
        let mut adv_group = tonal_card(theme).p(px(5.0)).gap(px(4.0));
        adv_group = adv_group.child(
            button()
                .on_press(move || advanced_expanded.set(!expanded))
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(locale.tr("Other ways to connect", "其他连接方式", "其他連線方式"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(
                    svg(if expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(13.5))
                    .text_color(theme.fg_muted),
                ),
        );
        if expanded {
            for entry in advanced_entries {
                adv_group = adv_group.child(render_connection_entry_row(
                    entry,
                    entry.kind == snap.selected_entry,
                    locale,
                    theme,
                    bridge.clone(),
                ));
            }
        }
        left_rail = left_rail.child(adv_group);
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
                "Loading connection methods…",
                "正在加载连接方式…",
                "正在載入連線方式…",
            ),
            None,
            theme,
        ))
    };

    if two_col {
        view()
            .flex_row()
            .items_start()
            .gap(px(14.0))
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

fn connection_entry_icon(kind: MobileConnectionEntryKind) -> nsh_core::element::ImageSrc {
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
    locale: TopbarLocale,
    theme: TopbarTheme,
    bridge: Arc<MobilePairingBridge>,
) -> impl IntoElement {
    let kind = entry.kind;
    let disabled = entry.unavailable;
    let base_bg = if selected {
        theme.tile_bg()
    } else {
        rgba(0x00000000).into()
    };
    let hover_bg = if selected || disabled {
        base_bg
    } else {
        theme.surface_hover
    };
    let icon_bg = if selected {
        theme.status_pill_bg(theme.primary)
    } else {
        theme.surface_subtle
    };
    let icon_fg = if selected {
        theme.primary
    } else {
        theme.fg_secondary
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
                .text_color(theme.fg)
                .truncate(),
        );

    if entry.recommended && !entry.unavailable {
        top_line = top_line.child(status_pill(
            locale.tr("Recommended", "推荐", "推薦"),
            theme.primary,
            false,
            theme,
        ));
    }

    let badge_label = entry
        .unavailable_pill
        .clone()
        .unwrap_or_else(|| entry.status_label.clone());
    let badge_color = if entry.unavailable {
        theme.danger
    } else {
        entry.status_tone.color(theme)
    };

    let mut btn = button()
        .disabled(disabled)
        .on_press(move || {
            if !disabled {
                bridge.send(MobilePairingCommand::SelectEntry(kind));
            }
        })
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .w_full()
        .px(px(9.0))
        .py(px(8.5))
        .rounded(px(9.0))
        .bg(base_bg)
        .opacity(if disabled { 0.56 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg));

    if selected {
        btn = btn.shadow_sm();
    }

    btn.child(icon_badge(
        connection_entry_icon(kind),
        30.0,
        15.0,
        icon_bg,
        icon_fg,
    ))
    .child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_col()
            .gap(px(3.0))
            .child(top_line)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(view().size(px(6.0)).rounded_full().bg(badge_color))
                    .child(
                        text(badge_label)
                            .text_size(px(11.0))
                            .text_color(badge_color)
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

    let mut card = tonal_card(theme).p(px(16.0)).gap(px(14.0));

    // Title + status
    card = card.child(
        view()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .w_full()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(4.0))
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
            .child(status_pill(
                entry
                    .unavailable_pill
                    .clone()
                    .unwrap_or_else(|| entry.status_label.clone()),
                if entry.unavailable {
                    theme.danger
                } else {
                    entry.status_tone.color(theme)
                },
                true,
                theme,
            )),
    );

    // Optional method-specific error or note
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
            tonal_tile(theme).px(px(11.0)).py(px(8.5)).child(
                text(note.to_string())
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
            ),
        );
    }

    // Tailscale HTTPS port confirmation strip
    if let Some(port) = entry.confirm_port {
        let port_label = entry
            .origin_value
            .clone()
            .unwrap_or_else(|| format!("HTTPS port {port}"));
        card = card.child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .w_full()
                .px(px(11.0))
                .py(px(8.5))
                .rounded(px(10.0))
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
                    28.0,
                    theme,
                    move || confirm_modal.set(PairingConfirmModal::TailscalePort(port)),
                )),
        );
    }

    // Origin editor for Direct HTTPS & Self-Hosted Relay
    if matches!(
        kind,
        MobileConnectionEntryKind::Direct | MobileConnectionEntryKind::SelfHostedRelay
    ) {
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
                                .h(px(34.0))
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
                            34.0,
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
    } else if !is_lan && !entry.unavailable {
        // Enable / Repair / Disable controls for Official Relay & Tailscale Serve
        let mut method_actions = view().flex_row().items_center().gap(px(8.0)).flex_wrap();
        if !entry.enabled {
            let b_en = bridge.clone();
            method_actions = method_actions.child(secondary_btn(
                locale.tr("Enable", "启用", "啟用"),
                Some(icons::power()),
                snap.busy,
                true,
                30.0,
                theme,
                move || {
                    b_en.send(MobilePairingCommand::EnableMethod {
                        entry: kind,
                        origin: None,
                    });
                },
            ));
        } else {
            if entry.can_repair {
                let b_rep = bridge.clone();
                let label = entry
                    .recovery_label
                    .clone()
                    .unwrap_or_else(|| locale.tr("Repair", "修复", "修復").to_string());
                method_actions = method_actions.child(secondary_btn(
                    label,
                    Some(icons::refresh()),
                    snap.busy,
                    true,
                    30.0,
                    theme,
                    move || b_rep.send(MobilePairingCommand::RepairMethod(kind)),
                ));
            }
            let b_dis = bridge.clone();
            method_actions = method_actions.child(ghost_btn(
                locale.tr("Disable", "停用", "停用"),
                None,
                false,
                snap.busy,
                30.0,
                theme,
                move || b_dis.send(MobilePairingCommand::DisableMethod(kind)),
            ));
        }
        card = card.child(method_actions);
    }

    // Disable button for already-enabled Direct / SelfHostedRelay
    if matches!(
        kind,
        MobileConnectionEntryKind::Direct | MobileConnectionEntryKind::SelfHostedRelay
    ) && entry.enabled
    {
        let mut row = view().flex_row().items_center().gap(px(8.0));
        if entry.can_repair {
            let b_rep = bridge.clone();
            let label = entry
                .recovery_label
                .clone()
                .unwrap_or_else(|| locale.tr("Repair", "修复", "修復").to_string());
            row = row.child(secondary_btn(
                label,
                Some(icons::refresh()),
                snap.busy,
                true,
                28.0,
                theme,
                move || b_rep.send(MobilePairingCommand::RepairMethod(kind)),
            ));
        }
        let b_dis = bridge.clone();
        row = row.child(ghost_btn(
            locale.tr("Disable", "停用", "停用"),
            None,
            false,
            snap.busy,
            28.0,
            theme,
            move || b_dis.send(MobilePairingCommand::DisableMethod(kind)),
        ));
        card = card.child(row);
    }

    // Permission selector (shared across all methods)
    card = card.child(render_permission_selector(
        snap.permission,
        snap.busy,
        true,
        locale,
        theme,
        bridge.clone(),
    ));

    // Primary pairing CTA + subtle Disable All
    let b_start = bridge.clone();
    let start_label = if is_lan {
        locale.tr("Start local pairing", "开始局域网配对", "開始區域網路配對")
    } else {
        locale.tr("Generate QR code", "生成配对二维码", "產生配對 QR 碼")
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
        .pt(px(4.0))
        .child(primary_btn(
            start_label,
            Some(start_icon),
            snap.busy || !snap.can_start_pairing || entry.unavailable,
            34.0,
            theme,
            move || b_start.send(MobilePairingCommand::StartPairing),
        ));

    if snap.any_remote_enabled {
        footer_row = footer_row.child(danger_btn(
            locale.tr("Disable all", "全部停用", "全部停用"),
            None,
            false,
            snap.busy,
            30.0,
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
            "View sessions and approve or reject tool calls from your phone.",
            "查看会话并在手机端审批或拒绝工具调用。",
            "檢視工作階段並在手機端核准或拒絕工具呼叫。",
        ),
        MobilePairingPermission::FullControl => locale.tr(
            "Send messages, approve tool calls, and control workspaces from your phone.",
            "可在手机端发送消息、审批工具调用并完整操作工作区。",
            "可在手機端傳送訊息、核准工具呼叫並完整操作工作區。",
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
            32.0,
            theme,
            move |idx| {
                bridge.send(MobilePairingCommand::SetPermission(
                    MobilePairingPermission::from_index(idx),
                ));
            },
        ))
        .child(text(desc).text_size(px(11.0)).text_color(theme.fg_muted))
}

fn render_pairing_page(
    snap: &MobilePairingSnapshot,
    theme: TopbarTheme,
    copied_link: Signal<bool>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    if let Some(offer) = snap.active_offer.as_ref() {
        return render_qr_offer_sheet(snap, offer, theme, copied_link, bridge);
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
    theme: TopbarTheme,
    copied_link: Signal<bool>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;
    let terminal = offer.claimed || offer.expired || offer.canceled;

    let mut card = tonal_card(theme).p(px(18.0)).gap(px(14.0));

    // Top row: Back + title + countdown pill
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
                    .gap(px(8.0))
                    .child(icon_btn(
                        icons::chevron_left(),
                        28.0,
                        15.0,
                        theme.fg_secondary,
                        Some(theme.tile_bg()),
                        false,
                        theme,
                        move || {
                            b_back.send(MobilePairingCommand::SelectPage(MobilePairingPage::Setup))
                        },
                    ))
                    .child(
                        text(locale.tr(
                            "Scan with Vibex Mobile",
                            "使用 Vibex 移动端扫码",
                            "使用 Vibex 行動端掃碼",
                        ))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                    ),
            )
            .child(status_pill(
                offer.countdown_label.clone(),
                timer_tone,
                true,
                theme,
            )),
    );

    // Visual countdown progress bar (when live)
    if !terminal && offer.total_seconds > 0 {
        let ratio = (offer.remaining_seconds as f32 / offer.total_seconds as f32).clamp(0.0, 1.0);
        card = card.child(
            view()
                .w_full()
                .h(px(4.0))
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

    // Center hero: QR card OR terminal state card
    if offer.claimed {
        card = card.child(
            view()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .w_full()
                .py(px(28.0))
                .px(px(16.0))
                .rounded(px(12.0))
                .bg(theme.tinted_plate(theme.success))
                .child(icon_badge(
                    icons::check(),
                    44.0,
                    22.0,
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
                        "Your mobile device now has encrypted access to this desktop runtime.",
                        "移动设备已与当前桌面端建立加密连接。",
                        "行動裝置已與目前桌面端建立加密連線。",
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
                        "Generate a fresh code to pair another device.",
                        "重新生成新的二维码以继续配对。",
                        "重新產生新的 QR 碼以繼續配對。",
                    )
                    .to_string(),
            ),
            theme,
        ));
    } else if let Some(matrix) = offer.qr.clone() {
        let frame_px = matrix.size_px as f32 + 16.0;
        let qr_block = view()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .w_full()
            .py(px(6.0))
            .child(
                view()
                    .size(px(frame_px))
                    .p(px(8.0))
                    .rounded(px(14.0))
                    .items_center()
                    .justify_center()
                    .bg(rgb(0xFFFFFF))
                    .shadow_md()
                    .child(render_qr_canvas(matrix)),
            )
            .child(
                text(locale.tr(
                    "Open Vibex Mobile → Scan QR code to connect securely.",
                    "打开 Vibex 移动端 → 扫描上方二维码即可安全配对。",
                    "開啟 Vibex 行動端 → 掃描上方 QR 碼即可安全配對。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .text_center(),
            );
        card = card.child(qr_block);
    }

    // Transport switcher pills (if multiple routes offered)
    if offer.transport_options.len() > 1 {
        let b_tr = bridge.clone();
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
        card = card.child(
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
                            b_tr.send(MobilePairingCommand::SelectOfferTransport(idx));
                        }
                    },
                )),
        );
    }

    // Permission selector (locked while busy/terminal)
    card = card.child(render_permission_selector(
        offer.permission,
        snap.busy || terminal,
        true,
        locale,
        theme,
        bridge.clone(),
    ));

    // Action bar
    let mut actions = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .w_full()
        .pt(px(2.0));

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
        let is_copied = copied_link.get();
        let b_copy = bridge.clone();
        let b_regen = bridge.clone();
        let b_cancel = bridge;
        let mut left = view().flex_row().items_center().gap(px(8.0));
        if offer.can_copy_link && !terminal {
            left = left.child(secondary_btn(
                if is_copied {
                    locale.tr("Copied link", "已复制链接", "已複製連結")
                } else {
                    locale.tr("Copy pairing link", "复制配对链接", "複製配對連結")
                },
                Some(if is_copied {
                    icons::check()
                } else {
                    icons::link()
                }),
                snap.busy,
                true,
                32.0,
                theme,
                move || {
                    copied_link.set(true);
                    b_copy.send(MobilePairingCommand::CopyPairingLink);
                },
            ));
        }
        left = left.child(secondary_btn(
            locale.tr("Regenerate", "重新生成", "重新產生"),
            Some(icons::refresh()),
            snap.busy || !offer.can_regenerate,
            true,
            32.0,
            theme,
            move || {
                copied_link.set(false);
                b_regen.send(MobilePairingCommand::RegenerateOffer);
            },
        ));
        actions = actions.child(left).child(ghost_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            false,
            snap.busy,
            32.0,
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

    let mut card = tonal_card(theme).p(px(18.0)).gap(px(14.0));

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
                    .gap(px(8.0))
                    .child(icon_btn(
                        icons::chevron_left(),
                        28.0,
                        15.0,
                        theme.fg_secondary,
                        Some(theme.tile_bg()),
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
            .child(status_pill(
                window.countdown_label.clone(),
                timer_tone,
                true,
                theme,
            )),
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
            .py(px(10.0));
        for (idx, ch) in digits.iter().enumerate() {
            if idx == 3 {
                code_row = code_row.child(view().w(px(10.0)));
            }
            let mut digit_txt = text(ch.to_string())
                .text_size(px(24.0))
                .font_weight(FontWeight::BOLD)
                .tabular_nums()
                .text_color(theme.fg);
            if let Some(cf) = code_font.clone() {
                digit_txt = digit_txt.font_family(cf);
            }
            code_row = code_row.child(
                view()
                    .w(px(40.0))
                    .h(px(48.0))
                    .rounded(px(10.0))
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
                        "Confirm this 6-digit code matches the one shown on your mobile device before approving.",
                        "批准前，请确认该 6 位验证码与移动设备上显示的一致。",
                        "核准前，請確認此 6 位數驗證碼與行動裝置上顯示的一致。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .text_center(),
                ),
        );
    } else {
        card = card.child(
            text(locale.tr(
                "Open Vibex Mobile on the same Wi-Fi network and select this computer. A 6-digit verification code will appear here once it connects.",
                "在同一 Wi-Fi 下打开 Vibex 移动端并选择本台电脑，设备连接后此处将显示 6 位验证码。",
                "在相同 Wi-Fi 下開啟 Vibex 行動端並選擇此電腦，裝置連線後此處將顯示 6 位數驗證碼。",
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
                .py(px(14.0))
                .items_center()
                .gap(px(4.0))
                .child(
                    text(locale.tr(
                        "Waiting for your mobile device…",
                        "正在等待移动设备发起配对请求…",
                        "正在等待行動裝置發起配對請求…",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                ),
        );
    } else {
        let mut req_col = view().flex_col().gap(px(8.0)).w_full();
        for req in &window.requests {
            let rid_a = req.request_id.clone();
            let rid_r = req.request_id.clone();
            let b_app = bridge.clone();
            let b_rej = bridge.clone();
            let sub = [req.platform.as_deref(), req.remote_addr.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");

            req_col = req_col.child(
                tonal_tile(theme)
                    .p(px(12.0))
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
                                    .font_weight(FontWeight::SEMIBOLD)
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
                            .child(secondary_btn(
                                locale.tr("Reject", "拒绝", "拒絕"),
                                None,
                                snap.busy,
                                false,
                                30.0,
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
                                30.0,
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
        card = card.child(req_col);
    }

    let b_cancel = bridge;
    card.child(
        view()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .child(secondary_btn(
                locale.tr("Cancel pairing", "取消配对", "取消配對"),
                None,
                snap.busy,
                true,
                32.0,
                theme,
                move || b_cancel.send(MobilePairingCommand::CancelLanWindow { zero_config }),
            )),
    )
}

fn render_devices_page(
    snap: &MobilePairingSnapshot,
    theme: TopbarTheme,
    confirm_modal: Signal<PairingConfirmModal>,
    rename_draft: Signal<String>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let locale = snap.locale;

    let b_ref = bridge.clone();
    let refresh_tip = locale.tr("Refresh devices", "刷新设备列表", "重新整理裝置清單");
    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .w_full()
        .pb(px(10.0))
        .child(
            text(snap.device_summary.clone())
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
        )
        .child(
            icon_btn(
                icons::refresh(),
                28.0,
                14.0,
                theme.fg_secondary,
                Some(theme.card_bg()),
                snap.devices_loading,
                theme,
                move || b_ref.send(MobilePairingCommand::RefreshDevices),
            )
            .tooltip(tonal_tooltip(refresh_tip, theme)),
        );

    let mut col = view().flex_col().w_full().gap(px(8.0)).child(header);

    if snap.devices.is_empty() {
        col = col.child(tonal_card(theme).child(empty_state(
            icons::smartphone(),
            locale.tr("No paired devices yet", "暂无已配对设备", "尚無已配對裝置"),
            Some(
                locale
                    .tr(
                        "Switch to Connect and scan the QR code or use local network discovery to pair a phone.",
                        "切换到「连接配对」，扫描二维码或使用局域网发现配对你的手机。",
                        "切換至「連接配對」，掃描 QR 碼或使用區域網路探索配對你的手機。",
                    )
                    .to_string(),
            ),
            theme,
        )));
        return col;
    }

    for dev in &snap.devices {
        col = col.child(render_paired_device_card(
            dev,
            locale,
            theme,
            confirm_modal,
            rename_draft,
            bridge.clone(),
        ));
    }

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

fn render_paired_device_card(
    dev: &PairedDeviceItem,
    locale: TopbarLocale,
    theme: TopbarTheme,
    confirm_modal: Signal<PairingConfirmModal>,
    rename_draft: Signal<String>,
    bridge: Arc<MobilePairingBridge>,
) -> View {
    let status_color = dev.status_tone.color(theme);
    let mut card = tonal_card(theme).p(px(12.0)).gap(px(10.0));

    // Top row: icon + identity + status pill
    let mut top = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .w_full()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(icon_badge(
                    icons::smartphone(),
                    34.0,
                    16.5,
                    if dev.online {
                        theme.status_pill_bg(theme.success)
                    } else {
                        theme.tile_bg()
                    },
                    if dev.online {
                        theme.success
                    } else {
                        theme.fg_muted
                    },
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(dev.name.clone())
                                        .min_w(px(0.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(neutral_badge(dev.permission_label.clone(), true, theme)),
                        )
                        .child(
                            text(dev.activity_label.clone())
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        );

    top = top.child(status_pill(
        dev.status_label.clone(),
        status_color,
        true,
        theme,
    ));
    card = card.child(top);

    // Optional Phone Virtual Screen control strip
    if dev.phone_control_present {
        let did = dev.device_id.clone();
        let b_phone = bridge;
        let mut phone_strip = tonal_tile(theme)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(7.5));

        let mut left_p = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w(px(0.0))
            .child(
                text(locale.tr("Phone control", "手机控制", "手機控制"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            );
        if let Some((pill_text, pill_tone)) = dev.phone_vscreen_pill.as_ref() {
            left_p = left_p.child(status_pill(
                pill_text.clone(),
                pill_tone.color(theme),
                true,
                theme,
            ));
        }
        phone_strip = phone_strip.child(left_p).child(tonal_switch(
            dev.phone_control_allowed,
            dev.mutation_busy || dev.revoked,
            theme,
            move |next| {
                b_phone.send(MobilePairingCommand::SetPhoneControlAllowed {
                    device_id: did.clone(),
                    allowed: next,
                });
            },
        ));
        card = card.child(phone_strip);
    }

    // Footer action row: Rename | Revoke / Restore | Delete
    let did_ren = dev.device_id.clone();
    let name_ren = dev.name.clone();
    let did_rev = dev.device_id.clone();
    let name_rev = dev.name.clone();
    let did_del = dev.device_id.clone();
    let name_del = dev.name.clone();
    let is_revoked = dev.revoked;

    let mut action_row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .w_full();

    let mut left_btns = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(ghost_btn(
            locale.tr("Rename", "重命名", "重新命名"),
            Some(icons::pencil()),
            false,
            dev.mutation_busy,
            26.0,
            theme,
            move || {
                rename_draft.set(name_ren.clone());
                confirm_modal.set(PairingConfirmModal::RenameDevice {
                    device_id: did_ren.clone(),
                });
            },
        ));

    if dev.revoked {
        left_btns = left_btns.child(secondary_btn(
            locale.tr("Restore", "恢复访问", "恢復存取"),
            Some(icons::rotate_ccw()),
            dev.mutation_busy,
            true,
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
        left_btns = left_btns.child(danger_btn(
            locale.tr("Revoke", "撤销访问", "撤銷存取"),
            None,
            false,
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

    action_row = action_row.child(left_btns).child(danger_btn(
        locale.tr("Delete", "删除记录", "刪除記錄"),
        Some(icons::trash()),
        false,
        dev.mutation_busy,
        26.0,
        theme,
        move || {
            confirm_modal.set(PairingConfirmModal::DeleteDevice {
                device_id: did_del.clone(),
                name: name_del.clone(),
                revoked: is_revoked,
            });
        },
    ));

    card.child(action_row)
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
            let body = match locale {
                TopbarLocale::ZhCn => format!(
                    "Tailscale Serve 需要确认通过 HTTPS 端口 {port} 暴露当前桌面实例。确认后将立即启用该端口。"
                ),
                TopbarLocale::ZhTw => format!(
                    "Tailscale Serve 需要確認透過 HTTPS 連接埠 {port} 公開目前桌面實例。確認後將立即啟用該連接埠。"
                ),
                _ => format!(
                    "Tailscale Serve needs confirmation to expose this desktop on HTTPS port {port}. Confirm to continue."
                ),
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
        PairingConfirmModal::DisableAll => {
            let b_ok = bridge;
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
                    text(locale.tr(
                        "Turns off Relay, Tailscale Serve, and Direct HTTPS. Mobile devices will disconnect until you re-enable a route.",
                        "将关闭 Relay、Tailscale Serve 与直连 HTTPS。移动端连接会断开，直到你重新启用任一方式。",
                        "將關閉 Relay、Tailscale Serve 與直連 HTTPS。行動端連線會中斷，直到你重新啟用任一方式。",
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
                    text(format!(
                        "{} “{name}”?",
                        locale.tr("Revoke access for", "撤销设备访问权限", "撤銷裝置存取權限")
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
                    text(format!(
                        "{} “{name}”?",
                        locale.tr("Restore access for", "恢复设备访问权限", "恢復裝置存取權限")
                    ))
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Allows this device to reconnect with its existing credential without pairing again.",
                        "允许该设备使用原有凭据重新连接，无需再次扫码配对。",
                        "允許該裝置使用原有憑證重新連線，無需再次掃碼配對。",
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
                    text(format!(
                        "{} “{name}”?",
                        locale.tr("Delete device", "删除设备", "刪除裝置")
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
    let scrim = if theme.dark {
        rgba(0x000000A6)
    } else {
        rgba(0x0F172A66)
    };
    view()
        .absolute()
        .inset(px(0.0))
        .z_index(40)
        .items_center()
        .justify_center()
        .bg(scrim)
        .on_press(move |_: &PressEvent| on_dismiss())
        .child(card.on_press(|_ev: &PressEvent| {}))
}
