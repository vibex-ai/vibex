//! Settings host for the paired phones list on the Phone control page.
//!
//! Reads paired phone devices (active and revoked, excluding Desktop, TUI, and
//! compute workers) from the local `DesktopRuntime`, projects them with the
//! same classification and status pills as the device pairing dialog
//! (`remote_access_pairing`), and executes per-device phone control toggles as
//! well as rename, revoke, restore, and delete mutations off the UI thread. A
//! desktop attached to a remote runtime reports the paired phones card as
//! unavailable while keeping local live preview preferences editable.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use gpui::{Context, Task};
use vibex_backend::{BackendFacade, BackendOperation, BackendResult, MutationRequest};
use vibex_core::{
    DeviceId, RemoteDeleteDeviceRequest, RemoteDeviceDetail, RemoteDeviceStatus,
    RemoteRenameDeviceRequest, RemoteRestoreDeviceRequest, RemoteRevokeDeviceRequest,
};
use vibex_phone::PhoneDeviceInfo;
use vibex_settings_ui::bridge::{
    PairedPhoneDeviceRow, PhoneDeviceTone, PhoneDevicesSnapshot, PhoneDevicesStatus,
    SettingsSection,
};
use vibex_topbar_ui::{PairedDeviceKind, PairingTone};

use super::{FoundationSettings, SettingsOperationNotice};
use crate::locale;
use crate::remote_access_pairing::{
    connected_device_keys, device_activity_label, paired_device_phone_control, permission_label,
    phone_device_map,
};

const PHONE_DEVICES_POLL_INTERVAL: Duration = Duration::from_secs(3);

struct PhoneDevicesReadPayload {
    devices: Vec<RemoteDeviceDetail>,
    connected_devices: BTreeSet<String>,
    phone_devices: BTreeMap<String, PhoneDeviceInfo>,
    compute_worker_ids: BTreeSet<String>,
}

async fn read_phone_devices_payload(
    backend: &BackendFacade,
) -> BackendResult<PhoneDevicesReadPayload> {
    let (devices, connected) = backend.device().list_devices_with_presence().await?;
    let connected_devices = connected_device_keys(connected);
    let phone_devices = phone_device_map(
        backend
            .phone()
            .list_phone_devices()
            .await
            .unwrap_or_default(),
    );
    let compute_worker_ids = backend
        .management()
        .list_compute_workers(false)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|worker| worker.device_id)
        .collect();
    Ok(PhoneDevicesReadPayload {
        devices,
        connected_devices,
        phone_devices,
        compute_worker_ids,
    })
}

/// Retained state and async task slots for paired phones in Settings › Phone control.
#[derive(Default)]
pub(super) struct PhoneDevicesHost {
    /// `None` until the first read finishes; `Some(false)` when attached to a
    /// remote runtime (or no local runtime is available).
    available: Option<bool>,
    devices: Vec<RemoteDeviceDetail>,
    connected_devices: BTreeSet<String>,
    phone_devices: BTreeMap<String, PhoneDeviceInfo>,
    compute_worker_ids: BTreeSet<String>,
    error: Option<String>,
    read_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,
    /// In-flight allowlist toggle or management mutation, keyed by `device_id`.
    device_tasks: HashMap<String, Task<()>>,
}

impl PhoneDevicesHost {
    pub(super) fn stop_polling(&mut self) {
        self.poll_task = None;
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    fn apply_payload(&mut self, payload: PhoneDevicesReadPayload) -> bool {
        let changed = self.devices != payload.devices
            || self.connected_devices != payload.connected_devices
            || self.phone_devices != payload.phone_devices
            || self.compute_worker_ids != payload.compute_worker_ids;
        if changed {
            self.devices = payload.devices;
            self.connected_devices = payload.connected_devices;
            self.phone_devices = payload.phone_devices;
            self.compute_worker_ids = payload.compute_worker_ids;
        }
        changed
    }

    pub(super) fn snapshot(&self) -> PhoneDevicesSnapshot {
        let mut busy_ids: Vec<String> = self.device_tasks.keys().cloned().collect();
        busy_ids.sort();
        PhoneDevicesSnapshot {
            status: match self.available {
                None => PhoneDevicesStatus::Loading,
                Some(true) => PhoneDevicesStatus::Ready,
                Some(false) => PhoneDevicesStatus::Unavailable,
            },
            devices: project_paired_phone_rows(
                &self.devices,
                &self.connected_devices,
                &self.phone_devices,
                &self.compute_worker_ids,
            ),
            busy_ids,
            error: self.error.clone(),
        }
    }
}

fn pairing_tone_to_phone_tone(tone: PairingTone) -> PhoneDeviceTone {
    match tone {
        PairingTone::Muted => PhoneDeviceTone::Muted,
        PairingTone::Primary => PhoneDeviceTone::Info,
        PairingTone::Success => PhoneDeviceTone::Success,
        PairingTone::Warning => PhoneDeviceTone::Warning,
        PairingTone::Danger => PhoneDeviceTone::Danger,
    }
}

/// Projects paired devices into phone-only rows (active and revoked) using the
/// same classification rules as the mobile pairing dialog, excluding compute
/// workers and Desktop/TUI clients. Online active phones come first, followed
/// by offline active phones, then revoked phones, preserving recency order
/// within each group.
pub(super) fn project_paired_phone_rows(
    devices: &[RemoteDeviceDetail],
    connected_devices: &BTreeSet<String>,
    phone_devices: &BTreeMap<String, PhoneDeviceInfo>,
    compute_worker_ids: &BTreeSet<String>,
) -> Vec<PairedPhoneDeviceRow> {
    let mut seen_ids = BTreeSet::new();
    let mut rows = Vec::new();

    for device in devices {
        let device_id = device.device_id.as_str().to_string();
        seen_ids.insert(device_id.clone());
        if compute_worker_ids.contains(&device_id) {
            continue;
        }
        let revoked = device.status == RemoteDeviceStatus::Revoked;
        let phone_info = phone_devices.get(&device_id);
        let (device_kind, phone_control_present, phone_control_allowed, vscreen_pill) =
            paired_device_phone_control(&device.display_name, revoked, phone_info);
        let include = phone_control_present || (revoked && device_kind == PairedDeviceKind::Phone);
        if !include {
            continue;
        }
        let online = !revoked
            && (connected_devices.contains(&device_id)
                || phone_info.is_some_and(|info| info.online));
        let activity_label = if online {
            locale::text("Connected now", "当前在线", "目前上線").to_string()
        } else {
            device_activity_label(device)
        };
        rows.push(PairedPhoneDeviceRow {
            device_id,
            name: device.display_name.clone(),
            permission_label: permission_label(device.permission_level).to_string(),
            activity_label,
            online,
            revoked,
            phone_control_present,
            phone_control_allowed,
            vscreen_pill: vscreen_pill
                .map(|(label, tone)| (label, pairing_tone_to_phone_tone(tone))),
        });
    }

    // Surface any live phone connected over the gateway that is not yet in the
    // stored device list, still filtering out compute workers and Desktop/TUI clients.
    for (device_id, info) in phone_devices {
        if seen_ids.contains(device_id) || compute_worker_ids.contains(device_id) {
            continue;
        }
        let (_, phone_control_present, phone_control_allowed, vscreen_pill) =
            paired_device_phone_control(&info.display_name, false, Some(info));
        if !phone_control_present {
            continue;
        }
        let online = info.online || connected_devices.contains(device_id);
        let activity_label = if online {
            locale::text("Connected now", "当前在线", "目前上線").to_string()
        } else {
            String::new()
        };
        rows.push(PairedPhoneDeviceRow {
            device_id: device_id.clone(),
            name: info.display_name.clone(),
            permission_label: String::new(),
            activity_label,
            online,
            revoked: false,
            phone_control_present,
            phone_control_allowed,
            vscreen_pill: vscreen_pill
                .map(|(label, tone)| (label, pairing_tone_to_phone_tone(tone))),
        });
    }

    rows.sort_by_key(|row| (row.revoked, !row.online));
    rows
}

impl FoundationSettings {
    /// Returns the active backend facade when phone-control reading is supported
    /// on the active authority (local or remote), or marks the card unavailable.
    fn phone_backend(&mut self, cx: &mut Context<Self>) -> Option<BackendFacade> {
        let backend = self
            .workbench
            .read_with(cx, |workbench, _| workbench.backend_facade())
            .ok()
            .flatten()
            .filter(|facade| {
                facade
                    .capabilities()
                    .phone
                    .supports(BackendOperation::PhoneRead)
                    && facade
                        .capabilities()
                        .device
                        .supports(BackendOperation::DeviceList)
            });
        if backend.is_none() {
            self.phone_devices.available = Some(false);
            self.phone_devices.stop_polling();
            self.phone_devices.device_tasks.clear();
            self.phone_devices.error = None;
            cx.notify();
        }
        backend
    }

    pub(super) fn refresh_phone_devices(&mut self, cx: &mut Context<Self>) {
        if self.phone_devices.read_task.is_some() {
            return;
        }
        let Some(backend) = self.phone_backend(cx) else {
            return;
        };
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { read_phone_devices_payload(&backend).await },
            );
        self.phone_devices.read_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let host = &mut this.phone_devices;
                host.read_task = None;
                host.available = Some(true);
                match outcome {
                    Ok(Ok(payload)) => {
                        host.apply_payload(payload);
                        host.error = None;
                    }
                    _ => {
                        host.error = Some(
                            locale::text(
                                "Paired phones could not be read.",
                                "无法读取已配对手机列表。",
                                "無法讀取已配對手機清單。",
                            )
                            .to_string(),
                        );
                    }
                }
                this.schedule_phone_devices_poll(cx);
                cx.notify();
            });
        }));
    }

    fn schedule_phone_devices_poll(&mut self, cx: &mut Context<Self>) {
        if self.active_section != SettingsSection::Phone
            || self.closing_dialog
            || self.phone_devices.poll_task.is_some()
            || self.phone_devices.available != Some(true)
        {
            return;
        }
        let Some(backend) = self.phone_backend(cx) else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(PHONE_DEVICES_POLL_INTERVAL).await;
            read_phone_devices_payload(&backend).await
        });
        self.phone_devices.poll_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.phone_devices.poll_task = None;
                if this.active_section != SettingsSection::Phone || this.closing_dialog {
                    return;
                }
                if let Ok(Ok(payload)) = outcome
                    && this.phone_devices.apply_payload(payload)
                {
                    cx.notify();
                }
                this.schedule_phone_devices_poll(cx);
            });
        }));
    }

    pub(super) fn set_phone_device_allowed(
        &mut self,
        device_id: String,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.phone_backend(cx) else {
            return;
        };
        if self.phone_devices.device_tasks.contains_key(&device_id) {
            return;
        }
        self.phone_devices.error = None;
        let key = device_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .phone()
                .set_phone_device_allowed(MutationRequest::new((device_id, allowed)))
                .await?;
            read_phone_devices_payload(&backend).await
        });
        let task = cx.spawn({
            let key = key.clone();
            async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.phone_devices.device_tasks.remove(&key);
                    match outcome {
                        Ok(Ok(payload)) => {
                            this.phone_devices.apply_payload(payload);
                            this.phone_devices.error = None;
                        }
                        _ => {
                            this.phone_devices.error = Some(
                                locale::text(
                                    "Phone control access could not be updated.",
                                    "无法更新手机控制开关。",
                                    "無法更新手機控制開關。",
                                )
                                .to_string(),
                            );
                        }
                    }
                    cx.notify();
                });
            }
        });
        self.phone_devices.device_tasks.insert(key, task);
        cx.notify();
    }

    fn run_phone_device_mutation<F, Fut>(
        &mut self,
        device_id: String,
        success_notice: &'static str,
        error_notice: &'static str,
        operation: F,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(BackendFacade, DeviceId) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = BackendResult<()>> + Send + 'static,
    {
        let Some(backend) = self.phone_backend(cx) else {
            return;
        };
        if self.phone_devices.device_tasks.contains_key(&device_id) {
            return;
        }
        let Ok(parsed_id) = DeviceId::parse(device_id.clone()) else {
            self.phone_devices.error = Some(error_notice.to_string());
            self.notify_settings_operation(SettingsOperationNotice::error(error_notice), cx);
            cx.notify();
            return;
        };
        self.phone_devices.error = None;
        let key = device_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            operation(backend.clone(), parsed_id).await?;
            read_phone_devices_payload(&backend).await
        });
        let task = cx.spawn({
            let key = key.clone();
            async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.phone_devices.device_tasks.remove(&key);
                    match outcome {
                        Ok(Ok(payload)) => {
                            this.phone_devices.apply_payload(payload);
                            this.phone_devices.error = None;
                            this.notify_settings_operation(
                                SettingsOperationNotice::success(success_notice),
                                cx,
                            );
                        }
                        _ => {
                            this.phone_devices.error = Some(error_notice.to_string());
                            this.notify_settings_operation(
                                SettingsOperationNotice::error(error_notice),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        });
        self.phone_devices.device_tasks.insert(key, task);
        cx.notify();
    }

    pub(super) fn rename_phone_device(
        &mut self,
        device_id: String,
        display_name: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = display_name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let ok = locale::text("Device renamed", "已重命名设备", "已重新命名裝置");
        let err = locale::text(
            "The device could not be renamed",
            "重命名设备失败",
            "重新命名裝置失敗",
        );
        self.run_phone_device_mutation(
            device_id,
            ok,
            err,
            move |backend, device_id| async move {
                backend
                    .device()
                    .rename_device(MutationRequest::new(RemoteRenameDeviceRequest {
                        device_id,
                        display_name: trimmed,
                    }))
                    .await
                    .map(|_| ())
            },
            cx,
        );
    }

    pub(super) fn revoke_phone_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let ok = locale::text(
            "Device access revoked",
            "已撤销设备访问权限",
            "已撤銷裝置存取權限",
        );
        let err = locale::text(
            "The device could not be revoked",
            "撤销设备失败",
            "撤銷裝置失敗",
        );
        self.run_phone_device_mutation(
            device_id,
            ok,
            err,
            move |backend, device_id| async move {
                backend
                    .device()
                    .revoke_device(MutationRequest::new(RemoteRevokeDeviceRequest {
                        device_id,
                        reason: Some("revoked from phone control settings".to_string()),
                    }))
                    .await
                    .map(|_| ())
            },
            cx,
        );
    }

    pub(super) fn restore_phone_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let ok = locale::text(
            "Device access restored",
            "已恢复设备访问权限",
            "已恢復裝置存取權限",
        );
        let err = locale::text(
            "The device access could not be restored",
            "恢复设备访问权限失败",
            "恢復裝置存取權限失敗",
        );
        self.run_phone_device_mutation(
            device_id,
            ok,
            err,
            move |backend, device_id| async move {
                backend
                    .device()
                    .restore_device(MutationRequest::new(RemoteRestoreDeviceRequest {
                        device_id,
                        reason: Some("restored from phone control settings".to_string()),
                    }))
                    .await
                    .map(|_| ())
            },
            cx,
        );
    }

    pub(super) fn delete_phone_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let ok = locale::text("Device record deleted", "已删除设备记录", "已刪除裝置記錄");
        let err = locale::text(
            "The device record could not be deleted",
            "删除设备记录失败",
            "刪除裝置記錄失敗",
        );
        self.run_phone_device_mutation(
            device_id,
            ok,
            err,
            move |backend, device_id| async move {
                backend
                    .device()
                    .delete_device(MutationRequest::new(RemoteDeleteDeviceRequest {
                        device_id,
                        reason: Some("deleted from phone control settings".to_string()),
                    }))
                    .await
                    .map(|_| ())
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use vibex_core::RemoteDevicePermissionLevel;
    use vibex_phone::{PhoneControlState, PhonePrivilegeMode};

    use super::*;

    fn device_detail(
        id: &str,
        name: &str,
        status: RemoteDeviceStatus,
        permission: RemoteDevicePermissionLevel,
        last_seen_at_ms: Option<i64>,
    ) -> RemoteDeviceDetail {
        RemoteDeviceDetail {
            device_id: DeviceId::parse(id).expect("valid device id"),
            display_name: name.to_string(),
            public_key: None,
            grant_revision: 1,
            permission_level: permission,
            status,
            paired_at_ms: Some(1_000),
            last_seen_at_ms,
            revoked_at_ms: (status == RemoteDeviceStatus::Revoked).then_some(2_000),
            created_at_ms: 1_000,
            updated_at_ms: last_seen_at_ms.unwrap_or(1_000),
        }
    }

    fn phone_info(
        id: &str,
        name: &str,
        online: bool,
        vscreen_supported: bool,
        allowed: bool,
        ready: bool,
        control_state: PhoneControlState,
    ) -> PhoneDeviceInfo {
        PhoneDeviceInfo {
            device_id: id.to_string(),
            display_name: name.to_string(),
            online,
            vscreen_supported,
            enabled_on_phone: vscreen_supported,
            allowed_on_desktop: allowed,
            ready,
            privilege: PhonePrivilegeMode::None,
            control_state,
            active_session_id: None,
            foreground_package: None,
            foreground_app_label: None,
        }
    }

    #[test]
    fn projects_active_and_revoked_phones_excluding_workers_and_other_clients() {
        let devices = vec![
            device_detail(
                "device_revoked_phone",
                "Pixel 9",
                RemoteDeviceStatus::Revoked,
                RemoteDevicePermissionLevel::FullControl,
                Some(9_000),
            ),
            device_detail(
                "device_revoked_desktop",
                "Vibex Desktop",
                RemoteDeviceStatus::Revoked,
                RemoteDevicePermissionLevel::FullControl,
                Some(8_500),
            ),
            device_detail(
                "device_revoked_worker",
                "worker-old",
                RemoteDeviceStatus::Revoked,
                RemoteDevicePermissionLevel::FullControl,
                Some(8_200),
            ),
            device_detail(
                "device_offline_phone",
                "PJD110",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(5_000),
            ),
            device_detail(
                "device_desktop",
                "Vibex Desktop",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(6_000),
            ),
            device_detail(
                "device_tui",
                "Vibex TUI",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(6_500),
            ),
            device_detail(
                "device_compute_worker",
                "build-box",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(7_500),
            ),
            device_detail(
                "device_online_phone",
                "Vibex Desktop",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::ApproveOnly,
                Some(8_000),
            ),
        ];

        let mut connected = BTreeSet::new();
        connected.insert("device_online_phone".to_string());

        let mut worker_ids = BTreeSet::new();
        worker_ids.insert("device_compute_worker".to_string());
        worker_ids.insert("device_revoked_worker".to_string());

        let mut phones = BTreeMap::new();
        phones.insert(
            "device_offline_phone".to_string(),
            phone_info(
                "device_offline_phone",
                "PJD110",
                false,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        phones.insert(
            "device_desktop".to_string(),
            phone_info(
                "device_desktop",
                "Vibex Desktop",
                true,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        phones.insert(
            "device_tui".to_string(),
            phone_info(
                "device_tui",
                "Vibex TUI",
                false,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        // Renamed Android phone advertising vscreen support remains classified as Phone.
        phones.insert(
            "device_online_phone".to_string(),
            phone_info(
                "device_online_phone",
                "Vibex Desktop",
                true,
                true,
                true,
                true,
                PhoneControlState::Idle,
            ),
        );

        let rows = project_paired_phone_rows(&devices, &connected, &phones, &worker_ids);
        assert_eq!(rows.len(), 3);

        // 1. Online active phone first.
        assert_eq!(rows[0].device_id, "device_online_phone");
        assert!(rows[0].online);
        assert!(!rows[0].revoked);
        assert!(rows[0].phone_control_present);
        assert!(rows[0].phone_control_allowed);
        assert_eq!(
            rows[0].vscreen_pill.as_ref().map(|(_, tone)| *tone),
            Some(PhoneDeviceTone::Success)
        );

        // 2. Offline active phone second.
        assert_eq!(rows[1].device_id, "device_offline_phone");
        assert!(!rows[1].online);
        assert!(!rows[1].revoked);
        assert!(rows[1].phone_control_present);
        assert!(rows[1].phone_control_allowed);
        assert!(rows[1].vscreen_pill.is_none());

        // 3. Revoked phone last (so user can restore, rename, or delete it), with phone control hidden.
        assert_eq!(rows[2].device_id, "device_revoked_phone");
        assert!(!rows[2].online);
        assert!(rows[2].revoked);
        assert!(!rows[2].phone_control_present);
        assert!(!rows[2].phone_control_allowed);
        assert!(rows[2].vscreen_pill.is_none());
    }

    #[test]
    fn maps_control_state_tones_and_host_lifecycle_states() {
        let mut host = PhoneDevicesHost::default();
        assert_eq!(host.snapshot().status, PhoneDevicesStatus::Loading);

        host.available = Some(false);
        assert_eq!(host.snapshot().status, PhoneDevicesStatus::Unavailable);

        host.available = Some(true);
        host.devices = vec![device_detail(
            "device_ai",
            "PJD110",
            RemoteDeviceStatus::Active,
            RemoteDevicePermissionLevel::FullControl,
            Some(9_000),
        )];
        host.connected_devices.insert("device_ai".to_string());
        host.phone_devices.insert(
            "device_ai".to_string(),
            phone_info(
                "device_ai",
                "PJD110",
                true,
                true,
                true,
                true,
                PhoneControlState::AiActive,
            ),
        );
        let snap = host.snapshot();
        assert_eq!(snap.status, PhoneDevicesStatus::Ready);
        assert_eq!(snap.devices.len(), 1);
        assert!(snap.devices[0].phone_control_present);
        assert_eq!(
            snap.devices[0].vscreen_pill.as_ref().map(|(_, tone)| *tone),
            Some(PhoneDeviceTone::Info)
        );
    }
}
