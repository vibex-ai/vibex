//! Settings host for the paired phones list on the Phone control page.
//!
//! Reads active paired phone devices from the local `DesktopRuntime`, projects
//! them with the same classification and status pills as the device pairing
//! dialog (`remote_access_pairing`), and executes per-device phone control
//! allowlist updates off the UI thread. A desktop attached to a remote runtime
//! reports the paired phones card as unavailable while keeping local live
//! preview preferences editable.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Task};
use vibex_core::{RemoteDeviceDetail, RemoteDeviceStatus};
use vibex_desktop_runtime::DesktopRuntime;
use vibex_phone::PhoneDeviceInfo;
use vibex_settings_ui::bridge::{
    PairedPhoneDeviceRow, PhoneDeviceTone, PhoneDevicesSnapshot, PhoneDevicesStatus,
    SettingsSection,
};
use vibex_topbar_ui::PairingTone;

use super::FoundationSettings;
use crate::locale;
use crate::remote_access_pairing::{
    connected_device_keys, device_activity_label, paired_device_phone_control, permission_label,
    phone_device_map,
};

const PHONE_DEVICES_POLL_INTERVAL: Duration = Duration::from_secs(3);

/// Retained state and async task slots for paired phones in Settings › Phone control.
#[derive(Default)]
pub(super) struct PhoneDevicesHost {
    /// `None` until the first read finishes; `Some(false)` when attached to a
    /// remote runtime (or no local runtime is available).
    available: Option<bool>,
    devices: Vec<RemoteDeviceDetail>,
    connected_devices: BTreeSet<String>,
    phone_devices: BTreeMap<String, PhoneDeviceInfo>,
    error: Option<String>,
    read_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,
    /// In-flight phone control allowlist toggles, keyed by `device_id`.
    toggle_tasks: HashMap<String, Task<()>>,
}

impl PhoneDevicesHost {
    pub(super) fn stop_polling(&mut self) {
        self.poll_task = None;
    }

    pub(super) fn snapshot(&self) -> PhoneDevicesSnapshot {
        let mut busy_ids: Vec<String> = self.toggle_tasks.keys().cloned().collect();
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

/// Projects paired devices into phone-only rows using the same classification
/// rules as the mobile pairing dialog, placing online phones first while
/// preserving recency order within each group.
pub(super) fn project_paired_phone_rows(
    devices: &[RemoteDeviceDetail],
    connected_devices: &BTreeSet<String>,
    phone_devices: &BTreeMap<String, PhoneDeviceInfo>,
) -> Vec<PairedPhoneDeviceRow> {
    let mut seen_ids = BTreeSet::new();
    let mut rows = Vec::new();

    for device in devices {
        let device_id = device.device_id.as_str().to_string();
        seen_ids.insert(device_id.clone());
        let revoked = device.status == RemoteDeviceStatus::Revoked;
        let phone_info = phone_devices.get(&device_id);
        let (_, phone_control_present, phone_control_allowed, vscreen_pill) =
            paired_device_phone_control(&device.display_name, revoked, phone_info);
        if !phone_control_present {
            continue;
        }
        let online =
            connected_devices.contains(&device_id) || phone_info.is_some_and(|info| info.online);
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
            phone_control_allowed,
            vscreen_pill: vscreen_pill
                .map(|(label, tone)| (label, pairing_tone_to_phone_tone(tone))),
        });
    }

    // Surface any live phone connected over the gateway that is not yet in the
    // stored device list, still filtering out Desktop/TUI clients.
    for (device_id, info) in phone_devices {
        if seen_ids.contains(device_id) {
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
            phone_control_allowed,
            vscreen_pill: vscreen_pill
                .map(|(label, tone)| (label, pairing_tone_to_phone_tone(tone))),
        });
    }

    rows.sort_by_key(|row| !row.online);
    rows
}

impl FoundationSettings {
    /// Returns the local runtime authority, or `None` after marking the paired
    /// phones card unavailable when attached to a remote runtime.
    fn phone_local_runtime(&mut self, cx: &mut Context<Self>) -> Option<Arc<DesktopRuntime>> {
        let runtime = self
            .workbench
            .read_with(cx, |workbench, _| workbench.local_authority())
            .ok()
            .flatten();
        if runtime.is_none() {
            self.phone_devices.available = Some(false);
            self.phone_devices.stop_polling();
            self.phone_devices.toggle_tasks.clear();
            self.phone_devices.error = None;
            cx.notify();
        }
        runtime
    }

    pub(super) fn refresh_phone_devices(&mut self, cx: &mut Context<Self>) {
        if self.phone_devices.read_task.is_some() {
            return;
        }
        let Some(runtime) = self.phone_local_runtime(cx) else {
            return;
        };
        let remote = runtime.remote();
        let phone = runtime.phone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                let devices = remote.list_devices();
                let connected = connected_device_keys(remote.connected_device_ids());
                let phone_devices = phone_device_map(phone.device_summaries());
                (devices, connected, phone_devices)
            })
            .await
        });
        self.phone_devices.read_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let host = &mut this.phone_devices;
                host.read_task = None;
                host.available = Some(true);
                match outcome {
                    Ok(Ok((Ok(devices), connected, phone_devices))) => {
                        host.devices = devices;
                        host.connected_devices = connected;
                        host.phone_devices = phone_devices;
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
        let Some(runtime) = self.phone_local_runtime(cx) else {
            return;
        };
        let remote = runtime.remote();
        let phone = runtime.phone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(PHONE_DEVICES_POLL_INTERVAL).await;
            tokio::task::spawn_blocking(move || {
                let devices = remote.list_devices().ok();
                let connected = connected_device_keys(remote.connected_device_ids());
                let phone_devices = phone_device_map(phone.device_summaries());
                (devices, connected, phone_devices)
            })
            .await
        });
        self.phone_devices.poll_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.phone_devices.poll_task = None;
                if this.active_section != SettingsSection::Phone || this.closing_dialog {
                    return;
                }
                if let Ok(Ok((devices, connected, phone_devices))) = outcome {
                    let host = &mut this.phone_devices;
                    let mut changed =
                        connected != host.connected_devices || phone_devices != host.phone_devices;
                    if let Some(next_devices) = devices
                        && next_devices != host.devices
                    {
                        host.devices = next_devices;
                        changed = true;
                    }
                    if changed {
                        host.connected_devices = connected;
                        host.phone_devices = phone_devices;
                        cx.notify();
                    }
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
        let Some(runtime) = self.phone_local_runtime(cx) else {
            return;
        };
        if self.phone_devices.toggle_tasks.contains_key(&device_id) {
            return;
        }
        let phone = runtime.phone();
        let remote = runtime.remote();
        self.phone_devices.error = None;
        let key = device_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                phone.set_device_allowed(&device_id, allowed)?;
                let phone_devices = phone_device_map(phone.device_summaries());
                let connected = connected_device_keys(remote.connected_device_ids());
                Ok::<_, vibex_core::VibexError>((phone_devices, connected))
            })
            .await
        });
        let task = cx.spawn({
            let key = key.clone();
            async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.phone_devices.toggle_tasks.remove(&key);
                    match outcome {
                        Ok(Ok(Ok((phone_devices, connected)))) => {
                            this.phone_devices.phone_devices = phone_devices;
                            this.phone_devices.connected_devices = connected;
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
        self.phone_devices.toggle_tasks.insert(key, task);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use vibex_core::{DeviceId, RemoteDevicePermissionLevel};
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
    fn projects_only_active_phones_and_orders_online_first() {
        let devices = vec![
            device_detail(
                "dev-offline-phone",
                "PJD110",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(5_000),
            ),
            device_detail(
                "dev-desktop",
                "Vibex Desktop",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(6_000),
            ),
            device_detail(
                "dev-tui",
                "Vibex TUI",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(6_500),
            ),
            device_detail(
                "dev-revoked-phone",
                "Pixel 9",
                RemoteDeviceStatus::Revoked,
                RemoteDevicePermissionLevel::FullControl,
                Some(7_000),
            ),
            device_detail(
                "dev-compute-worker",
                "build-box",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::FullControl,
                Some(7_500),
            ),
            device_detail(
                "dev-online-phone",
                "Vibex Desktop",
                RemoteDeviceStatus::Active,
                RemoteDevicePermissionLevel::ApproveOnly,
                Some(8_000),
            ),
        ];

        let mut connected = BTreeSet::new();
        connected.insert("dev-online-phone".to_string());

        let mut phones = BTreeMap::new();
        phones.insert(
            "dev-offline-phone".to_string(),
            phone_info(
                "dev-offline-phone",
                "PJD110",
                false,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        phones.insert(
            "dev-desktop".to_string(),
            phone_info(
                "dev-desktop",
                "Vibex Desktop",
                true,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        phones.insert(
            "dev-tui".to_string(),
            phone_info(
                "dev-tui",
                "Vibex TUI",
                false,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        phones.insert(
            "dev-revoked-phone".to_string(),
            phone_info(
                "dev-revoked-phone",
                "Pixel 9",
                false,
                false,
                true,
                false,
                PhoneControlState::Idle,
            ),
        );
        // Renamed Android phone advertising vscreen support remains classified as Phone.
        phones.insert(
            "dev-online-phone".to_string(),
            phone_info(
                "dev-online-phone",
                "Vibex Desktop",
                true,
                true,
                true,
                true,
                PhoneControlState::Idle,
            ),
        );
        // Note: dev-compute-worker is intentionally absent from phone_devices.

        let rows = project_paired_phone_rows(&devices, &connected, &phones);
        assert_eq!(rows.len(), 2);

        // Online phone sorts ahead of offline phone.
        assert_eq!(rows[0].device_id, "dev-online-phone");
        assert!(rows[0].online);
        assert!(rows[0].phone_control_allowed);
        assert_eq!(
            rows[0].vscreen_pill.as_ref().map(|(_, tone)| *tone),
            Some(PhoneDeviceTone::Success)
        );

        assert_eq!(rows[1].device_id, "dev-offline-phone");
        assert!(!rows[1].online);
        assert!(rows[1].phone_control_allowed);
        assert!(rows[1].vscreen_pill.is_none());
    }

    #[test]
    fn maps_control_state_tones_and_host_lifecycle_states() {
        let mut host = PhoneDevicesHost::default();
        assert_eq!(host.snapshot().status, PhoneDevicesStatus::Loading);

        host.available = Some(false);
        assert_eq!(host.snapshot().status, PhoneDevicesStatus::Unavailable);

        host.available = Some(true);
        host.devices = vec![device_detail(
            "dev-ai",
            "PJD110",
            RemoteDeviceStatus::Active,
            RemoteDevicePermissionLevel::FullControl,
            Some(9_000),
        )];
        host.connected_devices.insert("dev-ai".to_string());
        host.phone_devices.insert(
            "dev-ai".to_string(),
            phone_info(
                "dev-ai",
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
        assert_eq!(
            snap.devices[0].vscreen_pill.as_ref().map(|(_, tone)| *tone),
            Some(PhoneDeviceTone::Info)
        );
    }
}
