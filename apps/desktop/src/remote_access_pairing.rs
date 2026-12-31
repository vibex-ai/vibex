use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::Arc,
    time::Duration,
};

use futures_util::StreamExt as _;
use gpui::{
    Anchor, App, ClipboardItem, Context, Entity, FocusHandle, IntoElement, Render, SharedString,
    Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, ColorName, Theme, WindowExt as _, notification::NotificationType,
};
use qrcode::{Color as QrColor, EcLevel, QrCode};
#[cfg(feature = "e2e-test-support")]
use serde::{Deserialize, Serialize};
use url::Url;
use vibex_backend::{DeviceBackend, MutationRequest, PhoneBackend};
use vibex_core::{
    DeviceId, RemoteAuditListRequest, RemoteCancelPairingOfferRequest,
    RemoteConnectivityClaimedEntryRequest, RemoteConnectivityEnableRequest,
    RemoteConnectivityMethod, RemoteConnectivitySnapshot, RemoteCreatePairingOfferRequest,
    RemoteCreatePairingOfferResponse, RemoteDeleteDeviceRequest, RemoteDeviceDetail,
    RemoteDevicePermissionLevel, RemoteDeviceStatus, RemoteLanPairingDecision,
    RemoteLanPairingRequestState, RemoteLanPairingWindowSnapshot, RemoteMethodState,
    RemotePairingOfferStatusRequest, RemotePairingOfferSummary, RemotePairingTransport,
    RemoteRecoveryAction, RemoteRenameDeviceRequest, RemoteRestoreDeviceRequest,
    RemoteRevokeDeviceRequest, RemoteStartLanPairingRequest, RequestId, VibexError, VibexResult,
    unix_timestamp_ms,
};
#[cfg(feature = "e2e-test-support")]
use vibex_desktop_runtime::DesktopRuntime;
use vibex_desktop_runtime::normalize_https_origin;
use vibex_phone::{PhoneControlState, PhoneDeviceInfo};
use vibex_topbar_ui::{
    ConnectionEntryItem, LanPairingRequestItem, LanPairingWindowSnapshot,
    MobileConnectionEntryKind, MobilePairingBridge, MobilePairingCommand, MobilePairingPage,
    MobilePairingPermission, MobilePairingRoot, MobilePairingSnapshot, PairedDeviceItem,
    PairedDeviceKind, PairingOfferSnapshot, PairingOfferTransportOption, PairingTone, QrCodeMatrix,
};

use crate::{
    gpui_ext::DOCS_REMOTE_MOBILE_URL,
    hint_layer::{self, hint_notification},
    locale, theme,
    topbar_nsh::{
        TopbarNshEnv, build_topbar_theme_palette, current_topbar_appearance, current_topbar_locale,
        mount_topbar_nsh_view,
    },
};

const PAIRING_OFFER_TTL_MS: u32 = 90_000;
const OFFER_POLL_INTERVAL: Duration = Duration::from_millis(500);
const QR_QUIET_ZONE_MODULES: usize = 4;
const QR_MIN_MODULE_SCALE: usize = 2;
const QR_MAX_MODULE_SCALE: usize = 4;
const QR_TARGET_MAX_SIZE_PX: usize = 340;
const DIALOG_MAX_WIDTH: f32 = 760.0;
const DIALOG_RADIUS: f32 = 16.0;
/// The trust store clamps an audit read to this many records, so the count the
/// dialog shows is a floor rather than a total once it is reached.
const DEVICE_AUDIT_COUNT_LIMIT: u32 = 500;
/// Paired devices one page holds. The trust store has no paged read, so the
/// dialog loads the registry once and windows it here.
const DEVICE_PAGE_SIZE: usize = 6;
/// How often the device list re-reads which devices are connected. Presence is
/// a live fact that changes without any trust-store write, so the list polls it
/// while it is open rather than showing the state it saw when the dialog opened.
const DEVICE_PRESENCE_POLL_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteAccessMutation {
    Enable(RemoteConnectivityMethod),
    Disable(RemoteConnectivityMethod),
    Repair(RemoteConnectivityMethod),
    DisableAll,
    CreateOffer,
    RegenerateOffer,
    CancelOffer,
    CancelLanPairing,
    ApproveLanPairing,
    RejectLanPairing,
    StartZeroConfigPairing,
    CancelZeroConfigPairing,
    ApproveZeroConfigPairing,
    RejectZeroConfigPairing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteAccessEntry {
    /// The relay the product ships with. It runs through the same controller
    /// path as a self-hosted relay, but its origin is built in, so this entry
    /// never shows or edits an address.
    OfficialRelay,
    /// Local-network pairing, which is a way to reach this runtime from
    /// elsewhere on the network.
    LocalNetwork,
    TailscaleServe,
    Direct,
    SelfHostedRelay,
}

/// Connection methods that require an operator-supplied origin URL.
const ADVANCED_CONNECTION_ENTRIES: [RemoteAccessEntry; 2] = [
    RemoteAccessEntry::Direct,
    RemoteAccessEntry::SelfHostedRelay,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteAccessPage {
    Setup,
    Devices,
    Pairing,
}

impl RemoteAccessEntry {
    fn from_remote_method(method: RemoteConnectivityMethod) -> Self {
        match method {
            RemoteConnectivityMethod::TailscaleServe => Self::TailscaleServe,
            RemoteConnectivityMethod::Direct => Self::Direct,
            RemoteConnectivityMethod::SelfHostedRelay => Self::SelfHostedRelay,
        }
    }

    fn remote_method(self) -> Option<RemoteConnectivityMethod> {
        match self {
            // The official relay is the self-hosted relay method with a
            // built-in origin; only the presentation differs.
            Self::OfficialRelay | Self::SelfHostedRelay => {
                Some(RemoteConnectivityMethod::SelfHostedRelay)
            }
            Self::TailscaleServe => Some(RemoteConnectivityMethod::TailscaleServe),
            Self::Direct => Some(RemoteConnectivityMethod::Direct),
            Self::LocalNetwork => None,
        }
    }

    /// True when this entry is served by the built-in relay origin rather than
    /// an address the operator typed.
    fn uses_builtin_relay_origin(self) -> bool {
        matches!(self, Self::OfficialRelay)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteAccessAction {
    Refresh,
    SelectConnectionEntry(RemoteAccessEntry),
    EnableMethod(RemoteConnectivityMethod),
    ConfirmTailscalePort(u16),
    DisableMethod(RemoteConnectivityMethod),
    RepairMethod(RemoteConnectivityMethod),
    DisableAll,
    SetPermission(RemoteDevicePermissionLevel),
    SetZeroConfigPermission(RemoteDevicePermissionLevel),
    CreateOffer,
    RegenerateOffer,
    CancelOffer,
    DismissOffer,
    SelectEntry(RemoteConnectivityMethod),
    CopyLink,
    CancelLanPairing,
    ApproveLanPairing(RequestId),
    RejectLanPairing(RequestId),
    StartZeroConfigPairing,
    CancelZeroConfigPairing,
    ApproveZeroConfigPairing(RequestId),
    RejectZeroConfigPairing(RequestId),
    ShowSetup,
    ShowDevices,
    ShowPairing,
    RefreshDevices,
    SelectDevicePage(usize),
    RevokeDevice(String),
    RestoreDevice(String),
    DeleteDevice(String),
    RenameDevice {
        device_id: String,
        display_name: String,
    },
    SetPhoneControlAllowed {
        device_id: String,
        allowed: bool,
    },
}

#[derive(Clone, PartialEq, Eq)]
struct PairingEntry {
    method: RemoteConnectivityMethod,
}

struct PrivateOfferMaterial {
    launch_fragment: String,
    launch_url: Url,
    qr_matrix: QrCodeMatrix,
    qr_size_px: u32,
}

struct ActivePairingOffer {
    summary: RemotePairingOfferSummary,
    entries: Vec<PairingEntry>,
    selected_entry: RemoteConnectivityMethod,
    qr_size_px: u32,
    private: Option<PrivateOfferMaterial>,
}

impl ActivePairingOffer {
    fn from_response(
        response: RemoteCreatePairingOfferResponse,
        preferred_entry: Option<RemoteConnectivityMethod>,
        fallback_entry: Option<RemoteConnectivityMethod>,
    ) -> VibexResult<Self> {
        let entries = pairing_entries(&response.offer.summary);
        let selected_entry = preferred_pairing_entry(&entries, preferred_entry, fallback_entry)
            .ok_or_else(|| {
                VibexError::capability(
                    "remote_pairing_routes_unavailable",
                    "pairing offer has no usable mobile entry",
                )
            })?;
        let private = compose_private_offer(selected_entry, response.launch_fragment)?;
        let qr_size_px = private.qr_size_px;
        Ok(Self {
            summary: response.offer.summary,
            entries,
            selected_entry,
            qr_size_px,
            private: Some(private),
        })
    }

    fn offer_id(&self) -> &RequestId {
        &self.summary.offer_id
    }

    fn select_entry(&mut self, method: RemoteConnectivityMethod) -> VibexResult<()> {
        if self.selected_entry == method {
            return Ok(());
        }
        if !self.entries.iter().any(|entry| entry.method == method) {
            return Err(VibexError::validation(
                "remote_pairing_entry_not_offered",
                "selected pairing entry is not part of the offer",
            ));
        }
        let launch_fragment = self
            .private
            .as_ref()
            .map(|private| private.launch_fragment.clone())
            .ok_or_else(|| {
                VibexError::conflict(
                    "remote_pairing_offer_unavailable",
                    "pairing offer is no longer available",
                )
            })?;
        let private = compose_private_offer(method, launch_fragment)?;
        self.qr_size_px = private.qr_size_px;
        self.private = Some(private);
        self.selected_entry = method;
        Ok(())
    }

    fn apply_status(&mut self, summary: RemotePairingOfferSummary, now_ms: i64) {
        if summary.offer_id != self.summary.offer_id {
            return;
        }
        self.summary = summary;
        if self.is_terminal(now_ms) {
            self.private = None;
        }
    }

    fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.summary.expires_at_ms
    }

    fn is_terminal(&self, now_ms: i64) -> bool {
        self.summary.canceled || self.summary.claimed_device_id.is_some() || self.is_expired(now_ms)
    }

    fn remaining_seconds(&self, now_ms: i64) -> u64 {
        self.summary
            .expires_at_ms
            .saturating_sub(now_ms)
            .saturating_add(999)
            .div_euclid(1_000) as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteAccessSafeSnapshot {
    has_connectivity_snapshot: bool,
    method_count: usize,
    available_entry_count: usize,
    selected_method: RemoteConnectivityMethod,
    permission: RemoteDevicePermissionLevel,
    pending: Option<RemoteAccessMutation>,
    has_offer: bool,
    has_qr: bool,
    offer_claimed: bool,
    offer_canceled: bool,
    error_code: Option<String>,
}

#[cfg(feature = "e2e-test-support")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessPairingE2eMethodSnapshot {
    pub method: RemoteConnectivityMethod,
    pub desired_enabled: bool,
    pub state: RemoteMethodState,
    pub candidate_available: bool,
    pub https_port: Option<u16>,
    pub recovery_action: RemoteRecoveryAction,
    pub error_code: Option<String>,
}

#[cfg(feature = "e2e-test-support")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAccessPairingE2eOfferStatus {
    None,
    Active,
    Claimed,
    Canceled,
    Expired,
}

#[cfg(feature = "e2e-test-support")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessPairingE2eSnapshot {
    pub schema_version: &'static str,
    pub has_connectivity_snapshot: bool,
    pub desired_enabled: bool,
    pub running: bool,
    pub generation: u64,
    pub methods: Vec<RemoteAccessPairingE2eMethodSnapshot>,
    pub active_route: Option<RemoteConnectivityMethod>,
    pub selected_method: RemoteConnectivityMethod,
    pub selected_entry: Option<RemoteConnectivityMethod>,
    pub permission: RemoteDevicePermissionLevel,
    pub pending_action: Option<&'static str>,
    pub available_entry_count: usize,
    pub offer_status: RemoteAccessPairingE2eOfferStatus,
    pub has_qr: bool,
    pub proposed_tailscale_port: Option<u16>,
    pub error_code: Option<String>,
}

#[cfg(feature = "e2e-test-support")]
#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemoteAccessPairingE2eAction {
    Refresh,
    SelectMethod {
        method: RemoteConnectivityMethod,
    },
    ConfigureOrigin {
        method: RemoteConnectivityMethod,
        origin: String,
    },
    EnableMethod {
        method: RemoteConnectivityMethod,
    },
    ConfirmTailscalePort {
        port: u16,
    },
    DisableMethod {
        method: RemoteConnectivityMethod,
    },
    RepairMethod {
        method: RemoteConnectivityMethod,
    },
    DisableAll,
    SetPermission {
        permission: RemoteDevicePermissionLevel,
    },
    CreateOffer,
    RegenerateOffer,
    CancelOffer,
    SelectEntry {
        method: RemoteConnectivityMethod,
    },
}

struct PairingViewState {
    connectivity: Option<RemoteConnectivitySnapshot>,
    page: RemoteAccessPage,
    selected_method: RemoteConnectivityMethod,
    selected_entry: RemoteAccessEntry,
    /// True when the built-in official relay reports its traffic quota is exhausted.
    official_relay_limit_exceeded: bool,
    permission: RemoteDevicePermissionLevel,
    zero_config_permission: RemoteDevicePermissionLevel,
    active_offer: Option<ActivePairingOffer>,
    active_lan_window: Option<RemoteLanPairingWindowSnapshot>,
    active_zero_config_window: Option<RemoteLanPairingWindowSnapshot>,
    pending: Option<RemoteAccessMutation>,
    error_code: Option<String>,
    notice: Option<RemoteAccessNotice>,
    devices: Vec<RemoteDeviceDetail>,
    devices_loaded: bool,
    devices_error: Option<String>,
    device_page: usize,
    audit_count: usize,
    audit_count_capped: bool,
    revoking_device: Option<String>,
    restoring_device: Option<String>,
    deleting_device: Option<String>,
    renaming_device: Option<String>,
    /// Device ids with a live connection, refreshed by the presence poll while
    /// the device list is open.
    connected_devices: BTreeSet<String>,
    /// Per-device virtual-screen readiness and PC-side allowlist state.
    phone_devices: BTreeMap<String, PhoneDeviceInfo>,
    /// Pending Tailscale HTTPS port confirmation prompt surfaced in NSH.
    tailscale_port_prompt: Option<u16>,
}

/// One light hint the Remote Access page has to show.
///
/// The hint is an answer to something the user just did — a pairing link copied,
/// a device paired, a pairing stopped — so it is announced on the notification
/// layer instead of occupying a banner in the page until the next action clears
/// it. The tone is kept because a failed clipboard write is not a success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RemoteAccessNotice {
    message: &'static str,
    tone: RemoteAccessNoticeTone,
}

impl RemoteAccessNotice {
    fn success(message: &'static str) -> Self {
        Self {
            message,
            tone: RemoteAccessNoticeTone::Success,
        }
    }

    fn error(message: &'static str) -> Self {
        Self {
            message,
            tone: RemoteAccessNoticeTone::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteAccessNoticeTone {
    Success,
    Error,
}

/// Names the Remote Access hint on the notification layer, so a newer hint
/// replaces the one still on screen instead of stacking behind it.
struct RemoteAccessNoticeNotification;

impl Default for PairingViewState {
    fn default() -> Self {
        Self {
            connectivity: None,
            page: RemoteAccessPage::Setup,
            selected_method: RemoteConnectivityMethod::SelfHostedRelay,
            selected_entry: RemoteAccessEntry::OfficialRelay,
            official_relay_limit_exceeded: false,
            permission: RemoteDevicePermissionLevel::ReadOnly,
            zero_config_permission: RemoteDevicePermissionLevel::ReadOnly,
            active_offer: None,
            active_lan_window: None,
            active_zero_config_window: None,
            pending: None,
            error_code: None,
            notice: None,
            devices: Vec::new(),
            devices_loaded: false,
            devices_error: None,
            device_page: 1,
            audit_count: 0,
            audit_count_capped: false,
            revoking_device: None,
            restoring_device: None,
            deleting_device: None,
            renaming_device: None,
            connected_devices: BTreeSet::new(),
            phone_devices: BTreeMap::new(),
            tailscale_port_prompt: None,
        }
    }
}

impl PairingViewState {
    fn apply_connectivity(&mut self, snapshot: RemoteConnectivitySnapshot) {
        let official_snapshot = snapshot
            .method(RemoteConnectivityMethod::SelfHostedRelay)
            .filter(|method| {
                entry_owns_relay_snapshot(
                    RemoteAccessEntry::OfficialRelay,
                    method.origin.as_deref(),
                )
            });
        let official_exhausted = official_snapshot.is_some_and(|method| {
            method.error_code.as_deref()
                == Some(vibex_core::RelayErrorCode::TrafficLimitExceeded.as_str())
        });
        let official_online =
            official_snapshot.is_some_and(|method| method.state == RemoteMethodState::Online);
        self.connectivity = Some(snapshot);
        if official_exhausted {
            self.set_official_relay_limit_exceeded(true);
        } else if official_online {
            self.set_official_relay_limit_exceeded(false);
        }
    }

    fn is_connection_entry_selectable(&self, entry: RemoteAccessEntry) -> bool {
        !(entry == RemoteAccessEntry::OfficialRelay && self.official_relay_limit_exceeded)
    }

    fn fallback_connection_entry(&self) -> RemoteAccessEntry {
        if let Some(connectivity) = self.connectivity.as_ref() {
            if connectivity
                .method(RemoteConnectivityMethod::TailscaleServe)
                .is_some_and(|method| method.state == RemoteMethodState::Online)
            {
                return RemoteAccessEntry::TailscaleServe;
            }
            if connectivity
                .method(RemoteConnectivityMethod::Direct)
                .is_some_and(|method| method.state == RemoteMethodState::Online)
            {
                return RemoteAccessEntry::Direct;
            }
            if connectivity
                .method(RemoteConnectivityMethod::SelfHostedRelay)
                .is_some_and(|method| {
                    method.state == RemoteMethodState::Online
                        && entry_owns_relay_snapshot(
                            RemoteAccessEntry::SelfHostedRelay,
                            method.origin.as_deref(),
                        )
                })
            {
                return RemoteAccessEntry::SelfHostedRelay;
            }
        }
        RemoteAccessEntry::LocalNetwork
    }

    fn set_official_relay_limit_exceeded(&mut self, exceeded: bool) {
        self.official_relay_limit_exceeded = exceeded;
        if exceeded && self.selected_entry == RemoteAccessEntry::OfficialRelay {
            let fallback = self.fallback_connection_entry();
            self.select_connection_entry(fallback);
        }
    }

    fn connection_entry_status(&self, entry: RemoteAccessEntry) -> (&'static str, ColorName) {
        if entry == RemoteAccessEntry::LocalNetwork {
            if self.active_zero_config_window.is_some() {
                return (
                    locale::text("Discovering", "发现中", "發現中"),
                    ColorName::Green,
                );
            }
            return (
                locale::text("On demand", "按需开启", "按需開啟"),
                ColorName::Neutral,
            );
        }
        if entry == RemoteAccessEntry::OfficialRelay && self.official_relay_limit_exceeded {
            return (relay_traffic_limit_exceeded_pill_label(), ColorName::Red);
        }
        let Some(method) = entry.remote_method() else {
            return (
                method_state_label(RemoteMethodState::Disabled),
                ColorName::Neutral,
            );
        };
        let snapshot = self
            .connectivity
            .as_ref()
            .and_then(|connectivity| connectivity.method(method));
        // The relay method backs two rows, so a row only reports a relay that is
        // its own: the official row reports the built-in origin, and the
        // self-hosted row reports an operator address. Otherwise enabling the
        // built-in relay would light up the self-hosted row too.
        let owns_snapshot =
            entry_owns_relay_snapshot(entry, snapshot.and_then(|s| s.origin.as_deref()));
        if owns_snapshot
            && snapshot.and_then(|s| s.error_code.as_deref())
                == Some(vibex_core::RelayErrorCode::TrafficLimitExceeded.as_str())
        {
            return (relay_traffic_limit_exceeded_pill_label(), ColorName::Red);
        }
        // The Relay client waits these out and reconnects by itself, so the
        // row says why it is offline rather than reporting a failure.
        if owns_snapshot
            && let Some(label) = snapshot
                .and_then(|s| s.error_code.as_deref())
                .and_then(relay_refusal_pill_label)
        {
            return (label, ColorName::Amber);
        }
        let state = if owns_snapshot {
            snapshot.map_or(RemoteMethodState::Disabled, |snapshot| snapshot.state)
        } else {
            RemoteMethodState::Disabled
        };
        (method_state_label(state), method_state_color(state))
    }

    fn show_setup(&mut self) {
        self.page = RemoteAccessPage::Setup;
        self.error_code = None;
    }

    fn show_pairing(&mut self) {
        self.page = RemoteAccessPage::Pairing;
        self.error_code = None;
        if let Some(method) = self.selected_entry.remote_method()
            && let Some(offer) = self.active_offer.as_mut()
            && !offer.is_terminal(unix_timestamp_ms())
            && offer.entries.iter().any(|entry| entry.method == method)
        {
            let _ = offer.select_entry(method);
        }
    }

    fn show_devices(&mut self) {
        self.page = RemoteAccessPage::Devices;
        self.error_code = None;
    }

    /// Total pages the paired-device list is windowed into, never below one so
    /// the pager keeps a stable single-page state instead of disappearing.
    fn device_page_count(&self) -> usize {
        self.devices.len().div_ceil(DEVICE_PAGE_SIZE).max(1)
    }

    /// The slice of the registry the current page shows.
    fn device_page_slice(&self) -> &[RemoteDeviceDetail] {
        let start = self
            .device_page
            .saturating_sub(1)
            .saturating_mul(DEVICE_PAGE_SIZE);
        let end = start
            .saturating_add(DEVICE_PAGE_SIZE)
            .min(self.devices.len());
        self.devices.get(start..end).unwrap_or_default()
    }

    /// Selects a page, clamped so a shrinking list can never strand the pager
    /// on a page that no longer holds rows.
    fn select_device_page(&mut self, page: usize) {
        self.device_page = page.clamp(1, self.device_page_count());
    }

    /// Whether a device mutation is in flight. The list locks every per-row
    /// action while one runs, so a delete cannot race the revoke it depends on.
    fn device_mutation_pending(&self) -> bool {
        self.revoking_device.is_some()
            || self.restoring_device.is_some()
            || self.deleting_device.is_some()
            || self.renaming_device.is_some()
    }

    fn select_connection_entry(&mut self, entry: RemoteAccessEntry) {
        if !self.is_connection_entry_selectable(entry) {
            return;
        }
        if let Some(method) = entry.remote_method() {
            self.selected_method = method;
        }
        self.selected_entry = entry;
        self.error_code = None;
    }

    fn last_successful_pairing_entry(&self) -> Option<RemoteConnectivityMethod> {
        self.connectivity
            .as_ref()
            .and_then(|snapshot| snapshot.last_successful_pairing_entry)
    }

    fn preferred_entry(&self) -> Option<RemoteConnectivityMethod> {
        if self.page == RemoteAccessPage::Pairing {
            self.active_offer
                .as_ref()
                .map(|offer| offer.selected_entry)
                .or_else(|| self.selected_entry.remote_method())
        } else {
            self.selected_entry.remote_method()
        }
        .or(Some(self.selected_method))
    }

    fn install_offer(&mut self, response: RemoteCreatePairingOfferResponse) -> VibexResult<()> {
        let preferred = self.preferred_entry();
        let fallback = self.last_successful_pairing_entry();
        self.active_offer = None;
        let offer = ActivePairingOffer::from_response(response, preferred, fallback)?;
        self.permission = offer.summary.permission_level;
        self.active_offer = Some(offer);
        self.notice = None;
        Ok(())
    }

    fn can_regenerate_offer(&self) -> bool {
        self.active_offer.is_some() && self.pending.is_none()
    }

    fn can_start_zero_config_pairing(&self) -> bool {
        self.pending.is_none()
            && self.active_offer.is_none()
            && self.active_lan_window.is_none()
            && self.active_zero_config_window.is_none()
    }

    fn safe_snapshot(&self) -> RemoteAccessSafeSnapshot {
        let offer = self.active_offer.as_ref();
        RemoteAccessSafeSnapshot {
            has_connectivity_snapshot: self.connectivity.is_some(),
            method_count: self
                .connectivity
                .as_ref()
                .map_or(0, |snapshot| snapshot.methods.len()),
            available_entry_count: self.connectivity.as_ref().map_or(0, |snapshot| {
                snapshot
                    .methods
                    .iter()
                    .filter(|method| method.candidate_available)
                    .count()
            }),
            selected_method: self.selected_method,
            permission: self.permission,
            pending: self.pending,
            has_offer: offer.is_some(),
            has_qr: offer.and_then(|offer| offer.private.as_ref()).is_some(),
            offer_claimed: offer.is_some_and(|offer| offer.summary.claimed_device_id.is_some()),
            offer_canceled: offer.is_some_and(|offer| offer.summary.canceled),
            error_code: self.error_code.clone(),
        }
    }

    #[cfg(feature = "e2e-test-support")]
    fn e2e_snapshot(&self) -> RemoteAccessPairingE2eSnapshot {
        let safe = self.safe_snapshot();
        let now_ms = unix_timestamp_ms();
        let connectivity = self.connectivity.as_ref();
        let offer = self.active_offer.as_ref();
        let offer_status = match offer {
            None => RemoteAccessPairingE2eOfferStatus::None,
            Some(offer) if offer.summary.claimed_device_id.is_some() => {
                RemoteAccessPairingE2eOfferStatus::Claimed
            }
            Some(offer) if offer.summary.canceled => RemoteAccessPairingE2eOfferStatus::Canceled,
            Some(offer) if offer.is_expired(now_ms) => RemoteAccessPairingE2eOfferStatus::Expired,
            Some(_) => RemoteAccessPairingE2eOfferStatus::Active,
        };
        let proposed_tailscale_port = connectivity
            .and_then(|snapshot| snapshot.method(RemoteConnectivityMethod::TailscaleServe))
            .filter(|snapshot| snapshot.recovery_action == RemoteRecoveryAction::ConfirmPort)
            .and_then(|snapshot| snapshot.https_port);
        RemoteAccessPairingE2eSnapshot {
            schema_version: "remote-access-pairing-e2e.v1",
            has_connectivity_snapshot: safe.has_connectivity_snapshot,
            desired_enabled: connectivity.is_some_and(|snapshot| snapshot.desired_enabled),
            running: connectivity.is_some_and(|snapshot| snapshot.running),
            generation: connectivity.map_or(0, |snapshot| snapshot.generation),
            methods: connectivity
                .map(|snapshot| {
                    snapshot
                        .methods
                        .iter()
                        .map(|method| RemoteAccessPairingE2eMethodSnapshot {
                            method: method.method,
                            desired_enabled: method.desired_enabled,
                            state: method.state,
                            candidate_available: method.candidate_available,
                            https_port: method.https_port,
                            recovery_action: method.recovery_action,
                            error_code: method.error_code.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            active_route: connectivity.and_then(|snapshot| snapshot.active_route),
            selected_method: safe.selected_method,
            selected_entry: offer.map(|offer| offer.selected_entry),
            permission: safe.permission,
            pending_action: safe.pending.map(remote_access_mutation_name),
            available_entry_count: safe.available_entry_count,
            offer_status,
            has_qr: safe.has_qr,
            proposed_tailscale_port,
            error_code: safe.error_code,
        }
    }
}

enum RemoteAccessMutationOutcome {
    Connectivity(RemoteConnectivitySnapshot),
    DisabledAll(RemoteConnectivitySnapshot),
    OfferCreated(RemoteCreatePairingOfferResponse),
    OfferCreationFailed(VibexError),
    OfferCanceled,
    LanWindow(RemoteLanPairingWindowSnapshot),
    LanCanceled,
    ZeroConfigWindow(RemoteLanPairingWindowSnapshot),
    ZeroConfigCanceled,
}

struct OfferPollOutcome {
    summary: RemotePairingOfferSummary,
}

struct MobilePairingNshHost {
    bridge: Arc<MobilePairingBridge>,
    view: Entity<nsh_platform_gpui::AppView>,
    env: TopbarNshEnv,
    _command_task: Task<()>,
    last_snapshot: Option<MobilePairingSnapshot>,
}

pub(crate) struct RemoteAccessPairing {
    focus_handle: FocusHandle,
    device: Arc<dyn DeviceBackend>,
    phone: Option<Arc<dyn PhoneBackend>>,
    remote_target_label: Option<String>,
    active_transport_entries: Vec<MobileConnectionEntryKind>,
    state: PairingViewState,
    direct_origin_input: String,
    relay_origin_input: String,
    nsh_host: Option<MobilePairingNshHost>,
    measured_content_height: Option<(RemoteAccessPage, f32)>,
    last_applied_dialog_height: f32,
    close_dialog_requested: bool,
    closing_dialog: bool,
    refresh_task: Option<Task<()>>,
    official_relay_probe_task: Option<Task<()>>,
    devices_task: Option<Task<()>>,
    revoke_task: Option<Task<()>>,
    restore_task: Option<Task<()>>,
    delete_task: Option<Task<()>>,
    rename_task: Option<Task<()>>,
    presence_poll_task: Option<Task<()>>,
    mutation_task: Option<Task<()>>,
    offer_poll_task: Option<Task<()>>,
    lan_poll_task: Option<Task<()>>,
    zero_config_poll_task: Option<Task<()>>,
}

impl RemoteAccessPairing {
    fn new(
        device: Arc<dyn DeviceBackend>,
        phone: Option<Arc<dyn PhoneBackend>>,
        remote_target_label: Option<String>,
        active_transport_entries: Vec<MobileConnectionEntryKind>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(false),
            device,
            phone,
            remote_target_label,
            active_transport_entries,
            state: PairingViewState::default(),
            direct_origin_input: String::new(),
            relay_origin_input: String::new(),
            nsh_host: None,
            measured_content_height: None,
            last_applied_dialog_height: 0.0,
            close_dialog_requested: false,
            closing_dialog: false,
            refresh_task: None,
            official_relay_probe_task: None,
            devices_task: None,
            revoke_task: None,
            restore_task: None,
            delete_task: None,
            rename_task: None,
            presence_poll_task: None,
            mutation_task: None,
            offer_poll_task: None,
            lan_poll_task: None,
            zero_config_poll_task: None,
        }
    }

    fn dispatch_action(&mut self, action: RemoteAccessAction, cx: &mut Context<Self>) {
        match action {
            RemoteAccessAction::Refresh => self.refresh(cx),
            RemoteAccessAction::ShowSetup => {
                self.state.show_setup();
                self.stop_presence_poll();
                cx.notify();
            }
            RemoteAccessAction::ShowPairing => {
                self.state.show_pairing();
                self.stop_presence_poll();
                cx.notify();
            }
            RemoteAccessAction::ShowDevices => {
                self.state.show_devices();
                // The list may have been opened after the device connected, and
                // presence is not part of the stored registry.
                self.refresh_devices(cx);
                self.schedule_presence_poll(cx);
                cx.notify();
            }
            RemoteAccessAction::RefreshDevices => self.refresh_devices(cx),
            RemoteAccessAction::SelectDevicePage(page) => {
                self.state.select_device_page(page);
                cx.notify();
            }
            RemoteAccessAction::RevokeDevice(device_id) => self.revoke_device(device_id, cx),
            RemoteAccessAction::RestoreDevice(device_id) => self.restore_device(device_id, cx),
            RemoteAccessAction::DeleteDevice(device_id) => self.delete_device(device_id, cx),
            RemoteAccessAction::RenameDevice {
                device_id,
                display_name,
            } => self.rename_device(device_id, display_name, cx),
            RemoteAccessAction::SetPhoneControlAllowed { device_id, allowed } => {
                self.set_phone_control_allowed(device_id, allowed, cx);
            }
            RemoteAccessAction::SelectConnectionEntry(entry) => {
                if !self.state.is_connection_entry_selectable(entry) {
                    return;
                }
                self.state.select_connection_entry(entry);
                cx.notify()
            }
            RemoteAccessAction::EnableMethod(method) => self.enable_method(method, cx),
            RemoteAccessAction::ConfirmTailscalePort(port) => self.confirm_tailscale_port(port, cx),
            RemoteAccessAction::DisableMethod(method) => self.disable_method(method, cx),
            RemoteAccessAction::RepairMethod(method) => self.repair_method(method, cx),
            RemoteAccessAction::DisableAll => self.disable_all(cx),
            RemoteAccessAction::SetPermission(permission) => self.set_permission(permission, cx),
            RemoteAccessAction::SetZeroConfigPermission(permission) => {
                self.set_zero_config_permission(permission, cx)
            }
            RemoteAccessAction::CreateOffer => self.create_offer(cx),
            RemoteAccessAction::RegenerateOffer => self.regenerate_offer(self.state.permission, cx),
            RemoteAccessAction::CancelOffer => self.cancel_offer(cx),
            RemoteAccessAction::DismissOffer => self.dismiss_offer(cx),
            RemoteAccessAction::SelectEntry(method) => self.select_entry(method, cx),
            RemoteAccessAction::CopyLink => self.copy_pairing_link(cx),
            RemoteAccessAction::CancelLanPairing => self.cancel_lan_pairing(cx),
            RemoteAccessAction::ApproveLanPairing(request_id) => {
                self.approve_lan_pairing(request_id, cx)
            }
            RemoteAccessAction::RejectLanPairing(request_id) => {
                self.reject_lan_pairing(request_id, cx)
            }
            RemoteAccessAction::StartZeroConfigPairing => self.start_zero_config_pairing(cx),
            RemoteAccessAction::CancelZeroConfigPairing => self.cancel_zero_config_pairing(cx),
            RemoteAccessAction::ApproveZeroConfigPairing(request_id) => {
                self.approve_zero_config_pairing(request_id, cx)
            }
            RemoteAccessAction::RejectZeroConfigPairing(request_id) => {
                self.reject_zero_config_pairing(request_id, cx)
            }
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_devices(cx);
        self.refresh_official_relay_quota(cx);
        let device = self.device.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { device.remote_connectivity_snapshot().await },
            );
        self.refresh_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.refresh_task = None;
                    match outcome {
                        Ok(Ok(snapshot)) => {
                            this.sync_origin_inputs_from_snapshot(&snapshot);
                            this.state.apply_connectivity(snapshot);
                        }
                        Ok(Err(error)) => {
                            this.state.error_code = Some(error.code);
                        }
                        Err(_) => {
                            this.state.error_code =
                                Some("remote_connectivity_snapshot_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Probes the built-in official relay to check whether its cumulative traffic
    /// quota has been reached so the setup row can be disabled immediately when
    /// the dialog opens.
    fn refresh_official_relay_quota(&mut self, cx: &mut Context<Self>) {
        let device = self.device.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let info = device
                .probe_relay_info(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string())
                .await?;
            let snapshot = if info.traffic_quota.exceeded {
                device.remote_connectivity_snapshot().await.ok()
            } else {
                None
            };
            Ok::<_, vibex_backend::BackendError>((info.traffic_quota.exceeded, snapshot))
        });
        self.official_relay_probe_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.official_relay_probe_task = None;
                    if let Ok(Ok((exceeded, snapshot))) = outcome {
                        if let Some(snapshot) = snapshot {
                            this.state.apply_connectivity(snapshot);
                        }
                        this.state.set_official_relay_limit_exceeded(exceeded);
                        cx.notify();
                    }
                });
            },
        ));
    }

    /// Reads the paired-device registry out of the runtime trust store.
    ///
    /// This dialog owns both halves of remote access, so the device list is
    /// loaded by the same refresh that fetches connectivity and again whenever
    /// a pairing or a revoke changes the registry.
    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let device = self.device.clone();
        let phone = self.phone.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let listed = device.list_devices_with_presence().await;
            let audit_count = device
                .audit_records(RemoteAuditListRequest {
                    device_id: None,
                    limit: Some(DEVICE_AUDIT_COUNT_LIMIT),
                })
                .await
                .map(|records| records.len())
                .unwrap_or_default();
            let phone_devices = match phone {
                Some(p) => phone_device_map(p.list_phone_devices().await.unwrap_or_default()),
                None => BTreeMap::new(),
            };
            (listed, audit_count, phone_devices)
        });
        self.devices_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.devices_task = None;
                    match outcome {
                        Ok((Ok((devices, connected)), audit_count, phone_devices)) => {
                            this.state.devices = devices;
                            this.state.audit_count = audit_count;
                            this.state.audit_count_capped =
                                audit_count >= DEVICE_AUDIT_COUNT_LIMIT as usize;
                            this.state.connected_devices = connected_device_keys(connected);
                            this.state.phone_devices = phone_devices;
                            this.state.devices_loaded = true;
                            this.state.devices_error = None;
                            // A revoke can empty the page the pager was on.
                            this.state.select_device_page(this.state.device_page);
                        }
                        Ok((Err(error), _, _)) => this.state.devices_error = Some(error.code),
                        Err(_) => {
                            this.state.devices_error =
                                Some("remote_device_list_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn set_phone_control_allowed(
        &mut self,
        device_id: String,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(phone) = self.phone.clone() else {
            self.state.devices_error = Some("remote_phone_control_unavailable".to_string());
            cx.notify();
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            phone
                .set_phone_device_allowed(MutationRequest::new((device_id, allowed)))
                .await?;
            let devices = phone.list_phone_devices().await.unwrap_or_default();
            Ok::<_, vibex_backend::BackendError>(phone_device_map(devices))
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match outcome {
                        Ok(Ok(phone_devices)) => {
                            this.state.phone_devices = phone_devices;
                            this.state.devices_error = None;
                        }
                        Ok(Err(error)) => {
                            this.state.devices_error = Some(error.code);
                        }
                        Err(_) => {
                            this.state.devices_error =
                                Some("remote_phone_control_task_failed".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Refreshes only the presence set while the device list stays open.
    ///
    /// Presence is a connection-registry fact, not a stored one, so it is read
    /// on a timer instead of being written to the trust store. The loop stops
    /// with the dialog: [`Self::dismiss`] drops the task, and the page guard
    /// keeps a task that already woke from rescheduling.
    fn schedule_presence_poll(&mut self, cx: &mut Context<Self>) {
        if self.state.page != RemoteAccessPage::Devices {
            return;
        }
        let device = self.device.clone();
        let phone = self.phone.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(DEVICE_PRESENCE_POLL_INTERVAL).await;
            let connected = device
                .list_devices_with_presence()
                .await
                .map(|(_, ids)| ids)
                .unwrap_or_default();
            let phone_devices = match phone {
                Some(p) => phone_device_map(p.list_phone_devices().await.unwrap_or_default()),
                None => BTreeMap::new(),
            };
            (connected, phone_devices)
        });
        self.presence_poll_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.presence_poll_task = None;
                    if let Ok((connected, phone_devices)) = outcome {
                        let connected = connected_device_keys(connected);
                        let changed = connected != this.state.connected_devices
                            || phone_devices != this.state.phone_devices;
                        if changed {
                            this.state.connected_devices = connected;
                            this.state.phone_devices = phone_devices;
                            cx.notify();
                        }
                    }
                    this.schedule_presence_poll(cx);
                });
            },
        ));
    }

    /// Stops the presence loop by dropping its task.
    ///
    /// The device list owns the only reason to poll, so leaving the page — or
    /// closing the dialog — drops the pending timer instead of letting it
    /// reschedule.
    fn stop_presence_poll(&mut self) {
        self.presence_poll_task = None;
    }

    fn revoke_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let Ok(device_id_value) = DeviceId::parse(device_id.clone()) else {
            self.state.devices_error = Some("remote_device_id_invalid".to_string());
            cx.notify();
            return;
        };
        let device = self.device.clone();
        self.state.revoking_device = Some(device_id);
        self.state.error_code = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .revoke_device(MutationRequest::new(RemoteRevokeDeviceRequest {
                    device_id: device_id_value,
                    reason: Some("revoked from the mobile pairing dialog".to_string()),
                }))
                .await
        });
        self.revoke_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.revoke_task = None;
                    this.state.revoking_device = None;
                    match outcome {
                        Ok(Ok(_)) => {
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Device access revoked",
                                "已撤销设备访问权限",
                                "已撤銷裝置存取權限",
                            )));
                            this.refresh_devices(cx);
                        }
                        Ok(Err(error)) => {
                            this.state.notice = Some(RemoteAccessNotice::error(locale::text(
                                "The device could not be revoked",
                                "撤销设备失败",
                                "撤銷裝置失敗",
                            )));
                            this.state.devices_error = Some(error.code);
                        }
                        Err(_) => {
                            this.state.devices_error =
                                Some("remote_device_revoke_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Returns a revoked device to service.
    ///
    /// The grant it was paired with is kept, so the phone reconnects with the
    /// credential it already holds instead of pairing again.
    fn restore_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let Ok(device_id_value) = DeviceId::parse(device_id.clone()) else {
            self.state.devices_error = Some("remote_device_id_invalid".to_string());
            cx.notify();
            return;
        };
        let device = self.device.clone();
        self.state.restoring_device = Some(device_id);
        self.state.error_code = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .restore_device(MutationRequest::new(RemoteRestoreDeviceRequest {
                    device_id: device_id_value,
                    reason: Some("restored from the mobile pairing dialog".to_string()),
                }))
                .await
        });
        self.restore_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.restore_task = None;
                    this.state.restoring_device = None;
                    match outcome {
                        Ok(Ok(_)) => {
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Device access restored",
                                "已恢复设备访问权限",
                                "已恢復裝置存取權限",
                            )));
                            this.refresh_devices(cx);
                        }
                        Ok(Err(error)) => {
                            this.state.notice = Some(RemoteAccessNotice::error(locale::text(
                                "The device access could not be restored",
                                "恢复设备访问权限失败",
                                "恢復裝置存取權限失敗",
                            )));
                            this.state.devices_error = Some(error.code);
                        }
                        Err(_) => {
                            this.state.devices_error =
                                Some("remote_device_restore_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Forgets one trust-store record.
    ///
    /// An active record still carries a live grant, so the runtime revokes it
    /// and disconnects the client before the row goes away; a revoked record is
    /// only removed. Audit history survives both.
    fn delete_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let Ok(device_id_value) = DeviceId::parse(device_id.clone()) else {
            self.state.devices_error = Some("remote_device_id_invalid".to_string());
            cx.notify();
            return;
        };
        let device = self.device.clone();
        self.state.deleting_device = Some(device_id);
        self.state.error_code = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .delete_device(MutationRequest::new(RemoteDeleteDeviceRequest {
                    device_id: device_id_value,
                    reason: Some("deleted from the mobile pairing dialog".to_string()),
                }))
                .await
        });
        self.delete_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.delete_task = None;
                    this.state.deleting_device = None;
                    match outcome {
                        Ok(Ok(_)) => {
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Device record deleted",
                                "已删除设备记录",
                                "已刪除裝置記錄",
                            )));
                            this.refresh_devices(cx);
                        }
                        Ok(Err(error)) => {
                            this.state.notice = Some(RemoteAccessNotice::error(locale::text(
                                "The device record could not be deleted",
                                "删除设备记录失败",
                                "刪除裝置記錄失敗",
                            )));
                            this.state.devices_error = Some(error.code);
                        }
                        Err(_) => {
                            this.state.devices_error =
                                Some("remote_device_delete_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Renames one paired device in the runtime trust store.
    ///
    /// The runtime owns the name, so the rename is stored with the authority
    /// and the device reads it back from its next handshake instead of keeping
    /// a second copy that could drift.
    fn rename_device(&mut self, device_id: String, display_name: String, cx: &mut Context<Self>) {
        let Ok(device_id_value) = DeviceId::parse(device_id.clone()) else {
            self.state.devices_error = Some("remote_device_id_invalid".to_string());
            cx.notify();
            return;
        };
        let device = self.device.clone();
        self.state.renaming_device = Some(device_id);
        self.state.error_code = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .rename_device(MutationRequest::new(RemoteRenameDeviceRequest {
                    device_id: device_id_value,
                    display_name,
                }))
                .await
        });
        self.rename_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.rename_task = None;
                    this.state.renaming_device = None;
                    match outcome {
                        Ok(Ok(_)) => {
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Device renamed",
                                "已重命名设备",
                                "已重新命名裝置",
                            )));
                            this.refresh_devices(cx);
                        }
                        Ok(Err(error)) => {
                            this.state.notice = Some(RemoteAccessNotice::error(locale::text(
                                "The device could not be renamed",
                                "重命名设备失败",
                                "重新命名裝置失敗",
                            )));
                            this.state.devices_error = Some(error.code);
                        }
                        Err(_) => {
                            this.state.devices_error =
                                Some("remote_device_rename_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn begin_mutation<F>(
        &mut self,
        mutation: RemoteAccessMutation,
        cx: &mut Context<Self>,
        future: F,
    ) where
        F: Future<Output = VibexResult<RemoteAccessMutationOutcome>> + Send + 'static,
    {
        if self.state.pending.is_some() {
            return;
        }
        self.state.pending = Some(mutation);
        self.state.error_code = None;
        self.state.notice = None;
        let runner = gpui_tokio::Tokio::spawn(cx, future);
        self.mutation_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.mutation_task = None;
                    this.state.pending = None;
                    match outcome {
                        Ok(Ok(RemoteAccessMutationOutcome::Connectivity(snapshot))) => {
                            this.sync_origin_inputs_from_snapshot(&snapshot);
                            this.state.apply_connectivity(snapshot);
                            if !this.tailscale_needs_port_confirmation() {
                                this.state.tailscale_port_prompt = None;
                            }
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::DisabledAll(snapshot))) => {
                            this.state.apply_connectivity(snapshot);
                            this.clear_offer();
                            this.clear_lan_window();
                            this.clear_zero_config_window();
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Remote access disabled",
                                "远程访问已停用",
                                "遠端存取已停用",
                            )));
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::OfferCreated(response))) => {
                            if let Err(error) = this.state.install_offer(response) {
                                this.state.error_code = Some(error.code);
                            } else {
                                this.state.page = RemoteAccessPage::Pairing;
                                this.schedule_offer_poll(cx);
                            }
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::OfferCreationFailed(error))) => {
                            this.clear_offer();
                            this.state.error_code = Some(error.code);
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::OfferCanceled)) => {
                            this.clear_offer();
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Pairing offer canceled",
                                "配对请求已取消",
                                "配對請求已取消",
                            )));
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::LanWindow(snapshot))) => {
                            this.state.selected_entry = RemoteAccessEntry::Direct;
                            this.state.active_lan_window = Some(snapshot);
                            this.state.page = RemoteAccessPage::Pairing;
                            this.schedule_lan_poll(cx);
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::LanCanceled)) => {
                            this.clear_lan_window();
                            if this.state.page == RemoteAccessPage::Pairing
                                && this.state.active_offer.is_none()
                                && this.state.active_zero_config_window.is_none()
                            {
                                this.state.page = RemoteAccessPage::Setup;
                            }
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Nearby pairing stopped",
                                "附近配对已停止",
                                "附近配對已停止",
                            )));
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::ZeroConfigWindow(snapshot))) => {
                            this.state.selected_entry = RemoteAccessEntry::LocalNetwork;
                            this.state.active_zero_config_window = Some(snapshot);
                            this.state.page = RemoteAccessPage::Pairing;
                            this.schedule_zero_config_poll(cx);
                        }
                        Ok(Ok(RemoteAccessMutationOutcome::ZeroConfigCanceled)) => {
                            this.clear_zero_config_window();
                            if this.state.page == RemoteAccessPage::Pairing
                                && this.state.active_offer.is_none()
                                && this.state.active_lan_window.is_none()
                            {
                                this.state.page = RemoteAccessPage::Setup;
                            }
                            this.state.notice = Some(RemoteAccessNotice::success(locale::text(
                                "Local pairing stopped",
                                "局域网配对已停止",
                                "區域網路配對已停止",
                            )));
                        }
                        Ok(Err(error)) => {
                            if error.code
                                == vibex_core::RelayErrorCode::TrafficLimitExceeded.as_str()
                                && this.state.selected_entry == RemoteAccessEntry::OfficialRelay
                            {
                                this.state.set_official_relay_limit_exceeded(true);
                                this.refresh(cx);
                            }
                            this.state.error_code = Some(error.code);
                        }
                        Err(_) => {
                            this.state.error_code = Some("remote_access_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    fn enable_method(&mut self, method: RemoteConnectivityMethod, cx: &mut Context<Self>) {
        let device = self.device.clone();
        match method {
            RemoteConnectivityMethod::TailscaleServe => {
                self.begin_mutation(RemoteAccessMutation::Enable(method), cx, async move {
                    device
                        .enable_remote_connectivity_method(MutationRequest::new(
                            RemoteConnectivityEnableRequest {
                                method: RemoteConnectivityMethod::TailscaleServe,
                                origin: None,
                                https_port: None,
                            },
                        ))
                        .await
                        .map(RemoteAccessMutationOutcome::Connectivity)
                        .map_err(backend_err_to_vibex)
                })
            }
            RemoteConnectivityMethod::Direct => {
                let origin = match self.configured_origin(method, cx) {
                    Ok(origin) => origin,
                    Err(error) => {
                        self.state.error_code = Some(error.code);
                        cx.notify();
                        return;
                    }
                };
                self.begin_mutation(RemoteAccessMutation::Enable(method), cx, async move {
                    device
                        .enable_remote_connectivity_method(MutationRequest::new(
                            RemoteConnectivityEnableRequest {
                                method: RemoteConnectivityMethod::Direct,
                                origin: Some(origin),
                                https_port: None,
                            },
                        ))
                        .await
                        .map(RemoteAccessMutationOutcome::Connectivity)
                        .map_err(backend_err_to_vibex)
                });
            }
            RemoteConnectivityMethod::SelfHostedRelay => {
                // The built-in entry is the built-in origin, full stop. It has no
                // editor on screen, so letting the self-hosted field decide what
                // it enables would make an invisible input the real setting.
                if self.state.selected_entry.uses_builtin_relay_origin()
                    && self.state.official_relay_limit_exceeded
                {
                    self.state.error_code = Some(
                        vibex_core::RelayErrorCode::TrafficLimitExceeded
                            .as_str()
                            .to_string(),
                    );
                    cx.notify();
                    return;
                }
                let origin = if self.state.selected_entry.uses_builtin_relay_origin() {
                    Ok(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string())
                } else {
                    self.configured_origin(method, cx)
                };
                let origin = match origin {
                    Ok(origin) => origin,
                    Err(error) => {
                        self.state.error_code = Some(error.code);
                        cx.notify();
                        return;
                    }
                };
                self.begin_mutation(RemoteAccessMutation::Enable(method), cx, async move {
                    device
                        .enable_remote_connectivity_method(MutationRequest::new(
                            RemoteConnectivityEnableRequest {
                                method: RemoteConnectivityMethod::SelfHostedRelay,
                                origin: Some(origin),
                                https_port: None,
                            },
                        ))
                        .await
                        .map(RemoteAccessMutationOutcome::Connectivity)
                        .map_err(backend_err_to_vibex)
                });
            }
        }
    }

    fn confirm_tailscale_port(&mut self, port: u16, cx: &mut Context<Self>) {
        self.state.tailscale_port_prompt = None;
        let device = self.device.clone();
        self.begin_mutation(
            RemoteAccessMutation::Enable(RemoteConnectivityMethod::TailscaleServe),
            cx,
            async move {
                device
                    .enable_remote_connectivity_method(MutationRequest::new(
                        RemoteConnectivityEnableRequest {
                            method: RemoteConnectivityMethod::TailscaleServe,
                            origin: None,
                            https_port: Some(port),
                        },
                    ))
                    .await
                    .map(RemoteAccessMutationOutcome::Connectivity)
                    .map_err(backend_err_to_vibex)
            },
        );
    }

    fn disable_method(&mut self, method: RemoteConnectivityMethod, cx: &mut Context<Self>) {
        let device = self.device.clone();
        self.begin_mutation(RemoteAccessMutation::Disable(method), cx, async move {
            device
                .disable_remote_connectivity_method(MutationRequest::new(method))
                .await
                .map(RemoteAccessMutationOutcome::Connectivity)
                .map_err(backend_err_to_vibex)
        });
    }

    fn repair_method(&mut self, method: RemoteConnectivityMethod, cx: &mut Context<Self>) {
        let device = self.device.clone();
        self.begin_mutation(RemoteAccessMutation::Repair(method), cx, async move {
            device
                .repair_remote_connectivity_method(MutationRequest::new(method))
                .await
                .map(RemoteAccessMutationOutcome::Connectivity)
                .map_err(backend_err_to_vibex)
        });
    }

    fn disable_all(&mut self, cx: &mut Context<Self>) {
        let device = self.device.clone();
        let offer_id = self
            .state
            .active_offer
            .as_ref()
            .map(|offer| offer.offer_id().clone());
        self.begin_mutation(RemoteAccessMutation::DisableAll, cx, async move {
            if let Some(offer_id) = offer_id {
                let _ = device
                    .cancel_pairing_offer(MutationRequest::new(RemoteCancelPairingOfferRequest {
                        offer_id,
                    }))
                    .await;
            }
            let _ = device.cancel_lan_pairing().await;
            device
                .disable_all_remote_connectivity(MutationRequest::new(()))
                .await
                .map(RemoteAccessMutationOutcome::DisabledAll)
                .map_err(backend_err_to_vibex)
        });
    }

    fn create_offer(&mut self, cx: &mut Context<Self>) {
        if self.state.active_zero_config_window.is_some() {
            return;
        }
        // The selected method is the transport the offer is created against, but
        // the official relay and a self-hosted relay share it. Keep the entry the
        // operator picked so the list does not silently jump to the folded
        // self-hosted row after a QR is generated.
        if self.state.selected_entry == RemoteAccessEntry::LocalNetwork {
            self.state.selected_entry =
                RemoteAccessEntry::from_remote_method(self.state.selected_method);
        }
        let device = self.device.clone();
        let permission = self.state.permission;
        self.begin_mutation(RemoteAccessMutation::CreateOffer, cx, async move {
            device
                .create_pairing_offer_v2(MutationRequest::new(RemoteCreatePairingOfferRequest {
                    permission_level: permission,
                    ttl_ms: Some(PAIRING_OFFER_TTL_MS),
                    direct_candidates: Vec::new(),
                    relay_candidate: None,
                }))
                .await
                .map(RemoteAccessMutationOutcome::OfferCreated)
                .map_err(backend_err_to_vibex)
        });
    }

    fn cancel_lan_pairing(&mut self, cx: &mut Context<Self>) {
        if self.state.active_lan_window.is_none() {
            return;
        }
        let device = self.device.clone();
        self.begin_mutation(RemoteAccessMutation::CancelLanPairing, cx, async move {
            device
                .cancel_lan_pairing()
                .await
                .map(|_| RemoteAccessMutationOutcome::LanCanceled)
                .map_err(backend_err_to_vibex)
        });
    }

    fn approve_lan_pairing(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        let device = self.device.clone();
        self.begin_mutation(RemoteAccessMutation::ApproveLanPairing, cx, async move {
            device
                .decide_lan_pairing(MutationRequest::new(RemoteLanPairingDecision {
                    request_id,
                    approve: true,
                }))
                .await
                .map(RemoteAccessMutationOutcome::LanWindow)
                .map_err(backend_err_to_vibex)
        });
    }

    fn reject_lan_pairing(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        let device = self.device.clone();
        self.begin_mutation(RemoteAccessMutation::RejectLanPairing, cx, async move {
            device
                .decide_lan_pairing(MutationRequest::new(RemoteLanPairingDecision {
                    request_id,
                    approve: false,
                }))
                .await
                .map(RemoteAccessMutationOutcome::LanWindow)
                .map_err(backend_err_to_vibex)
        });
    }

    fn start_zero_config_pairing(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_start_zero_config_pairing() {
            return;
        }
        self.state.selected_entry = RemoteAccessEntry::LocalNetwork;
        let device = self.device.clone();
        let permission = self.state.zero_config_permission;
        self.begin_mutation(
            RemoteAccessMutation::StartZeroConfigPairing,
            cx,
            async move {
                device
                    .start_zero_config_lan_pairing(MutationRequest::new(
                        RemoteStartLanPairingRequest {
                            permission_level: permission,
                            ttl_ms: Some(PAIRING_OFFER_TTL_MS),
                        },
                    ))
                    .await
                    .map(RemoteAccessMutationOutcome::ZeroConfigWindow)
                    .map_err(backend_err_to_vibex)
            },
        );
    }

    fn cancel_zero_config_pairing(&mut self, cx: &mut Context<Self>) {
        if self.state.active_zero_config_window.is_none() {
            return;
        }
        let device = self.device.clone();
        self.begin_mutation(
            RemoteAccessMutation::CancelZeroConfigPairing,
            cx,
            async move {
                device
                    .cancel_lan_pairing()
                    .await
                    .map(|_| RemoteAccessMutationOutcome::ZeroConfigCanceled)
                    .map_err(backend_err_to_vibex)
            },
        );
    }

    fn approve_zero_config_pairing(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        let device = self.device.clone();
        self.begin_mutation(
            RemoteAccessMutation::ApproveZeroConfigPairing,
            cx,
            async move {
                device
                    .decide_lan_pairing(MutationRequest::new(RemoteLanPairingDecision {
                        request_id,
                        approve: true,
                    }))
                    .await
                    .map(RemoteAccessMutationOutcome::ZeroConfigWindow)
                    .map_err(backend_err_to_vibex)
            },
        );
    }

    fn reject_zero_config_pairing(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        let device = self.device.clone();
        self.begin_mutation(
            RemoteAccessMutation::RejectZeroConfigPairing,
            cx,
            async move {
                device
                    .decide_lan_pairing(MutationRequest::new(RemoteLanPairingDecision {
                        request_id,
                        approve: false,
                    }))
                    .await
                    .map(RemoteAccessMutationOutcome::ZeroConfigWindow)
                    .map_err(backend_err_to_vibex)
            },
        );
    }

    fn regenerate_offer(
        &mut self,
        permission: RemoteDevicePermissionLevel,
        cx: &mut Context<Self>,
    ) {
        let device = self.device.clone();
        let offer_id = self
            .state
            .active_offer
            .as_ref()
            .map(|offer| offer.offer_id().clone());
        self.begin_mutation(RemoteAccessMutation::RegenerateOffer, cx, async move {
            if let Some(offer_id) = offer_id {
                match device
                    .cancel_pairing_offer(MutationRequest::new(RemoteCancelPairingOfferRequest {
                        offer_id,
                    }))
                    .await
                {
                    Ok(_) => {}
                    Err(error) if offer_cancel_error_allows_replacement(&error.code) => {}
                    Err(error) => return Err(backend_err_to_vibex(error)),
                }
            }
            Ok(
                match device
                    .create_pairing_offer_v2(MutationRequest::new(
                        RemoteCreatePairingOfferRequest {
                            permission_level: permission,
                            ttl_ms: Some(PAIRING_OFFER_TTL_MS),
                            direct_candidates: Vec::new(),
                            relay_candidate: None,
                        },
                    ))
                    .await
                {
                    Ok(response) => RemoteAccessMutationOutcome::OfferCreated(response),
                    Err(error) => RemoteAccessMutationOutcome::OfferCreationFailed(
                        backend_err_to_vibex(error),
                    ),
                },
            )
        });
    }

    fn cancel_offer(&mut self, cx: &mut Context<Self>) {
        let Some(offer_id) = self
            .state
            .active_offer
            .as_ref()
            .map(|offer| offer.offer_id().clone())
        else {
            return;
        };
        let device = self.device.clone();
        self.begin_mutation(RemoteAccessMutation::CancelOffer, cx, async move {
            device
                .cancel_pairing_offer(MutationRequest::new(RemoteCancelPairingOfferRequest {
                    offer_id,
                }))
                .await
                .map(|_| RemoteAccessMutationOutcome::OfferCanceled)
                .map_err(backend_err_to_vibex)
        });
    }

    /// Leaves a completed pairing without revoking anything.
    ///
    /// Once the device is claimed every action that talks to the offer is
    /// disabled — there is nothing left to copy, cancel, or regenerate. Without
    /// this dismissal the sheet had no enabled control at all, so the modal
    /// stayed over the workbench and every button behind it stayed out of reach.
    fn dismiss_offer(&mut self, cx: &mut Context<Self>) {
        self.offer_poll_task = None;
        self.state.active_offer = None;
        self.state.pending = None;
        self.dispatch_action(RemoteAccessAction::ShowSetup, cx);
    }

    fn select_entry(&mut self, method: RemoteConnectivityMethod, cx: &mut Context<Self>) {
        if self.state.pending.is_some()
            || self
                .state
                .active_offer
                .as_ref()
                .is_some_and(|offer| offer.is_terminal(unix_timestamp_ms()))
        {
            return;
        }
        let Some(offer) = self.state.active_offer.as_mut() else {
            return;
        };
        match offer.select_entry(method) {
            Ok(()) => {
                self.state.error_code = None;
                self.state.notice = None;
            }
            Err(error) => self.state.error_code = Some(error.code),
        }
        cx.notify();
    }

    fn set_permission(&mut self, permission: RemoteDevicePermissionLevel, cx: &mut Context<Self>) {
        if self.state.permission == permission
            || self.state.pending.is_some()
            || self.state.active_lan_window.is_some()
            || self.state.active_zero_config_window.is_some()
            || self
                .state
                .active_offer
                .as_ref()
                .is_some_and(|offer| offer.summary.claimed_device_id.is_some())
        {
            return;
        }
        if self.state.active_offer.is_some() {
            self.regenerate_offer(permission, cx);
        } else {
            self.state.permission = permission;
            self.state.error_code = None;
            cx.notify();
        }
    }

    fn set_zero_config_permission(
        &mut self,
        permission: RemoteDevicePermissionLevel,
        cx: &mut Context<Self>,
    ) {
        if self.state.zero_config_permission == permission
            || self.state.pending.is_some()
            || self.state.active_offer.is_some()
            || self.state.active_lan_window.is_some()
            || self.state.active_zero_config_window.is_some()
        {
            return;
        }
        self.state.zero_config_permission = permission;
        self.state.error_code = None;
        cx.notify();
    }

    fn copy_pairing_link(&mut self, cx: &mut Context<Self>) {
        let Some(value) = self
            .state
            .active_offer
            .as_ref()
            .and_then(|offer| offer.private.as_ref())
            .map(|private| private.launch_url.as_str().to_string())
        else {
            self.state.error_code = Some("remote_pairing_offer_unavailable".to_string());
            cx.notify();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
        let verified = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .is_some_and(|clipboard| clipboard == value);
        self.state.notice = Some(if verified {
            RemoteAccessNotice::success(locale::text(
                "Pairing link copied",
                "配对链接已复制",
                "配對連結已複製",
            ))
        } else {
            RemoteAccessNotice::error(locale::text(
                "Clipboard write failed",
                "无法写入剪贴板",
                "無法寫入剪貼簿",
            ))
        });
        cx.notify();
    }

    fn schedule_offer_poll(&mut self, cx: &mut Context<Self>) {
        let Some(offer_id) = self
            .state
            .active_offer
            .as_ref()
            .map(|offer| offer.offer_id().clone())
        else {
            return;
        };
        let device = self.device.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(OFFER_POLL_INTERVAL).await;
            let summary = device
                .pairing_offer_status(RemotePairingOfferStatusRequest { offer_id })
                .await
                .map_err(backend_err_to_vibex)?;
            Ok::<_, VibexError>(OfferPollOutcome { summary })
        });
        self.offer_poll_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.offer_poll_task = None;
                    let mut continue_polling = false;
                    let mut claimed_entry = None;
                    match outcome {
                        Ok(Ok(outcome)) => {
                            if let Some(offer) = this.state.active_offer.as_mut()
                                && offer.offer_id() == &outcome.summary.offer_id
                            {
                                if outcome.summary.claimed_device_id.is_some() {
                                    claimed_entry =
                                        Some((offer.offer_id().clone(), offer.selected_entry));
                                }
                                offer.apply_status(outcome.summary, unix_timestamp_ms());
                                if offer.summary.claimed_device_id.is_some() {
                                    this.state.notice = Some(RemoteAccessNotice::success(
                                        locale::text("Device paired", "设备已配对", "裝置已配對"),
                                    ));
                                }
                                continue_polling = !offer.is_terminal(unix_timestamp_ms());
                            }
                        }
                        Ok(Err(error)) => {
                            this.state.error_code = Some(error.code);
                            continue_polling = this
                                .state
                                .active_offer
                                .as_ref()
                                .is_some_and(|offer| !offer.is_terminal(unix_timestamp_ms()));
                        }
                        Err(_) => {
                            this.state.error_code =
                                Some("remote_pairing_status_task_failed".to_string());
                        }
                    }
                    if let Some((offer_id, method)) = claimed_entry {
                        this.record_claimed_entry(offer_id, method, cx);
                        this.refresh_devices(cx);
                    }
                    if continue_polling {
                        this.schedule_offer_poll(cx);
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn schedule_lan_poll(&mut self, cx: &mut Context<Self>) {
        if self.state.active_lan_window.is_none() {
            return;
        }
        let device = self.device.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(OFFER_POLL_INTERVAL).await;
            device
                .lan_pairing_window()
                .await
                .map_err(backend_err_to_vibex)
        });
        self.lan_poll_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.lan_poll_task = None;
                    match outcome {
                        Ok(Ok(Some(snapshot))) => {
                            let active = snapshot.discovery.expires_at_ms > unix_timestamp_ms();
                            this.state.active_lan_window = active.then_some(snapshot);
                            if active {
                                this.schedule_lan_poll(cx);
                            }
                        }
                        Ok(Ok(None)) => {
                            let had_approved_request =
                                this.state.active_lan_window.as_ref().is_some_and(|window| {
                                    window.pending_requests.iter().any(|request| {
                                        request.state == RemoteLanPairingRequestState::Approved
                                    })
                                });
                            this.clear_lan_window();
                            if had_approved_request {
                                this.refresh_devices(cx);
                            }
                            this.state.notice = Some(if had_approved_request {
                                RemoteAccessNotice::success(locale::text(
                                    "Device paired",
                                    "设备已配对",
                                    "裝置已配對",
                                ))
                            } else {
                                RemoteAccessNotice::success(locale::text(
                                    "Nearby pairing ended",
                                    "附近配对已结束",
                                    "附近配對已結束",
                                ))
                            });
                        }
                        Ok(Err(error))
                            if matches!(
                                error.code.as_str(),
                                "remote_lan_pairing_window_unavailable"
                                    | "remote_pairing_offer_already_claimed"
                                    | "remote_pairing_offer_expired"
                            ) =>
                        {
                            let had_approved_request =
                                this.state.active_lan_window.as_ref().is_some_and(|window| {
                                    window.pending_requests.iter().any(|request| {
                                        request.state == RemoteLanPairingRequestState::Approved
                                    })
                                });
                            this.clear_lan_window();
                            if had_approved_request {
                                this.refresh_devices(cx);
                            }
                            this.state.notice = Some(if had_approved_request {
                                RemoteAccessNotice::success(locale::text(
                                    "Device paired",
                                    "设备已配对",
                                    "裝置已配對",
                                ))
                            } else {
                                RemoteAccessNotice::success(locale::text(
                                    "Nearby pairing ended",
                                    "附近配对已结束",
                                    "附近配對已結束",
                                ))
                            });
                        }
                        Ok(Err(error)) => {
                            this.state.error_code = Some(error.code);
                            this.schedule_lan_poll(cx);
                        }
                        Err(_) => {
                            this.state.error_code =
                                Some("remote_lan_pairing_status_task_failed".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn schedule_zero_config_poll(&mut self, cx: &mut Context<Self>) {
        if self.state.active_zero_config_window.is_none() {
            return;
        }
        let device = self.device.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(OFFER_POLL_INTERVAL).await;
            device
                .lan_pairing_window()
                .await
                .map_err(backend_err_to_vibex)
        });
        self.zero_config_poll_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.zero_config_poll_task = None;
                    match outcome {
                        Ok(Ok(Some(snapshot))) => {
                            let active = snapshot.discovery.expires_at_ms > unix_timestamp_ms();
                            this.state.active_zero_config_window = active.then_some(snapshot);
                            if active {
                                this.schedule_zero_config_poll(cx);
                            }
                        }
                        Ok(Ok(None)) => {
                            let had_approved_request =
                                this.state.active_zero_config_window.as_ref().is_some_and(
                                    |window| {
                                        window.pending_requests.iter().any(|request| {
                                            request.state == RemoteLanPairingRequestState::Approved
                                        })
                                    },
                                );
                            this.clear_zero_config_window();
                            if had_approved_request {
                                this.refresh_devices(cx);
                            }
                            let device = this.device.clone();
                            gpui_tokio::Tokio::spawn(cx, async move {
                                let _ = device.cancel_lan_pairing().await;
                            })
                            .detach();
                            this.state.notice = Some(if had_approved_request {
                                RemoteAccessNotice::success(locale::text(
                                    "Device paired",
                                    "设备已配对",
                                    "裝置已配對",
                                ))
                            } else {
                                RemoteAccessNotice::success(locale::text(
                                    "Local pairing ended",
                                    "局域网配对已结束",
                                    "區域網路配對已結束",
                                ))
                            });
                        }
                        Ok(Err(error))
                            if matches!(
                                error.code.as_str(),
                                "remote_lan_pairing_window_unavailable"
                                    | "remote_pairing_offer_already_claimed"
                                    | "remote_pairing_offer_expired"
                            ) =>
                        {
                            let had_approved_request =
                                this.state.active_zero_config_window.as_ref().is_some_and(
                                    |window| {
                                        window.pending_requests.iter().any(|request| {
                                            request.state == RemoteLanPairingRequestState::Approved
                                        })
                                    },
                                );
                            this.clear_zero_config_window();
                            if had_approved_request {
                                this.refresh_devices(cx);
                            }
                            let device = this.device.clone();
                            gpui_tokio::Tokio::spawn(cx, async move {
                                let _ = device.cancel_lan_pairing().await;
                            })
                            .detach();
                            this.state.notice = Some(if had_approved_request {
                                RemoteAccessNotice::success(locale::text(
                                    "Device paired",
                                    "设备已配对",
                                    "裝置已配對",
                                ))
                            } else {
                                RemoteAccessNotice::success(locale::text(
                                    "Local pairing ended",
                                    "局域网配对已结束",
                                    "區域網路配對已結束",
                                ))
                            });
                        }
                        Ok(Err(error)) => {
                            this.state.error_code = Some(error.code);
                            this.schedule_zero_config_poll(cx);
                        }
                        Err(_) => {
                            this.state.error_code =
                                Some("remote_zero_config_pairing_status_task_failed".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    fn record_claimed_entry(
        &mut self,
        offer_id: RequestId,
        method: RemoteConnectivityMethod,
        cx: &mut Context<Self>,
    ) {
        let device = self.device.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .record_claimed_pairing_entry(MutationRequest::new(
                    RemoteConnectivityClaimedEntryRequest { offer_id, method },
                ))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match outcome {
                        Ok(Ok(snapshot)) => {
                            this.sync_origin_inputs_from_snapshot(&snapshot);
                            this.state.apply_connectivity(snapshot);
                        }
                        Ok(Err(error)) => this.state.error_code = Some(error.code),
                        Err(_) => {
                            this.state.error_code =
                                Some("remote_pairing_preference_task_failed".to_string())
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    fn clear_offer(&mut self) {
        self.offer_poll_task = None;
        self.state.active_offer = None;
    }

    fn clear_lan_window(&mut self) {
        self.lan_poll_task = None;
        self.state.active_lan_window = None;
    }

    fn clear_zero_config_window(&mut self) {
        self.zero_config_poll_task = None;
        self.state.active_zero_config_window = None;
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.closing_dialog {
            return;
        }
        self.closing_dialog = true;
        let offer_id = self
            .state
            .active_offer
            .as_ref()
            .filter(|offer| !offer.is_terminal(unix_timestamp_ms()))
            .map(|offer| offer.offer_id().clone());
        let had_lan_window = self.state.active_lan_window.is_some();
        let had_zero_config_window = self.state.active_zero_config_window.is_some();
        self.clear_offer();
        self.clear_lan_window();
        self.clear_zero_config_window();
        self.stop_presence_poll();
        // Drop in-flight background tasks so nothing mutates state while the
        // dialog fades out. Keep `nsh_host` frozen rather than tearing it down
        // immediately: `Render` still paints every exit frame, and `AppView`'s
        // `Drop` stops the NSH surface as soon as the closed dialog drops us.
        self.refresh_task = None;
        self.official_relay_probe_task = None;
        self.devices_task = None;
        self.revoke_task = None;
        self.restore_task = None;
        self.delete_task = None;
        self.rename_task = None;
        self.mutation_task = None;
        if let Some(offer_id) = offer_id {
            let device = self.device.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                let _ = device
                    .cancel_pairing_offer(MutationRequest::new(RemoteCancelPairingOfferRequest {
                        offer_id,
                    }))
                    .await;
            })
            .detach();
        }
        if had_lan_window || had_zero_config_window {
            let device = self.device.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                let _ = device.cancel_lan_pairing().await;
            })
            .detach();
        }
    }

    fn sync_origin_inputs_from_snapshot(&mut self, snapshot: &RemoteConnectivitySnapshot) {
        if self.direct_origin_input.trim().is_empty()
            && let Some(origin) = snapshot
                .method(RemoteConnectivityMethod::Direct)
                .and_then(|m| m.origin.as_ref())
        {
            self.direct_origin_input = origin.clone();
        }
        if self.relay_origin_input.trim().is_empty()
            && let Some(origin) = snapshot
                .method(RemoteConnectivityMethod::SelfHostedRelay)
                .and_then(|m| m.origin.as_ref())
                .filter(|o| !is_official_relay_origin(o))
        {
            self.relay_origin_input = origin.clone();
        }
    }

    fn tailscale_needs_port_confirmation(&self) -> bool {
        self.state
            .connectivity
            .as_ref()
            .and_then(|c| c.method(RemoteConnectivityMethod::TailscaleServe))
            .is_some_and(|m| m.recovery_action == RemoteRecoveryAction::ConfirmPort)
    }

    fn configured_origin(
        &self,
        method: RemoteConnectivityMethod,
        _cx: &App,
    ) -> VibexResult<String> {
        let typed = match method {
            RemoteConnectivityMethod::Direct => self.direct_origin_input.clone(),
            RemoteConnectivityMethod::SelfHostedRelay => self.relay_origin_input.clone(),
            RemoteConnectivityMethod::TailscaleServe => String::new(),
        };
        let value = if typed.trim().is_empty() {
            self.state
                .connectivity
                .as_ref()
                .and_then(|snapshot| snapshot.method(method))
                .and_then(|snapshot| snapshot.origin.clone())
                .unwrap_or_default()
        } else {
            typed
        };
        if value.trim().is_empty() {
            return Err(VibexError::validation(
                match method {
                    RemoteConnectivityMethod::Direct => "remote_direct_origin_missing",
                    RemoteConnectivityMethod::SelfHostedRelay => "relay_origin_missing",
                    RemoteConnectivityMethod::TailscaleServe => "tailscale_origin_unavailable",
                },
                "remote access origin is missing",
            ));
        }
        normalize_https_origin(&value)
    }

    fn remote_access_status(&self) -> (SharedString, ColorName) {
        let Some(snapshot) = self.state.connectivity.as_ref() else {
            return (
                locale::text("Checking…", "检查中…", "檢查中…").into(),
                ColorName::Neutral,
            );
        };
        let online = snapshot
            .methods
            .iter()
            .filter(|method| method.candidate_available)
            .count();
        if online > 0 {
            let label = match locale::current_locale() {
                locale::ResolvedLocale::En => format!("{online} online"),
                locale::ResolvedLocale::ZhCn => format!("{online} 项在线"),
                locale::ResolvedLocale::ZhTw => format!("{online} 項上線"),
                _ => format!("{online} online"),
            };
            return (label.into(), ColorName::Green);
        }
        if snapshot.desired_enabled {
            return (
                locale::text("Checking…", "检查中…", "檢查中…").into(),
                ColorName::Amber,
            );
        }
        (
            locale::text("Not enabled", "未启用", "未啟用").into(),
            ColorName::Neutral,
        )
    }

    fn connection_entry_status(&self, entry: RemoteAccessEntry) -> (&'static str, ColorName) {
        self.state.connection_entry_status(entry)
    }

    fn build_nsh_snapshot(&self, revision: u64, cx: &Context<Self>) -> MobilePairingSnapshot {
        let now_ms = unix_timestamp_ms();
        let (overall_label, overall_color) = self.remote_access_status();
        let any_remote_enabled = self
            .state
            .connectivity
            .as_ref()
            .is_some_and(|s| s.desired_enabled);
        let route_available = self
            .state
            .connectivity
            .as_ref()
            .is_some_and(|s| s.methods.iter().any(|m| m.candidate_available));

        let entries = [
            RemoteAccessEntry::OfficialRelay,
            RemoteAccessEntry::LocalNetwork,
            RemoteAccessEntry::TailscaleServe,
            RemoteAccessEntry::Direct,
            RemoteAccessEntry::SelfHostedRelay,
        ]
        .into_iter()
        .map(|entry| self.project_connection_entry(entry))
        .collect();

        let active_offer = self.state.active_offer.as_ref().map(|offer| {
            let expired = offer.is_expired(now_ms);
            let claimed = offer.summary.claimed_device_id.is_some();
            let canceled = offer.summary.canceled;
            let terminal = offer.is_terminal(now_ms);
            let remaining = if terminal {
                0
            } else {
                offer.remaining_seconds(now_ms)
            };
            let transport_options = offer
                .entries
                .iter()
                .enumerate()
                .map(|(index, entry)| PairingOfferTransportOption {
                    index,
                    label: method_short_label(entry.method).to_string(),
                })
                .collect();
            let selected_transport_index = offer
                .entries
                .iter()
                .position(|entry| entry.method == offer.selected_entry)
                .unwrap_or(0);
            PairingOfferSnapshot {
                qr: offer.private.as_ref().map(|p| p.qr_matrix.clone()),
                transport_options,
                selected_transport_index,
                permission: to_nsh_permission(offer.summary.permission_level),
                remaining_seconds: remaining,
                total_seconds: u64::from(PAIRING_OFFER_TTL_MS / 1_000),
                countdown_label: countdown_label(remaining as i64),
                claimed,
                expired,
                canceled,
                can_copy_link: offer.private.is_some() && !terminal,
                can_regenerate: self.state.can_regenerate_offer(),
            }
        });

        let active_lan_window = self
            .state
            .active_zero_config_window
            .as_ref()
            .map(|w| (w, true))
            .or_else(|| self.state.active_lan_window.as_ref().map(|w| (w, false)))
            .map(|(w, zero_config)| {
                let remaining = w
                    .discovery
                    .expires_at_ms
                    .saturating_sub(now_ms)
                    .saturating_add(999)
                    .div_euclid(1_000)
                    .max(0) as u64;
                let expired = now_ms >= w.discovery.expires_at_ms;
                let verification_code = w
                    .pending_requests
                    .iter()
                    .find(|r| r.state == RemoteLanPairingRequestState::Pending)
                    .map(|r| format_verification_code(&r.verification_code))
                    .unwrap_or_default();
                let requests = w
                    .pending_requests
                    .iter()
                    .filter(|r| r.state == RemoteLanPairingRequestState::Pending)
                    .map(|r| LanPairingRequestItem {
                        request_id: r.request_id.as_str().to_string(),
                        device_name: r.display_name.clone(),
                        platform: Some(format_verification_code(&r.verification_code)),
                        remote_addr: (!r.device_fingerprint.trim().is_empty())
                            .then(|| r.device_fingerprint.clone()),
                    })
                    .collect();
                LanPairingWindowSnapshot {
                    zero_config,
                    verification_code,
                    remaining_seconds: remaining,
                    total_seconds: 120,
                    countdown_label: countdown_label(remaining as i64),
                    permission: to_nsh_permission(if zero_config {
                        self.state.zero_config_permission
                    } else {
                        self.state.permission
                    }),
                    requests,
                    expired,
                }
            });

        let mutation_busy = self.state.device_mutation_pending();
        let devices =
            self.state
                .device_page_slice()
                .iter()
                .map(|device| {
                    let device_id = device.device_id.as_str().to_string();
                    let online = self.state.connected_devices.contains(&device_id);
                    let revoked = device.status == RemoteDeviceStatus::Revoked;
                    let phone_info = self.state.phone_devices.get(&device_id);
                    let (
                        device_kind,
                        phone_control_present,
                        phone_control_allowed,
                        phone_vscreen_pill,
                    ) = paired_device_phone_control(&device.display_name, revoked, phone_info);
                    let (status_label, status_tone) = if online && !revoked {
                        (
                            locale::text("Online", "在线", "上線").to_string(),
                            PairingTone::Success,
                        )
                    } else {
                        (
                            device_status_label(device.status).to_string(),
                            color_name_to_pairing_tone(device_status_color(device.status)),
                        )
                    };
                    let activity_label = if online && !revoked {
                        locale::text("Connected now", "当前在线", "目前上線").to_string()
                    } else {
                        device_activity_label(device)
                    };
                    PairedDeviceItem {
                        device_id,
                        name: device.display_name.clone(),
                        device_kind,
                        permission_label: permission_label(device.permission_level).to_string(),
                        status_label,
                        status_tone,
                        activity_label,
                        online,
                        revoked,
                        phone_control_present,
                        phone_control_allowed,
                        phone_vscreen_pill,
                        mutation_busy,
                    }
                })
                .collect();

        let paired_count = self
            .state
            .devices
            .iter()
            .filter(|d| d.status == RemoteDeviceStatus::Active)
            .count();
        let revoked_count = self
            .state
            .devices
            .iter()
            .filter(|d| d.status == RemoteDeviceStatus::Revoked)
            .count();
        let online_device_count = self
            .state
            .devices
            .iter()
            .filter(|d| {
                d.status == RemoteDeviceStatus::Active
                    && self.state.connected_devices.contains(d.device_id.as_str())
            })
            .count();
        let device_summary = device_management_summary(
            paired_count,
            revoked_count,
            self.state.audit_count,
            self.state.audit_count_capped,
        );

        let page = match self.state.page {
            RemoteAccessPage::Setup => MobilePairingPage::Setup,
            RemoteAccessPage::Pairing => MobilePairingPage::Pairing,
            RemoteAccessPage::Devices => MobilePairingPage::Devices,
        };
        let is_local_selected = self.state.selected_entry == RemoteAccessEntry::LocalNetwork;
        let active_permission = if is_local_selected {
            self.state.zero_config_permission
        } else {
            self.state.permission
        };
        let can_start_pairing = if is_local_selected {
            self.state.can_start_zero_config_pairing()
        } else {
            self.state.pending.is_none() && route_available
        };
        let error_message = match self.state.page {
            RemoteAccessPage::Devices => self
                .state
                .devices_error
                .as_deref()
                .map(remote_error_label)
                .map(str::to_string),
            RemoteAccessPage::Setup | RemoteAccessPage::Pairing => self
                .state
                .error_code
                .as_deref()
                .map(remote_error_label)
                .map(str::to_string),
        };

        MobilePairingSnapshot {
            revision,
            locale: current_topbar_locale(),
            dark_mode: cx.theme().is_dark(),
            theme_palette: Some(build_topbar_theme_palette(cx)),
            appearance: current_topbar_appearance(false, cx),
            page,
            overall_status_label: overall_label.to_string(),
            overall_status_tone: color_name_to_pairing_tone(overall_color),
            loading: self.state.connectivity.is_none(),
            busy: self.state.pending.is_some(),
            error_message,
            selected_entry: to_nsh_entry_kind(self.state.selected_entry),
            permission: to_nsh_permission(active_permission),
            entries,
            any_remote_enabled,
            can_start_pairing,
            active_offer,
            active_lan_window,
            tailscale_port_prompt: self.state.tailscale_port_prompt,
            devices,
            devices_loading: !self.state.devices_loaded,
            total_device_count: self.state.devices.len(),
            online_device_count,
            device_page: self.state.device_page,
            device_total_pages: self.state.device_page_count(),
            device_summary,
            remote_target_label: self.remote_target_label.clone(),
            active_transport_entries: self.active_transport_entries.clone(),
        }
    }

    fn project_connection_entry(&self, entry: RemoteAccessEntry) -> ConnectionEntryItem {
        let (status_label, status_color) = self.connection_entry_status(entry);
        let kind = to_nsh_entry_kind(entry);
        let advanced = ADVANCED_CONNECTION_ENTRIES.contains(&entry);
        let recommended = entry == RemoteAccessEntry::OfficialRelay;

        if entry == RemoteAccessEntry::LocalNetwork {
            return ConnectionEntryItem {
                kind,
                name: connection_entry_name(entry).to_string(),
                description: connection_entry_description(entry).to_string(),
                status_label: status_label.to_string(),
                status_tone: color_name_to_pairing_tone(status_color),
                recommended,
                unavailable: false,
                unavailable_pill: None,
                advanced,
                enabled: self.state.active_zero_config_window.is_some(),
                ready: true,
                can_repair: false,
                recovery_label: None,
                confirm_port: None,
                origin_value: None,
                origin_placeholder: None,
                detail_note: None,
                error_message: None,
            };
        }

        let method = entry
            .remote_method()
            .expect("non-LAN entry maps to a remote method");
        let snapshot = self
            .state
            .connectivity
            .as_ref()
            .and_then(|c| c.method(method));
        let builtin_origin = entry.uses_builtin_relay_origin();
        let owns_snapshot =
            entry_owns_relay_snapshot(entry, snapshot.and_then(|s| s.origin.as_deref()));
        let enabled = snapshot.is_some_and(|s| s.desired_enabled) && owns_snapshot;
        let ready = snapshot.is_some_and(|s| s.candidate_available) && owns_snapshot;
        let recovery = if owns_snapshot {
            snapshot.map_or(RemoteRecoveryAction::None, |s| s.recovery_action)
        } else {
            RemoteRecoveryAction::None
        };
        let confirm_port = (recovery == RemoteRecoveryAction::ConfirmPort)
            .then(|| snapshot.and_then(|s| s.https_port).unwrap_or_default())
            .filter(|port| *port != 0);
        let can_repair = owns_snapshot
            && !matches!(
                recovery,
                RemoteRecoveryAction::None
                    | RemoteRecoveryAction::Configure
                    | RemoteRecoveryAction::ConfirmPort
            );
        let recovery_label_str = can_repair.then(|| recovery_label(recovery).to_string());

        let unavailable =
            entry == RemoteAccessEntry::OfficialRelay && self.state.official_relay_limit_exceeded;
        let unavailable_pill =
            unavailable.then(|| relay_traffic_limit_exceeded_pill_label().to_string());

        let snapshot_origin = snapshot
            .and_then(|s| s.origin.clone())
            .filter(|o| !is_official_relay_origin(o));
        let (origin_value, origin_placeholder) = match entry {
            RemoteAccessEntry::Direct => (
                Some(if !self.direct_origin_input.trim().is_empty() {
                    self.direct_origin_input.clone()
                } else {
                    snapshot_origin.clone().unwrap_or_default()
                }),
                Some("https://desktop.example".to_string()),
            ),
            RemoteAccessEntry::SelfHostedRelay => (
                Some(if !self.relay_origin_input.trim().is_empty() {
                    self.relay_origin_input.clone()
                } else {
                    snapshot_origin.clone().unwrap_or_default()
                }),
                Some("https://relay.example".to_string()),
            ),
            RemoteAccessEntry::TailscaleServe => (snapshot_origin.clone(), None),
            RemoteAccessEntry::OfficialRelay | RemoteAccessEntry::LocalNetwork => (None, None),
        };

        let detail_note = if !builtin_origin && entry == RemoteAccessEntry::TailscaleServe {
            snapshot_origin
        } else {
            None
        };
        let error_message = if owns_snapshot {
            snapshot
                .and_then(|s| s.error_code.as_deref())
                .map(remote_error_label)
                .map(str::to_string)
        } else {
            None
        };

        ConnectionEntryItem {
            kind,
            name: connection_entry_name(entry).to_string(),
            description: connection_entry_description(entry).to_string(),
            status_label: status_label.to_string(),
            status_tone: color_name_to_pairing_tone(status_color),
            recommended,
            unavailable,
            unavailable_pill,
            advanced,
            enabled,
            ready,
            can_repair,
            recovery_label: recovery_label_str,
            confirm_port,
            origin_value,
            origin_placeholder,
            detail_note,
            error_message,
        }
    }

    fn handle_nsh_command(&mut self, command: MobilePairingCommand, cx: &mut Context<Self>) {
        if self.closing_dialog {
            return;
        }
        match command {
            MobilePairingCommand::OpenDocs => {
                cx.open_url(DOCS_REMOTE_MOBILE_URL);
            }
            MobilePairingCommand::Close => {
                self.close_dialog_requested = true;
                cx.notify();
            }
            MobilePairingCommand::SelectPage(page) => match page {
                MobilePairingPage::Setup => self.dispatch_action(RemoteAccessAction::ShowSetup, cx),
                MobilePairingPage::Pairing => {
                    self.dispatch_action(RemoteAccessAction::ShowPairing, cx)
                }
                MobilePairingPage::Devices => {
                    self.dispatch_action(RemoteAccessAction::ShowDevices, cx)
                }
            },
            MobilePairingCommand::SelectEntry(kind) => {
                let entry = from_nsh_entry_kind(kind);
                self.dispatch_action(RemoteAccessAction::SelectConnectionEntry(entry), cx);
            }
            MobilePairingCommand::SetPermission(permission) => {
                let level = from_nsh_permission(permission);
                if self.state.selected_entry == RemoteAccessEntry::LocalNetwork
                    || (self.state.page == RemoteAccessPage::Pairing
                        && self.state.active_zero_config_window.is_some()
                        && self.state.active_offer.is_none())
                {
                    self.dispatch_action(RemoteAccessAction::SetZeroConfigPermission(level), cx);
                } else {
                    self.dispatch_action(RemoteAccessAction::SetPermission(level), cx);
                }
            }
            MobilePairingCommand::EnableMethod { entry, origin } => {
                let target = from_nsh_entry_kind(entry);
                if let Some(origin) = origin {
                    match target {
                        RemoteAccessEntry::Direct => self.direct_origin_input = origin,
                        RemoteAccessEntry::SelfHostedRelay => self.relay_origin_input = origin,
                        _ => {}
                    }
                }
                self.dispatch_action(RemoteAccessAction::SelectConnectionEntry(target), cx);
                if let Some(method) = target.remote_method() {
                    self.dispatch_action(RemoteAccessAction::EnableMethod(method), cx);
                }
            }
            MobilePairingCommand::ConfirmTailscalePort(port) => {
                self.dispatch_action(RemoteAccessAction::ConfirmTailscalePort(port), cx);
            }
            MobilePairingCommand::DismissTailscalePortPrompt => {
                self.state.tailscale_port_prompt = None;
                cx.notify();
            }
            MobilePairingCommand::DisableMethod(entry) => {
                if let Some(method) = from_nsh_entry_kind(entry).remote_method() {
                    self.dispatch_action(RemoteAccessAction::DisableMethod(method), cx);
                }
            }
            MobilePairingCommand::RepairMethod(entry) => {
                if let Some(method) = from_nsh_entry_kind(entry).remote_method() {
                    self.dispatch_action(RemoteAccessAction::RepairMethod(method), cx);
                }
            }
            MobilePairingCommand::DisableAll => {
                self.dispatch_action(RemoteAccessAction::DisableAll, cx);
            }
            MobilePairingCommand::StartPairing => {
                if self.state.selected_entry == RemoteAccessEntry::LocalNetwork {
                    self.dispatch_action(RemoteAccessAction::StartZeroConfigPairing, cx);
                } else {
                    self.dispatch_action(RemoteAccessAction::CreateOffer, cx);
                }
            }
            MobilePairingCommand::SelectOfferTransport(index) => {
                if let Some(method) = self
                    .state
                    .active_offer
                    .as_ref()
                    .and_then(|offer| offer.entries.get(index))
                    .map(|entry| entry.method)
                {
                    self.dispatch_action(RemoteAccessAction::SelectEntry(method), cx);
                }
            }
            MobilePairingCommand::CopyPairingLink => {
                self.dispatch_action(RemoteAccessAction::CopyLink, cx);
            }
            MobilePairingCommand::RegenerateOffer => {
                self.dispatch_action(RemoteAccessAction::RegenerateOffer, cx);
            }
            MobilePairingCommand::CancelOffer => {
                self.dispatch_action(RemoteAccessAction::CancelOffer, cx);
            }
            MobilePairingCommand::DismissOffer => {
                self.dispatch_action(RemoteAccessAction::DismissOffer, cx);
            }
            MobilePairingCommand::CancelLanWindow { zero_config } => {
                let action = if zero_config {
                    RemoteAccessAction::CancelZeroConfigPairing
                } else {
                    RemoteAccessAction::CancelLanPairing
                };
                self.dispatch_action(action, cx);
            }
            MobilePairingCommand::ApproveLanRequest {
                zero_config,
                request_id,
            } => {
                if let Ok(req_id) = RequestId::parse(&request_id) {
                    let action = if zero_config {
                        RemoteAccessAction::ApproveZeroConfigPairing(req_id)
                    } else {
                        RemoteAccessAction::ApproveLanPairing(req_id)
                    };
                    self.dispatch_action(action, cx);
                }
            }
            MobilePairingCommand::RejectLanRequest {
                zero_config,
                request_id,
            } => {
                if let Ok(req_id) = RequestId::parse(&request_id) {
                    let action = if zero_config {
                        RemoteAccessAction::RejectZeroConfigPairing(req_id)
                    } else {
                        RemoteAccessAction::RejectLanPairing(req_id)
                    };
                    self.dispatch_action(action, cx);
                }
            }
            MobilePairingCommand::RefreshDevices => {
                self.dispatch_action(RemoteAccessAction::RefreshDevices, cx);
            }
            MobilePairingCommand::SelectDevicePage(page) => {
                self.dispatch_action(RemoteAccessAction::SelectDevicePage(page), cx);
            }
            MobilePairingCommand::SetPhoneControlAllowed { device_id, allowed } => {
                self.dispatch_action(
                    RemoteAccessAction::SetPhoneControlAllowed { device_id, allowed },
                    cx,
                );
            }
            MobilePairingCommand::RenameDevice { device_id, name } => {
                self.dispatch_action(
                    RemoteAccessAction::RenameDevice {
                        device_id,
                        display_name: name,
                    },
                    cx,
                );
            }
            MobilePairingCommand::RevokeDevice(device_id) => {
                self.dispatch_action(RemoteAccessAction::RevokeDevice(device_id), cx);
            }
            MobilePairingCommand::RestoreDevice(device_id) => {
                self.dispatch_action(RemoteAccessAction::RestoreDevice(device_id), cx);
            }
            MobilePairingCommand::DeleteDevice(device_id) => {
                self.dispatch_action(RemoteAccessAction::DeleteDevice(device_id), cx);
            }
            MobilePairingCommand::ReportContentHeight { page, height_px } => {
                let target_page = from_nsh_page(page);
                let next_h = f32::from(height_px);
                let changed = self
                    .measured_content_height
                    .is_none_or(|(prev_page, prev_h)| {
                        prev_page != target_page || (prev_h - next_h).abs() >= 1.5
                    });
                if changed {
                    self.measured_content_height = Some((target_page, next_h));
                    cx.notify();
                }
            }
        }
    }

    fn preferred_dialog_height(&self, dialog_width: f32) -> f32 {
        if self.closing_dialog && self.last_applied_dialog_height > 0.0 {
            return self.last_applied_dialog_height;
        }
        if let Some((measured_page, height)) = self.measured_content_height
            && measured_page == self.state.page
        {
            return height;
        }
        self.estimated_dialog_height(dialog_width)
    }

    fn estimated_dialog_height(&self, dialog_width: f32) -> f32 {
        let header_and_padding = if dialog_width >= 600.0 { 92.0 } else { 134.0 };
        let body = match self.state.page {
            RemoteAccessPage::Setup => {
                if dialog_width >= 580.0 {
                    284.0
                } else {
                    490.0
                }
            }
            RemoteAccessPage::Pairing => {
                if let Some(offer) = self.state.active_offer.as_ref() {
                    if dialog_width >= 600.0 && offer.qr_size_px <= 300 {
                        (offer.qr_size_px as f32 + 124.0).max(340.0)
                    } else {
                        offer.qr_size_px as f32 + 280.0
                    }
                } else {
                    340.0
                }
            }
            RemoteAccessPage::Devices => {
                let rows = self.state.device_page_slice().len();
                if rows == 0 {
                    240.0
                } else {
                    let row_h = if dialog_width < 560.0 { 86.0 } else { 58.0 };
                    let pager_h = if self.state.device_page_count() > 1 {
                        44.0
                    } else {
                        0.0
                    };
                    38.0 + (rows as f32 * row_h) + pager_h
                }
            }
        };
        header_and_padding + body
    }

    fn ensure_nsh_host(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<nsh_platform_gpui::AppView> {
        // Keep the exiting dialog visually frozen while Dialog's fade-out animation plays.
        if self.closing_dialog
            && let Some(host) = self.nsh_host.as_ref()
        {
            return host.view.clone();
        }

        let needs_reset = self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.env.needs_font_table_reset(cx));
        if needs_reset && let Some(old) = self.nsh_host.take() {
            old.view.read(cx).stop();
        }

        if self.nsh_host.is_none() {
            let initial = self.build_nsh_snapshot(1, cx);
            let (bridge, mut command_rx) = MobilePairingBridge::new(initial.clone());
            let (view, env) = mount_topbar_nsh_view::<MobilePairingRoot, _, _>(
                "vibex.desktop.mobile_pairing",
                bridge.clone(),
                false,
                window,
                cx,
            );
            let command_task = cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    while let Some(command) = command_rx.next().await {
                        let res = entity.update(cx, |this, cx| {
                            this.handle_nsh_command(command, cx);
                        });
                        if res.is_err() {
                            break;
                        }
                    }
                },
            );
            self.nsh_host = Some(MobilePairingNshHost {
                bridge,
                view,
                env,
                _command_task: command_task,
                last_snapshot: Some(initial),
            });
        }

        let view_handle = self
            .nsh_host
            .as_ref()
            .expect("mobile pairing NSH host initialized")
            .view
            .clone();
        let env_changed = self
            .nsh_host
            .as_mut()
            .expect("mobile pairing NSH host initialized")
            .env
            .sync(&view_handle, false, cx);

        let next_rev = self
            .nsh_host
            .as_ref()
            .expect("mobile pairing NSH host initialized")
            .env
            .revision;
        let mut candidate = self.build_nsh_snapshot(next_rev, cx);
        let should_push = env_changed
            || self
                .nsh_host
                .as_ref()
                .and_then(|h| h.last_snapshot.as_ref())
                .is_none_or(|prev| {
                    let mut prev_cmp = prev.clone();
                    prev_cmp.revision = candidate.revision;
                    prev_cmp != candidate
                });
        if should_push {
            let host = self
                .nsh_host
                .as_mut()
                .expect("mobile pairing NSH host initialized");
            candidate.revision = host.env.next_revision();
            host.bridge.push_snapshot(candidate.clone());
            host.last_snapshot = Some(candidate);
        }

        self.nsh_host
            .as_ref()
            .expect("mobile pairing NSH host initialized")
            .view
            .clone()
    }

    /// Announces the pending light hint on the notification layer.
    ///
    /// The hint answers an action the user just took, so it is shown through the
    /// workbench's hint card rather than a page banner: the banner sat in the
    /// layout until the next action happened to clear it, and it pushed the
    /// connection list down while it was there.
    fn present_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(notice) = self.state.notice.take() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            let tone = match notice.tone {
                RemoteAccessNoticeTone::Success => NotificationType::Success,
                RemoteAccessNoticeTone::Error => NotificationType::Error,
            };
            hint_layer::push(
                window,
                hint_notification(tone, notice.message)
                    .id::<RemoteAccessNoticeNotification>()
                    .autohide(true),
                cx,
            );
        });
    }
}

#[cfg(feature = "e2e-test-support")]
pub struct RemoteAccessPairingE2eDriver {
    pairing: Entity<RemoteAccessPairing>,
}

#[cfg(feature = "e2e-test-support")]
impl RemoteAccessPairingE2eDriver {
    pub fn new(runtime: Arc<DesktopRuntime>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let facade = Arc::new(vibex_backend::NativeBackend::new(runtime)).facade();
        let device = facade.device().clone();
        let phone = Some(facade.phone().clone());
        let pairing =
            cx.new(|cx| RemoteAccessPairing::new(device, phone, None, Vec::new(), window, cx));
        pairing.update(cx, |pairing, cx| {
            pairing.dispatch_action(RemoteAccessAction::Refresh, cx)
        });
        Self { pairing }
    }

    pub fn dispatch(
        &mut self,
        action: RemoteAccessPairingE2eAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> VibexResult<()> {
        let action = match action {
            RemoteAccessPairingE2eAction::Refresh => RemoteAccessAction::Refresh,
            RemoteAccessPairingE2eAction::SelectMethod { method } => {
                RemoteAccessAction::SelectConnectionEntry(RemoteAccessEntry::from_remote_method(
                    method,
                ))
            }
            RemoteAccessPairingE2eAction::ConfigureOrigin { method, origin } => {
                if !matches!(
                    method,
                    RemoteConnectivityMethod::Direct | RemoteConnectivityMethod::SelfHostedRelay
                ) {
                    return Err(VibexError::validation(
                        "remote_e2e_origin_method_invalid",
                        "the selected method does not accept an operator origin",
                    ));
                }
                let _ = window;
                let origin = normalize_https_origin(&origin)?;
                self.pairing.update(cx, |pairing, _| match method {
                    RemoteConnectivityMethod::Direct => pairing.direct_origin_input = origin,
                    RemoteConnectivityMethod::SelfHostedRelay => {
                        pairing.relay_origin_input = origin
                    }
                    RemoteConnectivityMethod::TailscaleServe => unreachable!(),
                });
                RemoteAccessAction::SelectConnectionEntry(RemoteAccessEntry::from_remote_method(
                    method,
                ))
            }
            RemoteAccessPairingE2eAction::EnableMethod { method } => {
                RemoteAccessAction::EnableMethod(method)
            }
            RemoteAccessPairingE2eAction::ConfirmTailscalePort { port } => {
                RemoteAccessAction::ConfirmTailscalePort(port)
            }
            RemoteAccessPairingE2eAction::DisableMethod { method } => {
                RemoteAccessAction::DisableMethod(method)
            }
            RemoteAccessPairingE2eAction::RepairMethod { method } => {
                RemoteAccessAction::RepairMethod(method)
            }
            RemoteAccessPairingE2eAction::DisableAll => RemoteAccessAction::DisableAll,
            RemoteAccessPairingE2eAction::SetPermission { permission } => {
                RemoteAccessAction::SetPermission(permission)
            }
            RemoteAccessPairingE2eAction::CreateOffer => RemoteAccessAction::CreateOffer,
            RemoteAccessPairingE2eAction::RegenerateOffer => RemoteAccessAction::RegenerateOffer,
            RemoteAccessPairingE2eAction::CancelOffer => RemoteAccessAction::CancelOffer,
            RemoteAccessPairingE2eAction::SelectEntry { method } => {
                RemoteAccessAction::SelectEntry(method)
            }
        };
        self.pairing
            .update(cx, |pairing, cx| pairing.dispatch_action(action, cx));
        Ok(())
    }

    pub fn snapshot(&self, cx: &App) -> RemoteAccessPairingE2eSnapshot {
        self.pairing.read(cx).state.e2e_snapshot()
    }

    pub fn copy_pairing_link_once(&mut self, cx: &mut Context<Self>) -> VibexResult<String> {
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        self.pairing.update(cx, |pairing, cx| {
            pairing.dispatch_action(RemoteAccessAction::CopyLink, cx)
        });
        let value = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|value| !value.is_empty() && value.len() <= 16 * 1024)
            .ok_or_else(|| {
                VibexError::capability(
                    "remote_e2e_clipboard_unavailable",
                    "the product pairing action did not produce a bounded clipboard value",
                )
            })?;
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        Ok(value)
    }
}

#[cfg(feature = "e2e-test-support")]
impl Render for RemoteAccessPairingE2eDriver {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.pairing.clone()
    }
}

impl Render for RemoteAccessPairing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.closing_dialog {
            self.present_notice(window, cx);
            let _safe_snapshot = self.state.safe_snapshot();
            if self.close_dialog_requested {
                self.close_dialog_requested = false;
                window.defer(cx, |window, cx| {
                    window.close_dialog(cx);
                });
            }
            let viewport = window.viewport_size();
            let dialog_width = (f32::from(viewport.width) - 32.0).clamp(280.0, DIALOG_MAX_WIDTH);
            let target_height = pairing_dialog_height(
                self.preferred_dialog_height(dialog_width),
                f32::from(viewport.height),
            );
            let previous_height = self.last_applied_dialog_height;
            if (previous_height - target_height).abs() >= 1.0 {
                self.last_applied_dialog_height = target_height;
                if previous_height > 0.0 {
                    window.defer(cx, |window, _| {
                        window.refresh();
                    });
                }
            }
        }
        let nsh_view = self.ensure_nsh_host(window, cx);
        div()
            .id("remote-access-pairing")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .min_h_0()
            .rounded(px(DIALOG_RADIUS))
            .overflow_hidden()
            .child(nsh_view.cached(gpui::StyleRefinement::default().size_full()))
    }
}

pub(crate) fn open_remote_access_pairing(
    device: Arc<dyn DeviceBackend>,
    phone: Option<Arc<dyn PhoneBackend>>,
    remote_target_label: Option<String>,
    active_transport_entries: Vec<MobileConnectionEntryKind>,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|cx| {
        RemoteAccessPairing::new(
            device,
            phone,
            remote_target_label,
            active_transport_entries,
            window,
            cx,
        )
    });
    let focus_handle = view.read(cx).focus_handle.clone();
    view.update(cx, |view, cx| {
        view.dispatch_action(RemoteAccessAction::Refresh, cx)
    });
    let close_view = view.clone();
    let height_view = view.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let close_view = close_view.clone();
        let view_for_content = view.clone();
        let viewport = window.viewport_size();
        let dialog_width = (f32::from(viewport.width) - 32.0).clamp(280.0, DIALOG_MAX_WIDTH);
        let dialog_max_height = pairing_dialog_max_height(f32::from(viewport.height));
        let preferred_height = height_view.read(cx).preferred_dialog_height(dialog_width);
        let dialog_height = pairing_dialog_height(preferred_height, f32::from(viewport.height));
        let is_dark = cx.theme().is_dark();
        let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
        dialog
            .centered()
            .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
            .p_0()
            .border_0()
            .border_color(gpui::transparent_black())
            .close_button(false)
            .w(px(dialog_width))
            .max_w(px(dialog_width))
            .h(px(dialog_height))
            .max_h(px(dialog_max_height))
            .rounded(px(DIALOG_RADIUS))
            .bg(gpui::transparent_black())
            .text_color(popover_foreground)
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.min_h_0().child(view_for_content.clone()))
            .on_close(move |_, _, cx| {
                close_view.update(cx, |view, cx| view.dismiss(cx));
            })
    });
    focus_handle.focus(window, cx);
}

fn pairing_dialog_max_height(viewport_height: f32) -> f32 {
    (viewport_height - 32.0).max(1.0)
}

fn pairing_dialog_height(preferred_height: f32, viewport_height: f32) -> f32 {
    let max_height = pairing_dialog_max_height(viewport_height);
    let min_height = 240.0_f32.min(max_height);
    preferred_height.clamp(min_height, max_height)
}

fn compose_private_offer(
    method: RemoteConnectivityMethod,
    launch_fragment: String,
) -> VibexResult<PrivateOfferMaterial> {
    let mut launch_url = Url::parse(&format!("vibex://open/{}", pairing_transport_name(method)))
        .map_err(|_| {
            VibexError::validation(
                "remote_pairing_entry_invalid",
                "mobile pairing entry is invalid",
            )
        })?;
    let fragment = launch_fragment.strip_prefix('#').ok_or_else(|| {
        VibexError::validation(
            "remote_pairing_launch_fragment_invalid",
            "pairing launch fragment is invalid",
        )
    })?;
    launch_url.set_fragment(Some(fragment));
    let (qr_matrix, qr_size_px) = encode_qr_matrix(launch_url.as_str())?;
    Ok(PrivateOfferMaterial {
        launch_fragment,
        launch_url,
        qr_matrix,
        qr_size_px,
    })
}

fn backend_err_to_vibex(error: vibex_backend::BackendError) -> VibexError {
    VibexError::new(vibex_core::ErrorCategory::Remote, error.code, error.message)
}

fn pairing_transport_name(method: RemoteConnectivityMethod) -> &'static str {
    match method {
        RemoteConnectivityMethod::TailscaleServe => "tailnet",
        RemoteConnectivityMethod::Direct => "direct",
        RemoteConnectivityMethod::SelfHostedRelay => "self_hosted_relay",
    }
}

fn format_verification_code(value: &str) -> String {
    if value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_digit()) {
        format!("{} {}", &value[..3], &value[3..])
    } else {
        "--- ---".to_string()
    }
}

fn qr_module_scale(image_modules: usize) -> usize {
    (QR_TARGET_MAX_SIZE_PX / image_modules.max(1)).clamp(QR_MIN_MODULE_SCALE, QR_MAX_MODULE_SCALE)
}

fn encode_qr_matrix(value: &str) -> VibexResult<(QrCodeMatrix, u32)> {
    let code = QrCode::with_error_correction_level(value.as_bytes(), EcLevel::L).map_err(|_| {
        VibexError::validation(
            "remote_pairing_qr_encode_failed",
            "pairing QR could not be encoded",
        )
    })?;
    let modules = code.width();
    let image_modules = modules.saturating_add(QR_QUIET_ZONE_MODULES * 2);
    let module_scale = qr_module_scale(image_modules);
    let image_size = image_modules.saturating_mul(module_scale);
    let image_size = u32::try_from(image_size).map_err(|_| {
        VibexError::validation(
            "remote_pairing_qr_size_invalid",
            "pairing QR dimensions are invalid",
        )
    })?;
    let mut dark = Vec::with_capacity(modules.saturating_mul(modules));
    for y in 0..modules {
        for x in 0..modules {
            dark.push(code[(x, y)] == QrColor::Dark);
        }
    }
    Ok((
        QrCodeMatrix {
            modules,
            quiet_zone: QR_QUIET_ZONE_MODULES,
            module_scale,
            size_px: image_size,
            dark: Arc::from(dark),
        },
        image_size,
    ))
}

fn to_nsh_entry_kind(entry: RemoteAccessEntry) -> MobileConnectionEntryKind {
    match entry {
        RemoteAccessEntry::OfficialRelay => MobileConnectionEntryKind::OfficialRelay,
        RemoteAccessEntry::LocalNetwork => MobileConnectionEntryKind::LocalNetwork,
        RemoteAccessEntry::TailscaleServe => MobileConnectionEntryKind::TailscaleServe,
        RemoteAccessEntry::Direct => MobileConnectionEntryKind::Direct,
        RemoteAccessEntry::SelfHostedRelay => MobileConnectionEntryKind::SelfHostedRelay,
    }
}

fn from_nsh_entry_kind(kind: MobileConnectionEntryKind) -> RemoteAccessEntry {
    match kind {
        MobileConnectionEntryKind::OfficialRelay => RemoteAccessEntry::OfficialRelay,
        MobileConnectionEntryKind::LocalNetwork => RemoteAccessEntry::LocalNetwork,
        MobileConnectionEntryKind::TailscaleServe => RemoteAccessEntry::TailscaleServe,
        MobileConnectionEntryKind::Direct => RemoteAccessEntry::Direct,
        MobileConnectionEntryKind::SelfHostedRelay => RemoteAccessEntry::SelfHostedRelay,
    }
}

fn to_nsh_permission(permission: RemoteDevicePermissionLevel) -> MobilePairingPermission {
    match permission {
        RemoteDevicePermissionLevel::PeerBotOnly | RemoteDevicePermissionLevel::ReadOnly => {
            MobilePairingPermission::ReadOnly
        }
        RemoteDevicePermissionLevel::ApproveOnly => MobilePairingPermission::ApproveOnly,
        RemoteDevicePermissionLevel::FullControl => MobilePairingPermission::FullControl,
    }
}

fn from_nsh_permission(permission: MobilePairingPermission) -> RemoteDevicePermissionLevel {
    match permission {
        MobilePairingPermission::ReadOnly => RemoteDevicePermissionLevel::ReadOnly,
        MobilePairingPermission::ApproveOnly => RemoteDevicePermissionLevel::ApproveOnly,
        MobilePairingPermission::FullControl => RemoteDevicePermissionLevel::FullControl,
    }
}

fn from_nsh_page(page: MobilePairingPage) -> RemoteAccessPage {
    match page {
        MobilePairingPage::Setup => RemoteAccessPage::Setup,
        MobilePairingPage::Pairing => RemoteAccessPage::Pairing,
        MobilePairingPage::Devices => RemoteAccessPage::Devices,
    }
}

fn color_name_to_pairing_tone(color: ColorName) -> PairingTone {
    match color {
        ColorName::Green => PairingTone::Success,
        ColorName::Amber | ColorName::Yellow | ColorName::Orange => PairingTone::Warning,
        ColorName::Red => PairingTone::Danger,
        ColorName::Blue | ColorName::Cyan | ColorName::Indigo | ColorName::Sky => {
            PairingTone::Primary
        }
        _ => PairingTone::Muted,
    }
}

fn pairing_entries(summary: &RemotePairingOfferSummary) -> Vec<PairingEntry> {
    let mut entries = Vec::new();
    for candidate in &summary.direct_candidates {
        let method = match candidate.transport {
            RemotePairingTransport::Tailnet => RemoteConnectivityMethod::TailscaleServe,
            RemotePairingTransport::Direct => RemoteConnectivityMethod::Direct,
            RemotePairingTransport::SelfHostedRelay | RemotePairingTransport::Unknown => continue,
        };
        if !entries
            .iter()
            .any(|entry: &PairingEntry| entry.method == method)
        {
            entries.push(PairingEntry { method });
        }
    }
    if summary.relay_candidate.is_some() {
        entries.push(PairingEntry {
            method: RemoteConnectivityMethod::SelfHostedRelay,
        });
    }
    entries.sort_by_key(|entry| method_index(entry.method));
    entries
}

fn preferred_pairing_entry(
    entries: &[PairingEntry],
    preferred: Option<RemoteConnectivityMethod>,
    fallback: Option<RemoteConnectivityMethod>,
) -> Option<RemoteConnectivityMethod> {
    preferred
        .filter(|method| entries.iter().any(|entry| entry.method == *method))
        .or_else(|| fallback.filter(|method| entries.iter().any(|entry| entry.method == *method)))
        .or_else(|| {
            entries
                .iter()
                .any(|entry| entry.method == RemoteConnectivityMethod::TailscaleServe)
                .then_some(RemoteConnectivityMethod::TailscaleServe)
        })
        .or_else(|| entries.first().map(|entry| entry.method))
}

fn countdown_label(seconds: i64) -> String {
    let seconds = seconds.max(0) as u64;
    match locale::current_locale() {
        locale::ResolvedLocale::En => format!("{seconds}s"),
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
            format!("{seconds} 秒")
        }
        _ => format!("{seconds}s"),
    }
}

fn method_short_name(method: RemoteConnectivityMethod) -> &'static str {
    match method {
        RemoteConnectivityMethod::TailscaleServe => "Tailscale Serve",
        RemoteConnectivityMethod::Direct => {
            locale::text("Direct HTTPS", "自管 Direct HTTPS", "自管 Direct HTTPS")
        }
        RemoteConnectivityMethod::SelfHostedRelay => {
            locale::text("Self-hosted Relay", "自建 Relay", "自建 Relay")
        }
    }
}

fn connection_entry_name(entry: RemoteAccessEntry) -> &'static str {
    match entry {
        RemoteAccessEntry::OfficialRelay => {
            locale::text("Official relay", "官方中继服务", "官方中繼服務")
        }
        RemoteAccessEntry::LocalNetwork => {
            locale::text("Local network pairing", "局域网配对", "區域網路配對")
        }
        entry => match entry.remote_method() {
            Some(method) => method_short_name(method),
            None => locale::text("Remote access", "远程访问", "遠端存取"),
        },
    }
}

fn connection_entry_description(entry: RemoteAccessEntry) -> &'static str {
    match entry {
        RemoteAccessEntry::OfficialRelay => locale::text(
            "Pair through the relay built into Vibex",
            "通过 Vibex 内置的中继服务配对",
            "透過 Vibex 內建的中繼服務配對",
        ),
        RemoteAccessEntry::LocalNetwork => locale::text(
            "Discover this computer on the same network",
            "在同一网络中发现此电脑",
            "在同一網路中探索此電腦",
        ),
        entry => match entry.remote_method() {
            Some(method) => method_description(method),
            None => locale::text(
                "Reach this runtime remotely",
                "远程访问此运行时",
                "遠端存取此執行階段",
            ),
        },
    }
}

/// True when a reported relay origin is the built-in one.
///
/// The comparison lives in `vibex-core` because the TUI and the mobile client
/// have to agree with the desktop about which relay they are looking at.
fn is_official_relay_origin(origin: &str) -> bool {
    vibex_core::is_official_relay_origin(origin)
}

/// Whether one of the two relay rows owns the relay the runtime is serving.
///
/// The official row owns the built-in origin and the self-hosted row owns
/// everything else, so exactly one of them reports the shared relay method's
/// state. A relay with no origin is configured nowhere, so neither row owns it.
/// Every non-relay entry owns its own method unconditionally.
fn entry_owns_relay_snapshot(entry: RemoteAccessEntry, origin: Option<&str>) -> bool {
    if entry.remote_method() != Some(RemoteConnectivityMethod::SelfHostedRelay) {
        return true;
    }
    let Some(origin) = origin else {
        return false;
    };
    entry.uses_builtin_relay_origin() == is_official_relay_origin(origin)
}

#[cfg(feature = "e2e-test-support")]
fn remote_access_mutation_name(mutation: RemoteAccessMutation) -> &'static str {
    match mutation {
        RemoteAccessMutation::Enable(_) => "enable_method",
        RemoteAccessMutation::Disable(_) => "disable_method",
        RemoteAccessMutation::Repair(_) => "repair_method",
        RemoteAccessMutation::DisableAll => "disable_all",
        RemoteAccessMutation::CreateOffer => "create_offer",
        RemoteAccessMutation::RegenerateOffer => "regenerate_offer",
        RemoteAccessMutation::CancelOffer => "cancel_offer",
        RemoteAccessMutation::CancelLanPairing => "cancel_lan_pairing",
        RemoteAccessMutation::ApproveLanPairing => "approve_lan_pairing",
        RemoteAccessMutation::RejectLanPairing => "reject_lan_pairing",
        RemoteAccessMutation::StartZeroConfigPairing => "start_zero_config_pairing",
        RemoteAccessMutation::CancelZeroConfigPairing => "cancel_zero_config_pairing",
        RemoteAccessMutation::ApproveZeroConfigPairing => "approve_zero_config_pairing",
        RemoteAccessMutation::RejectZeroConfigPairing => "reject_zero_config_pairing",
    }
}

fn method_index(method: RemoteConnectivityMethod) -> usize {
    match method {
        RemoteConnectivityMethod::TailscaleServe => 0,
        RemoteConnectivityMethod::Direct => 1,
        RemoteConnectivityMethod::SelfHostedRelay => 2,
    }
}

fn method_description(method: RemoteConnectivityMethod) -> &'static str {
    match method {
        RemoteConnectivityMethod::TailscaleServe => locale::text(
            "Private remote access through your Tailnet",
            "通过 Tailnet 建立私有远程连接",
            "透過 Tailnet 建立私人遠端連線",
        ),
        RemoteConnectivityMethod::Direct => locale::text(
            "Connect through an operator-managed HTTPS endpoint",
            "通过自管 HTTPS 地址直接连接",
            "透過自管 HTTPS 位址直接連線",
        ),
        RemoteConnectivityMethod::SelfHostedRelay => locale::text(
            "Connect through a self-hosted encrypted relay",
            "通过自建加密 Relay 连接",
            "透過自建加密 Relay 連線",
        ),
    }
}

fn method_short_label(method: RemoteConnectivityMethod) -> &'static str {
    match method {
        RemoteConnectivityMethod::TailscaleServe => {
            locale::text("Tailnet", "Tailnet 专线", "Tailnet 專線")
        }
        RemoteConnectivityMethod::Direct => locale::text("Direct", "直连", "直連"),
        RemoteConnectivityMethod::SelfHostedRelay => locale::text("Relay", "中继", "中繼"),
    }
}

pub(crate) fn permission_label(permission: RemoteDevicePermissionLevel) -> &'static str {
    match permission {
        RemoteDevicePermissionLevel::PeerBotOnly => {
            locale::text("Bot link only", "仅 Bot 互联", "僅 Bot 互聯")
        }
        RemoteDevicePermissionLevel::ReadOnly => locale::text("Read only", "只读", "唯讀"),
        RemoteDevicePermissionLevel::ApproveOnly => {
            locale::text("Approve only", "仅审批", "僅核准")
        }
        RemoteDevicePermissionLevel::FullControl => {
            locale::text("Full control", "完全控制", "完整控制")
        }
    }
}

/// The presence set the device list compares against.
///
/// Device ids are compared as their stored text so the set can be held without
/// cloning a [`DeviceId`] per row on every poll.
pub(crate) fn connected_device_keys(device_ids: Vec<DeviceId>) -> BTreeSet<String> {
    device_ids
        .into_iter()
        .map(|device_id| device_id.as_str().to_string())
        .collect()
}

pub(crate) fn phone_device_map(devices: Vec<PhoneDeviceInfo>) -> BTreeMap<String, PhoneDeviceInfo> {
    devices
        .into_iter()
        .map(|info| (info.device_id.clone(), info))
        .collect()
}

pub(crate) fn paired_device_phone_control(
    display_name: &str,
    revoked: bool,
    phone_info: Option<&PhoneDeviceInfo>,
) -> (PairedDeviceKind, bool, bool, Option<(String, PairingTone)>) {
    let vscreen_supported = phone_info.is_some_and(|info| info.vscreen_supported);
    let device_kind = PairedDeviceKind::classify(display_name, vscreen_supported);
    let phone_control_present =
        device_kind == PairedDeviceKind::Phone && phone_info.is_some() && !revoked;
    let phone_control_allowed =
        phone_control_present && phone_info.is_some_and(|info| info.allowed_on_desktop);
    let phone_vscreen_pill = if phone_control_present {
        phone_info
            .and_then(phone_vscreen_pill)
            .map(|(label, color)| (label.to_string(), color_name_to_pairing_tone(color)))
    } else {
        None
    };
    (
        device_kind,
        phone_control_present,
        phone_control_allowed,
        phone_vscreen_pill,
    )
}

fn phone_vscreen_pill(info: &PhoneDeviceInfo) -> Option<(&'static str, ColorName)> {
    match info.control_state {
        PhoneControlState::AiActive => Some((
            locale::text("AI controlling", "AI 控制中", "AI 控制中"),
            ColorName::Blue,
        )),
        PhoneControlState::AiThinking => Some((
            locale::text("AI thinking", "AI 思考中", "AI 思考中"),
            ColorName::Amber,
        )),
        PhoneControlState::UserTakeover => Some((
            locale::text("User takeover", "用户接管中", "用戶接管中"),
            ColorName::Green,
        )),
        PhoneControlState::UserStopped => {
            Some((locale::text("Stopped", "已急停", "已急停"), ColorName::Red))
        }
        PhoneControlState::Idle | PhoneControlState::Unknown => {
            if info.ready {
                Some((
                    locale::text("VScreen ready", "副屏就绪", "副屏就緒"),
                    ColorName::Green,
                ))
            } else if info.online && (info.vscreen_supported || info.allowed_on_desktop) {
                Some((
                    locale::text("VScreen setup", "副屏待配置", "副屏待設定"),
                    ColorName::Amber,
                ))
            } else {
                None
            }
        }
    }
}

fn device_status_label(status: RemoteDeviceStatus) -> &'static str {
    match status {
        RemoteDeviceStatus::Pending => locale::text("Pending", "待确认", "待確認"),
        RemoteDeviceStatus::Active => locale::text("Active", "已启用", "已啟用"),
        RemoteDeviceStatus::Revoked => locale::text("Revoked", "已撤销", "已撤銷"),
    }
}

fn device_status_color(status: RemoteDeviceStatus) -> ColorName {
    match status {
        RemoteDeviceStatus::Pending => ColorName::Amber,
        RemoteDeviceStatus::Active => ColorName::Green,
        RemoteDeviceStatus::Revoked => ColorName::Neutral,
    }
}

/// The "when" half of a device row: last connection while the grant is live,
/// revocation time once it is gone, and an explicit empty state before the
/// device has ever connected.
pub(crate) fn device_activity_label(device: &RemoteDeviceDetail) -> String {
    match device.status {
        RemoteDeviceStatus::Revoked => match device.revoked_at_ms {
            Some(at) => format!(
                "{} {}",
                locale::text("revoked", "撤销于", "撤銷於"),
                crate::app::relative_time_label(at)
            ),
            None => locale::text("access revoked", "已撤销访问", "已撤銷存取").to_string(),
        },
        RemoteDeviceStatus::Pending => {
            locale::text("waiting for approval", "等待确认", "等待確認").to_string()
        }
        RemoteDeviceStatus::Active => match device.last_seen_at_ms {
            Some(at) => format!(
                "{} {}",
                locale::text("last seen", "最后在线", "最後上線"),
                crate::app::relative_time_label(at)
            ),
            None => locale::text("never connected", "尚未连接", "尚未連線").to_string(),
        },
    }
}

fn device_management_summary(
    paired: usize,
    revoked: usize,
    audit_count: usize,
    audit_count_capped: bool,
) -> String {
    let audit = if audit_count_capped {
        format!("{audit_count}+")
    } else {
        audit_count.to_string()
    };
    match locale::current_locale() {
        locale::ResolvedLocale::En => {
            format!("{paired} paired · {revoked} revoked · {audit} audit records")
        }
        locale::ResolvedLocale::ZhCn => {
            format!("{paired} 台已配对 · {revoked} 台已撤销 · {audit} 条审计记录")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("{paired} 台已配對 · {revoked} 台已撤銷 · {audit} 條稽核記錄")
        }
        _ => {
            format!("{paired} paired · {revoked} revoked · {audit} audit records")
        }
    }
}

fn relay_traffic_limit_exceeded_pill_label() -> &'static str {
    locale::text(
        "Unavailable: limit reached",
        "不可用：已达最大限额",
        "不可用：已達最大限額",
    )
}

/// Pill for a Relay that is refusing this desktop for now.
fn relay_refusal_pill_label(code: &str) -> Option<&'static str> {
    match code {
        vibex_core::RELAY_NETWORK_BLOCKED_CODE => Some(locale::text(
            "Blocked by the Relay",
            "已被中继暂时屏蔽",
            "已被中繼暫時封鎖",
        )),
        vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE => Some(locale::text(
            "Daily limit reached",
            "已达每日限额",
            "已達每日限額",
        )),
        _ => None,
    }
}

fn method_state_label(state: RemoteMethodState) -> &'static str {
    match state {
        RemoteMethodState::Disabled => locale::text("Off", "未启用", "未啟用"),
        RemoteMethodState::Checking => locale::text("Checking", "检查中", "檢查中"),
        RemoteMethodState::ConfirmationNeeded => locale::text("Confirm", "需要确认", "需要確認"),
        RemoteMethodState::Enabling => locale::text("Starting", "启动中", "啟動中"),
        RemoteMethodState::Online => locale::text("Online", "在线", "上線"),
        RemoteMethodState::Degraded => locale::text("Degraded", "连接异常", "連線異常"),
        RemoteMethodState::RepairRequired => locale::text("Repair", "需要修复", "需要修復"),
        RemoteMethodState::Conflict => locale::text("Conflict", "存在冲突", "存在衝突"),
        RemoteMethodState::Stopping => locale::text("Stopping", "停止中", "停止中"),
        RemoteMethodState::Error => locale::text("Error", "错误", "錯誤"),
    }
}

fn method_state_color(state: RemoteMethodState) -> ColorName {
    match state {
        RemoteMethodState::Online => ColorName::Green,
        RemoteMethodState::Checking
        | RemoteMethodState::ConfirmationNeeded
        | RemoteMethodState::Enabling
        | RemoteMethodState::Stopping => ColorName::Amber,
        RemoteMethodState::Disabled => ColorName::Neutral,
        RemoteMethodState::Degraded
        | RemoteMethodState::RepairRequired
        | RemoteMethodState::Conflict
        | RemoteMethodState::Error => ColorName::Red,
    }
}

fn recovery_label(action: RemoteRecoveryAction) -> &'static str {
    match action {
        RemoteRecoveryAction::Retry => locale::text("Retry", "重试", "重試"),
        RemoteRecoveryAction::RepairRoute => locale::text("Repair route", "修复路由", "修復路由"),
        RemoteRecoveryAction::ManualCommand => {
            locale::text("Check service", "检查服务", "檢查服務")
        }
        RemoteRecoveryAction::RePair => locale::text("Pair again", "重新配对", "重新配對"),
        RemoteRecoveryAction::None
        | RemoteRecoveryAction::ConfirmPort
        | RemoteRecoveryAction::Configure => locale::text("Repair", "修复", "修復"),
    }
}

fn remote_error_label(code: &str) -> &'static str {
    match code {
        "remote_connectivity_unavailable" => locale::text(
            "Remote connectivity controls require an updated remote runtime with Full Control permission",
            "远程访问配置需要支持该能力的远端运行时与完整控制权限",
            "遠端存取設定需要支援該能力的遠端執行階段與完整控制權限",
        ),
        "remote_phone_control_unavailable" => locale::text(
            "Phone control authorization is unavailable on this backend",
            "当前后端不支持在此修改手机控制授权",
            "目前後端不支援在此修改手機控制授權",
        ),
        "remote_pairing_routes_unavailable" | "remote_zero_config_pairing_routes_unavailable" => {
            locale::text(
                "Enable and validate at least one remote method",
                "请先启用并验证一种远程连接方式",
                "請先啟用並驗證一種遠端連線方式",
            )
        }
        "remote_direct_origin_missing" | "relay_origin_missing" => locale::text(
            "Enter a valid HTTPS origin",
            "请输入有效的 HTTPS 地址",
            "請輸入有效的 HTTPS 位址",
        ),
        "relay_traffic_limit_exceeded" | "official_relay_traffic_limit_exceeded" => locale::text(
            "Relay unavailable: traffic limit reached",
            "中继服务不可用：已达最大限额",
            "中繼服務不可用：已達最大限額",
        ),
        vibex_core::RELAY_NETWORK_BLOCKED_CODE => locale::text(
            "The Relay has temporarily blocked this network. Vibex will retry automatically",
            "中继已暂时屏蔽此网络，Vibex 会自动重试",
            "中繼已暫時封鎖此網路，Vibex 會自動重試",
        ),
        vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE => locale::text(
            "The Relay's daily traffic allowance is used up. Vibex will reconnect after it resets at 00:00 UTC",
            "中继的每日流量额度已用完，Vibex 会在 UTC 00:00 重置后重新连接",
            "中繼的每日流量額度已用完，Vibex 會在 UTC 00:00 重置後重新連線",
        ),
        "relay_rate_limit"
        | "relay_bandwidth_limit"
        | "relay_queue_limit"
        | "relay_connection_limit" => locale::text(
            "The Relay refused the connection at one of its limits",
            "中继因触及其限制而拒绝了连接",
            "中繼因觸及其限制而拒絕了連線",
        ),
        "relay_connection_timeout" => locale::text(
            "The Relay connection timed out. Check your network or proxy settings and try again",
            "连接中继服务超时，请检查当前网络或代理设置后重试",
            "連線中繼服務逾時，請檢查目前網路或代理設定後重試",
        ),
        "relay_connection_failed" => locale::text(
            "Could not connect to the Relay. Check your network or proxy settings and try again",
            "无法连接到中继服务，请检查当前网络或代理设置后重试",
            "無法連線到中繼服務，請檢查目前網路或代理設定後重試",
        ),
        "relay_publication_probe_failed"
        | "relay_publication_probe_invalid"
        | "relay_publication_probe_response_too_large" => locale::text(
            "Could not reach the Relay. Check your network or proxy settings and try again",
            "无法访问中继服务，请检查当前网络或代理设置后重试",
            "無法存取中繼服務，請檢查目前網路或代理設定後重試",
        ),
        "tailscale_not_found" | "tailscale_daemon_offline" | "tailscale_dns_unavailable" => {
            locale::text(
                "Tailscale is unavailable on this device",
                "此设备上的 Tailscale 不可用",
                "此裝置上的 Tailscale 不可用",
            )
        }
        "remote_direct_probe_client_unavailable" => locale::text(
            "The direct network check could not start. Restart Vibex and try again",
            "无法启动直连网络检查，请重启 Vibex 后重试",
            "無法啟動直連網路檢查，請重新啟動 Vibex 後再試",
        ),
        "remote_direct_probe_direct_failed" => locale::text(
            "The private remote entry could not be reached directly. Check Tailscale Serve or the local firewall",
            "无法直连私有远程入口，请检查 Tailscale Serve 或本机防火墙",
            "無法直連私人遠端入口，請檢查 Tailscale Serve 或本機防火牆",
        ),
        "remote_direct_probe_failed" => locale::text(
            "The remote entry could not be verified through the current network or proxy",
            "无法通过当前网络或代理验证远程入口",
            "無法透過目前網路或代理驗證遠端入口",
        ),
        "remote_pairing_offer_expired" | "remote_pairing_offer_unavailable" => locale::text(
            "The pairing offer is no longer active",
            "配对请求已失效",
            "配對請求已失效",
        ),
        "remote_pairing_qr_encode_failed" | "remote_pairing_qr_size_invalid" => locale::text(
            "The pairing QR could not be generated",
            "无法生成配对二维码",
            "無法產生配對 QR Code",
        ),
        "remote_device_list_failed" | "remote_device_list_task_failed" => locale::text(
            "The paired-device list could not be read",
            "无法读取已配对设备列表",
            "無法讀取已配對裝置清單",
        ),
        "remote_device_revoke_failed"
        | "remote_device_revoke_task_failed"
        | "remote_device_unknown"
        | "remote_device_id_invalid" => locale::text(
            "The device could not be revoked. Refresh the list and try again",
            "无法撤销该设备，请刷新列表后重试",
            "無法撤銷該裝置，請重新整理清單後再試",
        ),
        _ => locale::text(
            "Remote access action failed",
            "远程访问操作失败",
            "遠端存取操作失敗",
        ),
    }
}

fn offer_cancel_error_allows_replacement(code: &str) -> bool {
    matches!(
        code,
        "remote_pairing_offer_expired"
            | "remote_pairing_offer_canceled"
            | "remote_pairing_offer_unknown"
            | "remote_pairing_offer_already_claimed"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use vibex_core::{
        DeviceId, RemotePairingCandidate, RemotePairingOffer, RemoteProtocolVersionRange,
        remote_permissions_for_level,
    };
    use vibex_desktop_runtime::{
        LocalClientsSnapshot, REMOTE_CONNECTIVITY_SCHEMA_VERSION, RemoteMethodSnapshot,
        RemoteRecoveryAction, RemoteRouteOwnership,
    };

    fn connectivity(
        last_successful: Option<RemoteConnectivityMethod>,
    ) -> RemoteConnectivitySnapshot {
        RemoteConnectivitySnapshot {
            schema_version: REMOTE_CONNECTIVITY_SCHEMA_VERSION,
            desired_enabled: true,
            running: true,
            generation: 1,
            methods: RemoteConnectivityMethod::ALL
                .into_iter()
                .map(|method| RemoteMethodSnapshot {
                    method,
                    desired_enabled: true,
                    state: RemoteMethodState::Online,
                    origin: Some(match method {
                        RemoteConnectivityMethod::TailscaleServe => {
                            "https://desktop.tailnet.example".to_string()
                        }
                        RemoteConnectivityMethod::Direct => "https://desktop.example".to_string(),
                        RemoteConnectivityMethod::SelfHostedRelay => {
                            "https://relay.example".to_string()
                        }
                    }),
                    https_port: None,
                    candidate_available: true,
                    last_validated_at_ms: Some(1),
                    ownership: RemoteRouteOwnership::External,
                    error_code: None,
                    recovery_action: RemoteRecoveryAction::None,
                })
                .collect(),
            active_route: Some(RemoteConnectivityMethod::TailscaleServe),
            last_successful_pairing_entry: last_successful,
            direct_route_count: 2,
            relay_connected: true,
            gateway_running: true,
            gateway_bound_addr: None,
            local_clients: LocalClientsSnapshot {
                enabled: true,
                listening: true,
                bound_addr: Some(
                    "127.0.0.1:1429"
                        .parse()
                        .expect("a literal loopback address"),
                ),
            },
        }
    }

    #[test]
    fn pairing_hints_use_top_light_notifications_instead_of_a_page_banner() {
        let source = include_str!("remote_access_pairing.rs");
        let presenter = source
            .split_once("    fn present_notice(")
            .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
            .map(|(body, _)| body)
            .expect("pairing notice presenter should remain inspectable");
        assert!(presenter.contains("self.state.notice.take()"));
        assert!(presenter.contains("hint_notification(tone, notice.message)"));
        assert!(presenter.contains(".id::<RemoteAccessNoticeNotification>()"));
        assert!(presenter.contains(".autohide(true)"));
        assert!(presenter.contains("Anchor::TopCenter"));

        let render = source
            .split_once("impl Render for RemoteAccessPairing {")
            .and_then(|(_, tail)| tail.split_once("\n}\n"))
            .map(|(body, _)| body)
            .expect("pairing renderer should remain inspectable");
        assert!(render.contains("self.present_notice(window, cx);"));
        assert!(render.contains("self.ensure_nsh_host(window, cx)"));
    }

    #[test]
    fn relay_refusals_say_the_relay_blocked_this_network_not_self_hosted() {
        assert_eq!(
            remote_error_label(vibex_core::RELAY_NETWORK_BLOCKED_CODE),
            locale::text(
                "The Relay has temporarily blocked this network. Vibex will retry automatically",
                "中继已暂时屏蔽此网络，Vibex 会自动重试",
                "中繼已暫時封鎖此網路，Vibex 會自動重試",
            )
        );
        assert_eq!(
            remote_error_label(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE),
            locale::text(
                "The Relay's daily traffic allowance is used up. Vibex will reconnect after it resets at 00:00 UTC",
                "中继的每日流量额度已用完，Vibex 会在 UTC 00:00 重置后重新连接",
                "中繼的每日流量額度已用完，Vibex 會在 UTC 00:00 重置後重新連線",
            )
        );
        let limited = locale::text(
            "The Relay refused the connection at one of its limits",
            "中继因触及其限制而拒绝了连接",
            "中繼因觸及其限制而拒絕了連線",
        );
        for code in [
            "relay_rate_limit",
            "relay_bandwidth_limit",
            "relay_queue_limit",
            "relay_connection_limit",
        ] {
            assert_eq!(remote_error_label(code), limited);
            assert!(!remote_error_label(code).contains("self-hosted"));
        }
        assert_eq!(
            relay_refusal_pill_label(vibex_core::RELAY_NETWORK_BLOCKED_CODE),
            Some(locale::text(
                "Blocked by the Relay",
                "已被中继暂时屏蔽",
                "已被中繼暫時封鎖",
            ))
        );
        assert_eq!(
            relay_refusal_pill_label(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE),
            Some(locale::text(
                "Daily limit reached",
                "已达每日限额",
                "已達每日限額"
            ))
        );
        assert_eq!(relay_refusal_pill_label("relay_rate_limit"), None);
    }

    #[test]
    fn remote_probe_errors_explain_proxy_and_private_route_failures() {
        assert_eq!(
            remote_error_label("remote_direct_probe_client_unavailable"),
            locale::text(
                "The direct network check could not start. Restart Vibex and try again",
                "无法启动直连网络检查，请重启 Vibex 后重试",
                "無法啟動直連網路檢查，請重新啟動 Vibex 後再試",
            )
        );
        assert_eq!(
            remote_error_label("remote_direct_probe_failed"),
            locale::text(
                "The remote entry could not be verified through the current network or proxy",
                "无法通过当前网络或代理验证远程入口",
                "無法透過目前網路或代理驗證遠端入口",
            )
        );
        assert_eq!(
            remote_error_label("remote_direct_probe_direct_failed"),
            locale::text(
                "The private remote entry could not be reached directly. Check Tailscale Serve or the local firewall",
                "无法直连私有远程入口，请检查 Tailscale Serve 或本机防火墙",
                "無法直連私人遠端入口，請檢查 Tailscale Serve 或本機防火牆",
            )
        );
        assert_eq!(
            remote_error_label("relay_connection_timeout"),
            locale::text(
                "The Relay connection timed out. Check your network or proxy settings and try again",
                "连接中继服务超时，请检查当前网络或代理设置后重试",
                "連線中繼服務逾時，請檢查目前網路或代理設定後重試",
            )
        );
        assert_eq!(
            remote_error_label("relay_connection_failed"),
            locale::text(
                "Could not connect to the Relay. Check your network or proxy settings and try again",
                "无法连接到中继服务，请检查当前网络或代理设置后重试",
                "無法連線到中繼服務，請檢查目前網路或代理設定後重試",
            )
        );
        for code in [
            "relay_publication_probe_failed",
            "relay_publication_probe_invalid",
            "relay_publication_probe_response_too_large",
        ] {
            assert_eq!(
                remote_error_label(code),
                locale::text(
                    "Could not reach the Relay. Check your network or proxy settings and try again",
                    "无法访问中继服务，请检查当前网络或代理设置后重试",
                    "無法存取中繼服務，請檢查目前網路或代理設定後重試",
                )
            );
        }
    }

    fn offer_response() -> RemoteCreatePairingOfferResponse {
        let summary = RemotePairingOfferSummary {
            format_version: 1,
            protocol_range: RemoteProtocolVersionRange::v2(),
            server_id: "server".to_string(),
            server_identity_public_key: "server-public".to_string(),
            offer_id: RequestId::new(),
            expires_at_ms: unix_timestamp_ms() + i64::from(PAIRING_OFFER_TTL_MS),
            direct_candidates: vec![
                RemotePairingCandidate {
                    transport: RemotePairingTransport::Direct,
                    url: "https://desktop.example".to_string(),
                    relay_room_id: None,
                    relay_pc_peer_id: None,
                    relay_pc_public_key: None,
                },
                RemotePairingCandidate {
                    transport: RemotePairingTransport::Tailnet,
                    url: "https://desktop.tailnet.example".to_string(),
                    relay_room_id: None,
                    relay_pc_peer_id: None,
                    relay_pc_public_key: None,
                },
            ],
            relay_candidate: Some(RemotePairingCandidate {
                transport: RemotePairingTransport::SelfHostedRelay,
                url: "https://relay.example".to_string(),
                relay_room_id: Some(vibex_core::RelayRoomId::new()),
                relay_pc_peer_id: Some(vibex_core::RelayPeerId::new()),
                relay_pc_public_key: Some("relay-public".to_string()),
            }),
            permission_level: RemoteDevicePermissionLevel::ReadOnly,
            granted_permissions: remote_permissions_for_level(
                RemoteDevicePermissionLevel::ReadOnly,
            ),
            canceled: false,
            claimed_device_id: None,
        };
        RemoteCreatePairingOfferResponse {
            offer: vibex_core::RemotePairingOffer {
                summary,
                one_time_challenge: "private-challenge-sentinel".to_string(),
                pinned_tls_certificate_der: None,
            },
            launch_fragment: "#/pair/private-fragment-sentinel".to_string(),
        }
    }

    #[test]
    fn remote_access_pairing_follows_selected_connection_method() {
        let mut state = PairingViewState::default();
        state.apply_connectivity(connectivity(Some(RemoteConnectivityMethod::TailscaleServe)));
        // Default Setup selection is OfficialRelay, which maps to SelfHostedRelay.
        state.install_offer(offer_response()).unwrap();
        assert_eq!(state.permission, RemoteDevicePermissionLevel::ReadOnly);
        assert_eq!(
            state.active_offer.as_ref().unwrap().selected_entry,
            RemoteConnectivityMethod::SelfHostedRelay
        );

        // Selecting Tailscale on Setup opens the pairing QR on Tailnet.
        state.select_connection_entry(RemoteAccessEntry::TailscaleServe);
        state.install_offer(offer_response()).unwrap();
        assert_eq!(
            state.active_offer.as_ref().unwrap().selected_entry,
            RemoteConnectivityMethod::TailscaleServe
        );

        // Selecting Direct on Setup opens the pairing QR on Direct.
        state.select_connection_entry(RemoteAccessEntry::Direct);
        state.install_offer(offer_response()).unwrap();
        assert_eq!(
            state.active_offer.as_ref().unwrap().selected_entry,
            RemoteConnectivityMethod::Direct
        );

        // Switching to another entry on Setup and resuming syncs the active QR.
        state.select_connection_entry(RemoteAccessEntry::OfficialRelay);
        state.show_pairing();
        assert_eq!(
            state.active_offer.as_ref().unwrap().selected_entry,
            RemoteConnectivityMethod::SelfHostedRelay
        );

        // Switching QR entry on the Pairing page is preserved when regenerating.
        state
            .active_offer
            .as_mut()
            .unwrap()
            .select_entry(RemoteConnectivityMethod::TailscaleServe)
            .unwrap();
        state.install_offer(offer_response()).unwrap();
        assert_eq!(
            state.active_offer.as_ref().unwrap().selected_entry,
            RemoteConnectivityMethod::TailscaleServe
        );
    }

    #[test]
    fn remote_access_pairing_falls_back_when_selected_entry_is_not_offered() {
        let mut state = PairingViewState::default();
        state.apply_connectivity(connectivity(Some(RemoteConnectivityMethod::Direct)));
        // OfficialRelay is selected by default, so strip relay_candidate from
        // the offer to verify fallback to last_successful_pairing_entry.
        let mut without_relay = offer_response();
        without_relay.offer.summary.relay_candidate = None;
        state.install_offer(without_relay).unwrap();
        assert_eq!(
            state.active_offer.as_ref().unwrap().selected_entry,
            RemoteConnectivityMethod::Direct
        );

        let entries = vec![PairingEntry {
            method: RemoteConnectivityMethod::Direct,
        }];
        assert_eq!(
            preferred_pairing_entry(
                &entries,
                Some(RemoteConnectivityMethod::SelfHostedRelay),
                Some(RemoteConnectivityMethod::TailscaleServe),
            ),
            Some(RemoteConnectivityMethod::Direct)
        );
    }

    #[test]
    fn remote_access_pairing_switches_entry_without_changing_offer() {
        let mut active = ActivePairingOffer::from_response(offer_response(), None, None).unwrap();
        let offer_id = active.offer_id().clone();
        active
            .select_entry(RemoteConnectivityMethod::SelfHostedRelay)
            .unwrap();

        assert_eq!(active.offer_id(), &offer_id);
        assert_eq!(
            active.selected_entry,
            RemoteConnectivityMethod::SelfHostedRelay
        );
        assert_eq!(
            active.summary.permission_level,
            RemoteDevicePermissionLevel::ReadOnly
        );
    }

    #[test]
    fn locked_pairing_segmented_selectors_avoid_broken_disabled_tabs() {
        let source = include_str!("remote_access_pairing.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("pairing tests should remain inspectable");
        assert!(!production.contains("TabBar::segmented"));
        assert!(!production.contains("render_locked_segmented_bar"));

        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("segmented_control("));
        assert!(nsh_source.contains("MobilePairingCommand::SetPermission("));
        assert!(nsh_source.contains("MobilePairingCommand::SelectOfferTransport("));
    }

    #[test]
    fn failed_offer_install_drops_previous_private_material() {
        let mut state = PairingViewState::default();
        state.apply_connectivity(connectivity(None));
        state.install_offer(offer_response()).unwrap();
        let mut invalid = offer_response();
        invalid.launch_fragment = "not-a-fragment".to_string();

        assert!(state.install_offer(invalid).is_err());
        assert!(state.active_offer.is_none());
        assert_eq!(state.permission, RemoteDevicePermissionLevel::ReadOnly);
    }

    #[test]
    fn remote_access_safe_snapshot_never_contains_link_or_qr_payload() {
        let mut state = PairingViewState::default();
        state.apply_connectivity(connectivity(None));
        state.install_offer(offer_response()).unwrap();

        let debug = format!("{:?}", state.safe_snapshot());
        for secret in [
            "private-fragment-sentinel",
            "private-challenge-sentinel",
            "#/pair/",
        ] {
            assert!(!debug.contains(secret));
        }
        assert!(state.safe_snapshot().has_qr);
    }

    #[cfg(feature = "e2e-test-support")]
    #[test]
    fn e2e_snapshot_is_serializable_and_excludes_private_pairing_material() {
        let mut state = PairingViewState::default();
        state.apply_connectivity(connectivity(None));
        state.install_offer(offer_response()).unwrap();

        let serialized = serde_json::to_string(&state.e2e_snapshot()).unwrap();
        for forbidden in [
            "private-fragment-sentinel",
            "private-challenge-sentinel",
            "desktop.example",
            "tailnet.example",
            "relay.example",
            "offerId",
            "deviceId",
            "server-public",
            "#/pair/",
        ] {
            assert!(!serialized.contains(forbidden), "leaked {forbidden}");
        }
        assert!(serialized.contains("remote-access-pairing-e2e.v1"));
        assert!(serialized.contains("\"offerStatus\":\"active\""));
        assert!(serialized.contains("\"permission\":\"read_only\""));
        assert!(serialized.len() < 4_096);
    }

    #[test]
    fn claimed_or_expired_offer_drops_private_material() {
        let mut active = ActivePairingOffer::from_response(offer_response(), None, None).unwrap();
        let mut claimed = active.summary.clone();
        claimed.claimed_device_id = Some(DeviceId::new());
        active.apply_status(claimed, unix_timestamp_ms());
        assert!(active.private.is_none());

        let mut active = ActivePairingOffer::from_response(offer_response(), None, None).unwrap();
        let expires_at_ms = active.summary.expires_at_ms;
        active.apply_status(active.summary.clone(), expires_at_ms);
        assert!(active.private.is_none());
    }

    #[test]
    fn claimed_offer_remains_regeneratable_when_idle() {
        let mut state = PairingViewState::default();
        state.apply_connectivity(connectivity(None));
        state.install_offer(offer_response()).unwrap();
        let active = state.active_offer.as_mut().unwrap();
        let mut claimed = active.summary.clone();
        claimed.claimed_device_id = Some(DeviceId::new());
        active.apply_status(claimed, unix_timestamp_ms());

        assert!(state.can_regenerate_offer());
        state.pending = Some(RemoteAccessMutation::RegenerateOffer);
        assert!(!state.can_regenerate_offer());
    }

    /// A claimed offer leaves every offer action disabled, so the sheet needs
    /// one control that only dismisses it. Without that control the modal sat
    /// over the workbench with nothing enabled and the user could not get back.
    #[test]
    fn a_claimed_offer_has_a_dismissal_control() {
        let source = include_str!("remote_access_pairing.rs");
        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("MobilePairingCommand::DismissOffer"));

        let handler = source
            .split_once("    fn handle_nsh_command(")
            .and_then(|(_, tail)| tail.split_once("\n    fn ensure_nsh_host("))
            .map(|(body, _)| body)
            .expect("the NSH command handler should remain inspectable");
        assert!(handler.contains("MobilePairingCommand::DismissOffer"));
        assert!(handler.contains("RemoteAccessAction::DismissOffer"));

        let dispatcher = source
            .split_once("    fn dispatch_action(")
            .and_then(|(_, tail)| tail.split_once("\n    fn refresh("))
            .map(|(body, _)| body)
            .expect("the action dispatcher should remain inspectable");
        assert!(dispatcher.contains("RemoteAccessAction::DismissOffer => self.dismiss_offer(cx)"));
    }

    #[test]
    fn zero_config_pairing_does_not_require_a_remote_route() {
        let mut state = PairingViewState::default();
        assert!(state.can_start_zero_config_pairing());

        let mut snapshot = connectivity(None);
        snapshot.desired_enabled = false;
        snapshot.running = false;
        snapshot.active_route = None;
        for method in &mut snapshot.methods {
            method.desired_enabled = false;
            method.state = RemoteMethodState::Disabled;
            method.candidate_available = false;
        }
        state.apply_connectivity(snapshot);

        assert!(state.can_start_zero_config_pairing());
        state.pending = Some(RemoteAccessMutation::StartZeroConfigPairing);
        assert!(!state.can_start_zero_config_pairing());
    }

    #[test]
    fn claimed_offer_cancel_error_allows_replacement() {
        for code in [
            "remote_pairing_offer_expired",
            "remote_pairing_offer_canceled",
            "remote_pairing_offer_unknown",
            "remote_pairing_offer_already_claimed",
        ] {
            assert!(offer_cancel_error_allows_replacement(code), "{code}");
        }
        assert!(!offer_cancel_error_allows_replacement(
            "remote_pairing_server_identity_mismatch"
        ));
    }

    #[test]
    fn the_connection_list_offers_only_ways_to_reach_this_runtime_from_outside() {
        let source = include_str!("remote_access_pairing.rs");
        let snapshot_builder = source
            .split_once("    fn build_nsh_snapshot(")
            .and_then(|(_, tail)| tail.split_once("\n    fn project_connection_entry("))
            .map(|(body, _)| body)
            .expect("the NSH snapshot builder should remain inspectable");
        assert!(snapshot_builder.contains("RemoteAccessEntry::LocalNetwork"));
        assert!(!snapshot_builder.contains(concat!("Local", "Clients")));
        assert!(!source.contains(concat!("RemoteAccessEntry::Local", "Clients")));
        assert!(!source.contains(concat!("remote-access-local-", "clients")));
        assert!(!source.contains(concat!("SetLocal", "Clients")));
    }

    #[test]
    fn pairing_dialog_width_and_adaptive_height_fit_the_viewport() {
        let narrow = (360.0_f32 - 32.0).clamp(280.0, DIALOG_MAX_WIDTH);
        let wide = (1_440.0_f32 - 32.0).clamp(280.0, DIALOG_MAX_WIDTH);
        assert_eq!(narrow, 328.0);
        assert_eq!(wide, DIALOG_MAX_WIDTH);
        assert_eq!(pairing_dialog_max_height(900.0), 868.0);
        assert_eq!(pairing_dialog_max_height(24.0), 1.0);
        assert_eq!(pairing_dialog_height(380.0, 900.0), 380.0);
        assert_eq!(pairing_dialog_height(120.0, 900.0), 240.0);
        assert_eq!(pairing_dialog_height(1_200.0, 900.0), 868.0);
        assert_eq!(pairing_dialog_height(380.0, 24.0), 1.0);
    }

    #[test]
    fn the_two_relay_rows_never_report_one_anothers_relay() {
        let official = RemoteAccessEntry::OfficialRelay;
        let self_hosted = RemoteAccessEntry::SelfHostedRelay;
        let builtin = vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN;

        assert!(
            entry_owns_relay_snapshot(official, Some(builtin)),
            "the official row owns the built-in origin"
        );
        assert!(
            !entry_owns_relay_snapshot(self_hosted, Some(builtin)),
            "the self-hosted row must not claim the built-in relay"
        );
        assert!(
            !entry_owns_relay_snapshot(official, Some("https://relay.example")),
            "the official row must not claim an operator's relay"
        );
        assert!(
            entry_owns_relay_snapshot(self_hosted, Some("https://relay.example")),
            "the self-hosted row owns an operator's relay"
        );
        assert!(
            !entry_owns_relay_snapshot(official, None),
            "a relay that is off belongs to neither row"
        );
        assert!(
            !entry_owns_relay_snapshot(self_hosted, None),
            "a relay that is off belongs to neither row"
        );
        // Every other entry has its own method, so the relay ownership question
        // does not apply to it.
        for entry in [RemoteAccessEntry::Direct, RemoteAccessEntry::TailscaleServe] {
            assert!(entry_owns_relay_snapshot(entry, Some(builtin)));
            assert!(entry_owns_relay_snapshot(entry, None));
        }
    }

    #[test]
    fn connection_entry_selection_keeps_remote_and_lan_methods_in_one_list() {
        let mut state = PairingViewState::default();
        assert_eq!(state.page, RemoteAccessPage::Setup);
        assert_eq!(
            state.selected_entry,
            RemoteAccessEntry::OfficialRelay,
            "the setup list opens on the entry that needs no configuration"
        );
        assert_eq!(
            state.selected_method,
            RemoteConnectivityMethod::SelfHostedRelay,
            "the official relay runs through the relay method"
        );
        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(
            !nsh_source.contains("Other ways to connect"),
            "all connection methods should appear directly in one unified list without folding"
        );

        state.select_connection_entry(RemoteAccessEntry::Direct);
        assert_eq!(state.selected_method, RemoteConnectivityMethod::Direct);
        assert_eq!(state.selected_entry, RemoteAccessEntry::Direct);
        assert_eq!(state.page, RemoteAccessPage::Setup);

        state.select_connection_entry(RemoteAccessEntry::LocalNetwork);
        assert_eq!(
            state.selected_method,
            RemoteConnectivityMethod::Direct,
            "LAN rows keep the previously selected remote method intact"
        );
        assert_eq!(state.selected_entry, RemoteAccessEntry::LocalNetwork);
        assert_eq!(state.page, RemoteAccessPage::Setup);

        state.select_connection_entry(RemoteAccessEntry::SelfHostedRelay);
        assert_eq!(
            state.selected_method,
            RemoteConnectivityMethod::SelfHostedRelay
        );
        assert_eq!(state.selected_entry, RemoteAccessEntry::SelfHostedRelay);
        assert_eq!(state.page, RemoteAccessPage::Setup);

        state.show_pairing();
        assert_eq!(state.page, RemoteAccessPage::Pairing);
        state.show_setup();
        assert_eq!(state.page, RemoteAccessPage::Setup);
    }

    #[test]
    fn official_relay_traffic_limit_disables_row_and_falls_back_selection() {
        let mut state = PairingViewState::default();
        assert_eq!(state.selected_entry, RemoteAccessEntry::OfficialRelay);
        assert!(state.is_connection_entry_selectable(RemoteAccessEntry::OfficialRelay));

        state.set_official_relay_limit_exceeded(true);
        assert!(!state.is_connection_entry_selectable(RemoteAccessEntry::OfficialRelay));
        assert_eq!(state.selected_entry, RemoteAccessEntry::LocalNetwork);

        // Attempting to re-select the exhausted official relay is ignored.
        state.select_connection_entry(RemoteAccessEntry::OfficialRelay);
        assert_eq!(state.selected_entry, RemoteAccessEntry::LocalNetwork);

        let (pill_label, pill_color) =
            state.connection_entry_status(RemoteAccessEntry::OfficialRelay);
        assert_eq!(pill_label, relay_traffic_limit_exceeded_pill_label());
        assert_eq!(pill_color, ColorName::Red);

        // When another route (such as Tailscale) is online, fallback prefers it.
        let mut state_with_tailscale = PairingViewState::default();
        let mut snapshot = connectivity(None);
        for method in &mut snapshot.methods {
            if method.method == RemoteConnectivityMethod::TailscaleServe {
                method.desired_enabled = true;
                method.state = RemoteMethodState::Online;
                method.candidate_available = true;
            }
            if method.method == RemoteConnectivityMethod::SelfHostedRelay {
                method.desired_enabled = true;
                method.state = RemoteMethodState::Error;
                method.origin = Some(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string());
                method.error_code = Some(
                    vibex_core::RelayErrorCode::TrafficLimitExceeded
                        .as_str()
                        .to_string(),
                );
            }
        }
        state_with_tailscale.apply_connectivity(snapshot);
        assert!(state_with_tailscale.official_relay_limit_exceeded);
        assert_eq!(
            state_with_tailscale.selected_entry,
            RemoteAccessEntry::TailscaleServe
        );
        let (pill_label, pill_color) =
            state_with_tailscale.connection_entry_status(RemoteAccessEntry::OfficialRelay);
        assert_eq!(pill_label, relay_traffic_limit_exceeded_pill_label());
        assert_eq!(pill_color, ColorName::Red);

        // A self-hosted relay that hits its own limit also reports the limit pill
        // while staying selectable so the operator can edit the URL or disable it.
        let mut self_hosted_state = PairingViewState::default();
        let mut self_hosted_snapshot = connectivity(None);
        for method in &mut self_hosted_snapshot.methods {
            if method.method == RemoteConnectivityMethod::SelfHostedRelay {
                method.desired_enabled = true;
                method.state = RemoteMethodState::Error;
                method.origin = Some("https://relay.example.com".to_string());
                method.error_code = Some(
                    vibex_core::RelayErrorCode::TrafficLimitExceeded
                        .as_str()
                        .to_string(),
                );
            }
        }
        self_hosted_state.apply_connectivity(self_hosted_snapshot);
        assert!(!self_hosted_state.official_relay_limit_exceeded);
        assert!(
            self_hosted_state.is_connection_entry_selectable(RemoteAccessEntry::SelfHostedRelay)
        );
        let (self_pill, self_color) =
            self_hosted_state.connection_entry_status(RemoteAccessEntry::SelfHostedRelay);
        assert_eq!(self_pill, relay_traffic_limit_exceeded_pill_label());
        assert_eq!(self_color, ColorName::Red);
    }

    #[test]
    fn realistic_pairing_qr_uses_integer_module_pixels_at_display_size() {
        let offer = RemotePairingOffer {
            summary: RemotePairingOfferSummary {
                format_version: 1,
                protocol_range: RemoteProtocolVersionRange::v2(),
                server_id: "server_0123456789abcdef0123456789abcdef".to_string(),
                server_identity_public_key: "A".repeat(43),
                offer_id: RequestId::parse("request_0123456789abcdef0123456789abcdef").unwrap(),
                expires_at_ms: unix_timestamp_ms() + i64::from(PAIRING_OFFER_TTL_MS),
                direct_candidates: vec![RemotePairingCandidate {
                    transport: RemotePairingTransport::Tailnet,
                    url: "https://desktop-name.tail123456.ts.net:8444".to_string(),
                    relay_room_id: None,
                    relay_pc_peer_id: None,
                    relay_pc_public_key: None,
                }],
                relay_candidate: None,
                permission_level: RemoteDevicePermissionLevel::FullControl,
                granted_permissions: remote_permissions_for_level(
                    RemoteDevicePermissionLevel::FullControl,
                ),
                canceled: false,
                claimed_device_id: None,
            },
            one_time_challenge: format!("pair-{}", "B".repeat(43)),
            pinned_tls_certificate_der: None,
        };
        let launch_fragment = format!(
            "#/pair/{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&offer).unwrap())
        );
        let private =
            compose_private_offer(RemoteConnectivityMethod::TailscaleServe, launch_fragment)
                .unwrap();
        let code =
            QrCode::with_error_correction_level(private.launch_url.as_str().as_bytes(), EcLevel::L)
                .unwrap();
        let image_modules = code.width() + QR_QUIET_ZONE_MODULES * 2;
        let expected_scale = qr_module_scale(image_modules);
        let expected_size = image_modules * expected_scale;

        assert!(private.launch_url.as_str().len() > 900);
        assert!(
            private
                .launch_url
                .as_str()
                .starts_with("vibex://open/tailnet#/pair/")
        );
        assert!(!private.launch_url.as_str().contains("desktop-name"));
        assert!(expected_scale >= QR_MIN_MODULE_SCALE);
        assert!(
            expected_size <= 560,
            "realistic pairing QR grew beyond the desktop dialog: {expected_size}px"
        );
        assert_eq!(private.qr_size_px as usize, expected_size);
        assert_eq!(private.qr_matrix.size_px as usize, expected_size);
        assert_eq!(private.qr_matrix.modules, code.width());
        assert_eq!(private.qr_matrix.quiet_zone, QR_QUIET_ZONE_MODULES);
        assert_eq!(private.qr_matrix.module_scale, expected_scale);
        assert_eq!(private.qr_matrix.dark.len(), code.width() * code.width());
        assert_eq!(private.qr_size_px as usize % expected_scale, 0);

        // Compact runtime offers omit the redundant grantedPermissions list,
        // so desktop renders them with larger crisp modules (>= 3px) for much
        // faster mobile camera acquisition.
        let mut compact_offer = offer;
        compact_offer.summary.granted_permissions.clear();
        let compact_fragment = format!(
            "#/pair/{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&compact_offer).unwrap())
        );
        let compact_private =
            compose_private_offer(RemoteConnectivityMethod::TailscaleServe, compact_fragment)
                .unwrap();
        let compact_code = QrCode::with_error_correction_level(
            compact_private.launch_url.as_str().as_bytes(),
            EcLevel::L,
        )
        .unwrap();
        let compact_modules = compact_code.width() + QR_QUIET_ZONE_MODULES * 2;
        let compact_scale = qr_module_scale(compact_modules);
        assert!(compact_code.width() < code.width());
        assert!(compact_scale >= 3);
        assert_eq!(
            compact_private.qr_size_px as usize,
            compact_modules * compact_scale
        );
    }

    fn device_detail(
        status: RemoteDeviceStatus,
        last_seen_at_ms: Option<i64>,
        revoked_at_ms: Option<i64>,
    ) -> RemoteDeviceDetail {
        RemoteDeviceDetail {
            device_id: DeviceId::parse("device_0123456789abcdef0123456789abcdef").unwrap(),
            display_name: "Pixel 8".to_string(),
            public_key: None,
            grant_revision: 1,
            permission_level: RemoteDevicePermissionLevel::FullControl,
            status,
            paired_at_ms: Some(1),
            last_seen_at_ms,
            revoked_at_ms,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn device_activity_prefers_last_seen_and_revocation_over_a_bare_status() {
        let now = unix_timestamp_ms();
        let active = device_detail(RemoteDeviceStatus::Active, Some(now - 120_000), None);
        assert!(device_activity_label(&active).contains(locale::text(
            "last seen",
            "最后在线",
            "最後上線"
        )));

        let never_connected = device_detail(RemoteDeviceStatus::Active, None, None);
        assert_eq!(
            device_activity_label(&never_connected),
            locale::text("never connected", "尚未连接", "尚未連線")
        );

        let revoked = device_detail(
            RemoteDeviceStatus::Revoked,
            Some(now - 300_000),
            Some(now - 60_000),
        );
        assert!(device_activity_label(&revoked).contains(locale::text(
            "revoked",
            "撤销于",
            "撤銷於"
        )));

        let revoked_without_time = device_detail(RemoteDeviceStatus::Revoked, None, None);
        assert_eq!(
            device_activity_label(&revoked_without_time),
            locale::text("access revoked", "已撤销访问", "已撤銷存取")
        );
    }

    #[test]
    fn device_summary_marks_a_capped_audit_total() {
        let summary = device_management_summary(3, 1, 12, false);
        assert!(summary.contains('3'));
        assert!(summary.contains("12"));
        assert!(!summary.contains('+'));
        assert_eq!(summary.matches('·').count(), 2);

        let capped = device_management_summary(3, 1, DEVICE_AUDIT_COUNT_LIMIT as usize, true);
        assert!(capped.contains("500+"));
    }

    fn device_registry(count: usize) -> PairingViewState {
        PairingViewState {
            devices: (0..count)
                .map(|_| device_detail(RemoteDeviceStatus::Revoked, None, Some(1)))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn device_paging_windows_the_registry_and_clamps_the_page() {
        // A registry that fits one page never grows a pager.
        let single = device_registry(DEVICE_PAGE_SIZE);
        assert_eq!(single.device_page_count(), 1);
        assert_eq!(single.device_page_slice().len(), DEVICE_PAGE_SIZE);

        // A longer one pages in fixed slices, with a short final page.
        let mut state = device_registry(DEVICE_PAGE_SIZE * 2 + 3);
        assert_eq!(state.device_page_count(), 3);
        assert_eq!(state.device_page_slice().len(), DEVICE_PAGE_SIZE);

        state.select_device_page(3);
        assert_eq!(state.device_page, 3);
        assert_eq!(state.device_page_slice().len(), 3);

        // Selecting past the end lands on the last page rather than an empty one.
        state.select_device_page(99);
        assert_eq!(state.device_page, 3);
        assert_eq!(state.device_page_slice().len(), 3);

        // Page zero is not a page.
        state.select_device_page(0);
        assert_eq!(state.device_page, 1);
        assert_eq!(state.device_page_slice().len(), DEVICE_PAGE_SIZE);
    }

    #[test]
    fn device_paging_survives_a_registry_that_shrinks_or_empties() {
        let mut state = device_registry(DEVICE_PAGE_SIZE * 2);
        state.select_device_page(2);
        assert_eq!(state.device_page_slice().len(), DEVICE_PAGE_SIZE);

        // Revoking rows away drops the pager back onto a page that still holds
        // devices instead of stranding it on an empty slice.
        state.devices.truncate(DEVICE_PAGE_SIZE);
        state.select_device_page(state.device_page);
        assert_eq!(state.device_page, 1);
        assert_eq!(state.device_page_slice().len(), DEVICE_PAGE_SIZE);

        let empty = device_registry(0);
        assert_eq!(empty.device_page_count(), 1);
        assert!(empty.device_page_slice().is_empty());
    }

    #[test]
    fn device_pager_uses_nsh_pagination_bar_and_page_slice() {
        let source = include_str!("remote_access_pairing.rs");
        let snapshot_builder = source
            .split_once("    fn build_nsh_snapshot(")
            .and_then(|(_, tail)| tail.split_once("\n    fn project_connection_entry("))
            .map(|(body, _)| body)
            .expect("snapshot builder should remain inspectable");
        assert!(snapshot_builder.contains(".device_page_slice()"));
        assert!(snapshot_builder.contains("device_total_pages: self.state.device_page_count()"));

        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("pagination_bar("));
        assert!(nsh_source.contains("MobilePairingCommand::SelectDevicePage("));
    }

    #[test]
    fn the_pairing_dialog_title_links_to_the_remote_mobile_docs() {
        let source = include_str!("remote_access_pairing.rs");
        let handler = source
            .split_once("    fn handle_nsh_command(")
            .and_then(|(_, tail)| tail.split_once("\n    fn ensure_nsh_host("))
            .map(|(body, _)| body)
            .expect("the NSH command handler should remain inspectable");
        assert!(handler.contains("MobilePairingCommand::OpenDocs"));
        assert!(
            handler.contains("DOCS_REMOTE_MOBILE_URL"),
            "the header's help glyph must open the remote development page"
        );

        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("MobilePairingCommand::OpenDocs"));
    }

    #[test]
    fn opening_pairing_dialog_focuses_body_instead_of_title_docs_button() {
        let source = include_str!("remote_access_pairing.rs");
        let opener = source
            .split_once("pub(crate) fn open_remote_access_pairing(")
            .and_then(|(_, tail)| tail.split_once("\nfn pairing_dialog_max_height("))
            .map(|(body, _)| body)
            .expect("the pairing dialog opener should remain inspectable");
        let open_pos = opener
            .find("window.open_dialog(")
            .expect("the opener should open a dialog");
        let focus_pos = opener
            .find("focus_handle.focus(window, cx);")
            .expect("the opener should focus the pairing body container");
        assert!(
            focus_pos > open_pos,
            "the body focus handle must be focused after window.open_dialog"
        );
        assert!(
            opener.contains(".p_0()") && opener.contains(".border_0()"),
            "the dialog carrier must be borderless and zero-padded for NSH"
        );
        assert!(
            opener.contains(".entrance(gpui_component::dialog::DialogEntrance::FadeSlide)"),
            "the pairing dialog must use smooth FadeSlide open/close motion"
        );
        assert!(
            opener.contains(".bg(gpui::transparent_black())")
                && opener.contains(".border_color(gpui::transparent_black())"),
            "the pairing dialog carrier must stay transparent so rounded corners never bleed a contrasting fringe"
        );

        let renderer = source
            .split_once("impl Render for RemoteAccessPairing {")
            .and_then(|(_, tail)| tail.split_once("\n}\n"))
            .map(|(body, _)| body)
            .expect("pairing renderer should remain inspectable");
        assert!(
            renderer.contains(".track_focus(&self.focus_handle)"),
            "the pairing body root must track the focus handle"
        );
        assert!(
            renderer.contains(".rounded(px(DIALOG_RADIUS))")
                && renderer.contains(".overflow_hidden()"),
            "the pairing body root must clip its NSH surface once at the dialog radius"
        );
        assert!(
            renderer.contains("if !self.closing_dialog"),
            "the pairing body must stay frozen during exit fade instead of remounting NSH mid-close"
        );
    }

    #[test]
    fn pairing_dialog_renders_device_management_beside_pairing() {
        let source = include_str!("remote_access_pairing.rs");
        let handler = source
            .split_once("    fn handle_nsh_command(")
            .and_then(|(_, tail)| tail.split_once("\n    fn ensure_nsh_host("))
            .map(|(body, _)| body)
            .expect("NSH command handler should remain inspectable");
        assert!(handler.contains("MobilePairingCommand::RefreshDevices"));
        assert!(handler.contains("MobilePairingCommand::RevokeDevice("));
        assert!(handler.contains("MobilePairingCommand::DeleteDevice("));
        assert!(handler.contains("MobilePairingCommand::RenameDevice {"));

        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("MobilePairingPage::Devices"));
        assert!(nsh_source.contains("MobilePairingCommand::RefreshDevices"));
        assert!(nsh_source.contains("MobilePairingCommand::RevokeDevice("));
        assert!(nsh_source.contains("MobilePairingCommand::DeleteDevice("));
    }

    #[test]
    fn deleting_a_device_record_covers_revoked_and_active_rows() {
        let source = include_str!("remote_access_pairing.rs");
        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("PairingConfirmModal::DeleteDevice"));
        assert!(nsh_source.contains("MobilePairingCommand::DeleteDevice("));

        let deletion = source
            .split_once("    fn delete_device(")
            .and_then(|(_, tail)| tail.split_once("\n    fn rename_device("))
            .map(|(body, _)| body)
            .expect("device deletion should remain inspectable");
        assert!(
            deletion.contains(".delete_device(MutationRequest::new(RemoteDeleteDeviceRequest {")
        );
        assert!(deletion.contains("this.refresh_devices(cx);"));

        let state = source
            .split_once("    fn device_mutation_pending(")
            .and_then(|(_, tail)| tail.split_once("\n    fn select_connection_entry("))
            .map(|(body, _)| body)
            .expect("device mutation state should remain inspectable");
        assert!(state.contains("revoking_device.is_some()"));
        assert!(state.contains("deleting_device.is_some()"));
        assert!(state.contains("restoring_device.is_some()"));
    }

    #[test]
    fn revoked_devices_offer_restore_and_presence_follows_the_device_page() {
        let source = include_str!("remote_access_pairing.rs");

        let snapshot_builder = source
            .split_once("    fn build_nsh_snapshot(")
            .and_then(|(_, tail)| tail.split_once("\n    fn project_connection_entry("))
            .map(|(body, _)| body)
            .expect("snapshot builder should remain inspectable");
        assert!(snapshot_builder.contains("connected_devices.contains("));
        assert!(snapshot_builder.contains("device_activity_label(device)"));

        let nsh_source = include_str!("../../../crates/vibex-topbar-ui/src/mobile_pairing.rs");
        assert!(nsh_source.contains("PairingConfirmModal::RestoreDevice"));
        assert!(nsh_source.contains("MobilePairingCommand::RestoreDevice("));

        let restoration = source
            .split_once("    fn restore_device(")
            .and_then(|(_, tail)| tail.split_once("\n    fn delete_device("))
            .map(|(body, _)| body)
            .expect("device restore should remain inspectable");
        assert!(
            restoration
                .contains(".restore_device(MutationRequest::new(RemoteRestoreDeviceRequest {")
        );
        assert!(restoration.contains("this.refresh_devices(cx);"));

        let dispatcher = source
            .split_once("    fn dispatch_action(")
            .and_then(|(_, tail)| tail.split_once("\n    fn refresh("))
            .map(|(body, _)| body)
            .expect("action dispatcher should remain inspectable");
        assert!(dispatcher.contains("self.schedule_presence_poll(cx);"));
        assert!(dispatcher.contains("self.stop_presence_poll();"));

        let dismiss = source
            .split_once("    fn dismiss(")
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .expect("dialog dismissal should remain inspectable");
        assert!(dismiss.contains("self.stop_presence_poll();"));
    }

    #[test]
    fn legacy_gpui_kit_pairing_implementation_is_completely_removed() {
        let source = include_str!("remote_access_pairing.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("pairing tests should remain inspectable");

        for forbidden in [
            "fn render_hero_row(",
            "fn render_mode_tabs(",
            "fn render_devices_page(",
            "fn render_device_pager(",
            "fn render_device_row(",
            "fn render_connection_list(",
            "fn render_connection_row(",
            "fn render_connection_detail_panel(",
            "fn render_local_network_panel(",
            "fn render_permission_selector(",
            "fn render_pairing_page(",
            "fn render_offer_sheet(",
            "fn render_lan_window(",
            "fn render_setup_footer(",
            "fn confirm_rename_device(",
            "fn confirm_delete_device(",
            "fn confirm_restore_device(",
            "fn confirm_revoke_device(",
            "fn present_disable_all_confirmation(",
            "fn present_tailscale_confirmation(",
            "fn render_locked_segmented_bar(",
            "fn origin_editor(",
            "fn render_qr(",
            "InputState",
            "Pagination::new",
            "Switch::new",
            "RenderImage",
        ] {
            assert!(
                !production.contains(forbidden),
                "legacy GPUI-kit pairing symbol still present: {forbidden}"
            );
        }
    }

    #[test]
    fn phone_control_is_only_shown_for_phone_type_paired_devices() {
        let sample_info = |name: &str, vscreen_supported: bool, allowed: bool| PhoneDeviceInfo {
            device_id: "dev-1".to_string(),
            display_name: name.to_string(),
            online: true,
            vscreen_supported,
            enabled_on_phone: false,
            allowed_on_desktop: allowed,
            ready: false,
            privilege: vibex_phone::PhonePrivilegeMode::None,
            control_state: PhoneControlState::Idle,
            active_session_id: None,
            foreground_package: None,
            foreground_app_label: None,
        };

        let phone = sample_info("PJD110", false, true);
        let (kind, present, allowed, pill) =
            paired_device_phone_control("PJD110", false, Some(&phone));
        assert_eq!(kind, PairedDeviceKind::Phone);
        assert!(present);
        assert!(allowed);
        assert!(pill.is_some());

        // Revoked phones must not show phone control.
        let (kind, present, allowed, pill) =
            paired_device_phone_control("PJD110", true, Some(&phone));
        assert_eq!(kind, PairedDeviceKind::Phone);
        assert!(!present);
        assert!(!allowed);
        assert!(pill.is_none());

        // Desktop and TUI connections must not show phone control or vscreen pills
        // even when present in the runtime's client snapshot with a stale allowlist flag.
        let desktop = sample_info("Vibex Desktop", false, true);
        let (kind, present, allowed, pill) =
            paired_device_phone_control("Vibex Desktop", false, Some(&desktop));
        assert_eq!(kind, PairedDeviceKind::Desktop);
        assert!(!present);
        assert!(!allowed);
        assert!(pill.is_none());

        let tui = sample_info("Vibex TUI", false, true);
        let (kind, present, allowed, pill) =
            paired_device_phone_control("Vibex TUI", false, Some(&tui));
        assert_eq!(kind, PairedDeviceKind::Terminal);
        assert!(!present);
        assert!(!allowed);
        assert!(pill.is_none());

        // A renamed Android phone advertising live vscreen support remains a Phone.
        let renamed_phone = sample_info("Vibex Desktop", true, true);
        let (kind, present, allowed, pill) =
            paired_device_phone_control("Vibex Desktop", false, Some(&renamed_phone));
        assert_eq!(kind, PairedDeviceKind::Phone);
        assert!(present);
        assert!(allowed);
        assert!(pill.is_some());
    }
}
