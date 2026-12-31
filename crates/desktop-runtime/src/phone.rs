//! Runtime composition for Android virtual-screen phone control.
//!
//! Bridges `vibex-phone` (`PhoneMcpHandler`, `PhonePolicy`, `PhoneMcpEndpoint`)
//! with `RemoteGateway` reverse device RPCs (`device.phone.*`), per-device
//! Desktop authorization persisted under the runtime home, and `PermissionRepository`
//! approval cards for first-time app launches.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Mutex;
use vibex_core::{
    DeviceId, PermissionActionDetail, PermissionRequest, PermissionRequestStatus,
    PermissionResolution, PermissionResponseKind, PermissionRiskCategory,
    REMOTE_CAPABILITY_ANDROID_VSCREEN_V1, RemoteDeviceRpcRequestV2, RequestId, VibexError,
    VibexResult, VibexSessionId, unix_timestamp_ms,
};
use vibex_db::{PermissionRepository, RemoteDeviceRepository};
use vibex_phone::{
    PhoneActRequest, PhoneActResult, PhoneActionKind, PhoneActiveLeaseSnapshot, PhoneAppEntry,
    PhoneApprovalRequest, PhoneControlState, PhoneDeviceInfo, PhoneDriver, PhoneError,
    PhoneHandoffDirection, PhoneHandoffRequest, PhoneHandoffResult, PhoneLaunchAppRequest,
    PhoneLaunchAppResult, PhoneListAppsRequest, PhoneMcpEndpoint, PhoneMcpHandler, PhoneMcpHost,
    PhoneMcpSession, PhoneObserveRequest, PhoneObserveResult, PhoneOcrStatus,
    PhonePermissionDecision, PhonePolicy, PhonePresentToUserRequest, PhonePresentToUserResult,
    PhonePrivilegeMode, PhoneResult, PhoneScreenshotFrame, PhoneSessionEndRequest,
    PhoneSessionEndResult, PhoneStatusSnapshot, PhoneStreamResult, PhoneStreamStartRequest,
    PhoneTakeUserAppRequest, PhoneTakeUserAppResult, PhoneUiNode, codes,
};
use vibex_remote::{InboundDeviceEvent, InboundPhoneFrame, RemoteGateway};

use crate::AgentHandle;

const PHONE_APPROVAL_TTL_MS: i64 = 120_000;
const PHONE_APPROVAL_POLL_MS: u64 = 250;
const PHONE_ALLOWLIST_FILE: &str = "phone-control-devices.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPhoneAllowlist {
    #[serde(default)]
    allowed_device_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct CachedPhoneReadiness {
    enabled_on_phone: bool,
    ready: bool,
    privilege: PhonePrivilegeMode,
    control_state: PhoneControlState,
    foreground_package: Option<String>,
    foreground_app_label: Option<String>,
    epoch: u64,
}

#[derive(Debug, Clone)]
pub struct PhoneStepSummary {
    pub at_ms: i64,
    pub device_id: String,
    pub kind: String,
    pub summary: String,
}

/// `PhoneDriver` backed by `RemoteGateway` reverse device RPCs (`device.phone.*`).
pub struct RemotePhoneDriver {
    gateway: RemoteGateway,
    db_pool: vibex_db::DbConnectionPool,
    allowlist: Arc<StdMutex<HashSet<String>>>,
    readiness: Arc<StdMutex<HashMap<String, CachedPhoneReadiness>>>,
    policy: Arc<PhonePolicy>,
}

impl RemotePhoneDriver {
    async fn rpc(
        &self,
        device_id: &str,
        method: &str,
        params: Value,
        timeout_ms: u32,
        session_id: Option<String>,
    ) -> PhoneResult<(Value, Option<Vec<u8>>)> {
        let parsed_device_id = DeviceId::parse(device_id)
            .map_err(|_| PhoneError::new(codes::DEVICE_NOT_FOUND, "invalid device_id"))?;
        let parsed_session_id = session_id
            .as_deref()
            .and_then(|id| VibexSessionId::parse(id).ok());
        let request = RemoteDeviceRpcRequestV2 {
            request_id: RequestId::new(),
            method: method.to_string(),
            params: Some(params),
            timeout_ms,
            session_id: parsed_session_id,
            created_at_ms: unix_timestamp_ms(),
        };
        let outcome = self
            .gateway
            .call_device_rpc(&parsed_device_id, request)
            .await
            .map_err(|err| {
                let code = match err.code.as_str() {
                    "remote_device_offline" | "remote_device_disconnected" => codes::DEVICE_OFFLINE,
                    // The device is connected but is not a phone (a compute
                    // worker): it is not a phone device this tool can drive.
                    "remote_device_capability_unavailable" => codes::DEVICE_NOT_FOUND,
                    "remote_device_rpc_timeout" => codes::TIMEOUT,
                    "remote_relay_live_preview_disabled" => "remote_relay_live_preview_disabled",
                    "remote_relay_server_live_preview_disabled" => {
                        "remote_relay_server_live_preview_disabled"
                    }
                    _ => codes::INTERNAL_ERROR,
                };
                PhoneError::new(code, err.message)
            })?;
        if !outcome.response.ok {
            let err = outcome
                .response
                .error
                .unwrap_or(vibex_core::RemoteDeviceRpcErrorV2 {
                    code: codes::INTERNAL_ERROR.to_string(),
                    message: "device RPC returned failure without details".to_string(),
                    retryable: false,
                });
            let mut phone_err = PhoneError::new(err.code, err.message);
            if err.retryable {
                phone_err = phone_err.retryable();
            }
            return Err(phone_err);
        }
        Ok((
            outcome.response.result.unwrap_or(Value::Null),
            outcome.frame,
        ))
    }

    fn snapshot_devices_sync(&self) -> Vec<PhoneDeviceInfo> {
        let connected = self.gateway.connected_device_capabilities();
        let connected_map: HashMap<String, _> = connected
            .into_iter()
            .map(|c| (c.device_id.as_str().to_string(), c))
            .collect();
        let allowed = self
            .allowlist
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let readiness = self
            .readiness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();

        let stored = self
            .db_pool
            .open()
            .ok()
            .and_then(|conn| RemoteDeviceRepository::list(&conn).ok())
            .unwrap_or_default();

        let mut seen = HashSet::new();
        let mut devices = Vec::new();
        for record in stored {
            // Only clients can be phones. A compute worker is marked seen so
            // the connected-but-unlisted pass below cannot surface it either.
            if !record.device_role.is_client() {
                seen.insert(record.detail.device_id.as_str().to_string());
                continue;
            }
            if record.detail.status != vibex_core::RemoteDeviceStatus::Active {
                continue;
            }
            let id = record.detail.device_id.as_str().to_string();
            seen.insert(id.clone());
            let live = connected_map.get(&id);
            let online = live.is_some();
            let vscreen_supported = live.is_some_and(|c| {
                c.capabilities
                    .iter()
                    .any(|cap| cap == REMOTE_CAPABILITY_ANDROID_VSCREEN_V1)
            });
            let cached = readiness.get(&id);
            let enabled_on_phone = cached
                .map(|c| c.enabled_on_phone)
                .unwrap_or(vscreen_supported);
            let allowed_on_desktop = allowed.contains(&id);
            let ready = online
                && vscreen_supported
                && allowed_on_desktop
                && cached.map(|c| c.ready).unwrap_or(true);
            devices.push(PhoneDeviceInfo {
                device_id: id.clone(),
                display_name: record.detail.display_name,
                online,
                vscreen_supported,
                enabled_on_phone,
                allowed_on_desktop,
                ready,
                privilege: cached
                    .map(|c| c.privilege)
                    .unwrap_or(PhonePrivilegeMode::None),
                control_state: cached
                    .map(|c| c.control_state)
                    .unwrap_or(PhoneControlState::Idle),
                active_session_id: self.policy.active_owner(&id),
                foreground_package: cached.and_then(|c| c.foreground_package.clone()),
                foreground_app_label: cached.and_then(|c| c.foreground_app_label.clone()),
            });
        }

        // Also surface any connected device not yet present in stored list.
        for (id, live) in connected_map {
            if seen.contains(&id) {
                continue;
            }
            let vscreen_supported = live
                .capabilities
                .iter()
                .any(|cap| cap == REMOTE_CAPABILITY_ANDROID_VSCREEN_V1);
            let cached = readiness.get(&id);
            let enabled_on_phone = cached
                .map(|c| c.enabled_on_phone)
                .unwrap_or(vscreen_supported);
            let allowed_on_desktop = allowed.contains(&id);
            devices.push(PhoneDeviceInfo {
                device_id: id.clone(),
                display_name: id.clone(),
                online: true,
                vscreen_supported,
                enabled_on_phone,
                allowed_on_desktop,
                ready: vscreen_supported
                    && allowed_on_desktop
                    && cached.map(|c| c.ready).unwrap_or(true),
                privilege: cached
                    .map(|c| c.privilege)
                    .unwrap_or(PhonePrivilegeMode::None),
                control_state: cached
                    .map(|c| c.control_state)
                    .unwrap_or(PhoneControlState::Idle),
                active_session_id: self.policy.active_owner(&id),
                foreground_package: cached.and_then(|c| c.foreground_package.clone()),
                foreground_app_label: cached.and_then(|c| c.foreground_app_label.clone()),
            });
        }

        devices.sort_by(|a, b| {
            a.display_name
                .cmp(&b.display_name)
                .then(a.device_id.cmp(&b.device_id))
        });
        devices
    }
}

#[async_trait]
impl PhoneDriver for RemotePhoneDriver {
    async fn list_devices(&self) -> PhoneResult<Vec<PhoneDeviceInfo>> {
        Ok(self.snapshot_devices_sync())
    }

    async fn status(&self, device_id: &str) -> PhoneResult<PhoneStatusSnapshot> {
        let (result, _) = self
            .rpc(device_id, "device.phone.status", json!({}), 10_000, None)
            .await?;
        let snapshot: PhoneStatusSnapshot = serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid status response: {err}")))?;
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(device_id.to_string()).or_default();
            entry.ready = snapshot.ready;
            entry.enabled_on_phone = snapshot.enabled_by_user;
            entry.privilege = snapshot.privilege;
            entry.control_state = snapshot.control_state;
            entry.foreground_package = snapshot.foreground_package.clone();
            entry.epoch = snapshot.epoch;
        }
        Ok(snapshot)
    }

    async fn list_apps(
        &self,
        device_id: &str,
        request: PhoneListAppsRequest,
    ) -> PhoneResult<Vec<PhoneAppEntry>> {
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(device_id, "device.phone.list_apps", params, 15_000, None)
            .await?;
        let apps_val = result.get("apps").cloned().unwrap_or(result);
        serde_json::from_value(apps_val)
            .map_err(|err| PhoneError::internal(format!("invalid list_apps response: {err}")))
    }

    async fn launch_app(
        &self,
        device_id: &str,
        request: PhoneLaunchAppRequest,
    ) -> PhoneResult<PhoneLaunchAppResult> {
        let session_id = Some(request.session_id.clone());
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.launch_app",
                params,
                25_000,
                session_id,
            )
            .await?;
        let launched: PhoneLaunchAppResult = serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid launch_app response: {err}")))?;
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(device_id.to_string()).or_default();
            entry.control_state = PhoneControlState::AiActive;
            entry.foreground_package = Some(launched.foreground_package.clone());
            entry.epoch = launched.epoch;
        }
        Ok(launched)
    }

    async fn take_user_app(
        &self,
        device_id: &str,
        request: PhoneTakeUserAppRequest,
    ) -> PhoneResult<PhoneTakeUserAppResult> {
        let session_id = Some(request.session_id.clone());
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.take_user_app",
                params,
                25_000,
                session_id,
            )
            .await?;
        let taken: PhoneTakeUserAppResult = serde_json::from_value(result).map_err(|err| {
            PhoneError::internal(format!("invalid take_user_app response: {err}"))
        })?;
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(device_id.to_string()).or_default();
            entry.control_state = PhoneControlState::AiActive;
            entry.foreground_package = Some(taken.foreground_package.clone());
            entry.foreground_app_label = taken.app_label.clone();
            entry.epoch = taken.epoch;
        }
        Ok(taken)
    }

    async fn present_to_user(
        &self,
        device_id: &str,
        request: PhonePresentToUserRequest,
    ) -> PhoneResult<PhonePresentToUserResult> {
        let session_id = self.policy.active_owner(device_id);
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.present_to_user",
                params,
                20_000,
                session_id,
            )
            .await?;
        let presented: PhonePresentToUserResult =
            serde_json::from_value(result).map_err(|err| {
                PhoneError::internal(format!("invalid present_to_user response: {err}"))
            })?;
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(device_id.to_string()).or_default();
            entry.control_state = presented.control_state;
            if presented.epoch > 0 {
                entry.epoch = entry.epoch.max(presented.epoch);
            }
            if presented.parked {
                entry.foreground_package = None;
                entry.foreground_app_label = None;
            }
        }
        Ok(presented)
    }

    async fn observe(
        &self,
        device_id: &str,
        request: PhoneObserveRequest,
    ) -> PhoneResult<PhoneObserveResult> {
        let session_id = self.policy.active_owner(device_id);
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, frame) = self
            .rpc(
                device_id,
                "device.phone.observe",
                params,
                20_000,
                session_id,
            )
            .await?;
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        struct WireObserve {
            #[serde(default)]
            snapshot_id: String,
            #[serde(default)]
            epoch: u64,
            #[serde(default)]
            foreground_package: Option<String>,
            #[serde(default)]
            foreground_activity: Option<String>,
            #[serde(default)]
            width: u32,
            #[serde(default)]
            height: u32,
            #[serde(default)]
            rotation: u32,
            #[serde(default)]
            nodes: Vec<PhoneUiNode>,
            #[serde(default)]
            mime_type: Option<String>,
            #[serde(default)]
            screen_on: Option<bool>,
            #[serde(default)]
            device_locked: Option<bool>,
        }
        let wire: WireObserve = serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid observe response: {err}")))?;
        let screenshot = frame
            .filter(|b| !b.is_empty())
            .map(|bytes| PhoneScreenshotFrame {
                mime_type: wire.mime_type.unwrap_or_else(|| "image/jpeg".to_string()),
                bytes,
            });
        Ok(PhoneObserveResult {
            snapshot_id: if wire.snapshot_id.is_empty() {
                format!("snap-{}", unix_timestamp_ms())
            } else {
                wire.snapshot_id
            },
            epoch: wire.epoch,
            foreground_package: wire.foreground_package,
            foreground_activity: wire.foreground_activity,
            width: wire.width,
            height: wire.height,
            rotation: wire.rotation,
            nodes: wire.nodes,
            screenshot,
            screen_on: wire.screen_on,
            device_locked: wire.device_locked,
        })
    }

    async fn act(&self, device_id: &str, request: PhoneActRequest) -> PhoneResult<PhoneActResult> {
        let session_id = self.policy.active_owner(device_id);
        let timeout_ms = if request
            .params
            .get("require_strong_confirm")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            75_000
        } else {
            20_000
        };
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.act",
                params,
                timeout_ms,
                session_id,
            )
            .await?;
        let act_res: PhoneActResult = serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid act response: {err}")))?;
        if act_res.opened_elsewhere {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = map.get_mut(device_id) {
                entry.control_state = PhoneControlState::UserTakeover;
            }
        }
        Ok(act_res)
    }

    async fn handoff(
        &self,
        device_id: &str,
        request: PhoneHandoffRequest,
    ) -> PhoneResult<PhoneHandoffResult> {
        let session_id = self.policy.active_owner(device_id);
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.handoff",
                params,
                20_000,
                session_id,
            )
            .await?;
        let handoff: PhoneHandoffResult = serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid handoff response: {err}")))?;
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(device_id.to_string()).or_default();
            entry.control_state = handoff.control_state;
            if handoff.epoch > 0 {
                entry.epoch = entry.epoch.max(handoff.epoch);
            }
            if let Some(pkg) = handoff.foreground_package.clone() {
                entry.foreground_package = Some(pkg);
            }
        }
        Ok(handoff)
    }

    async fn ocr_status(&self, device_id: &str) -> PhoneResult<PhoneOcrStatus> {
        let (result, _) = self
            .rpc(device_id, "device.phone.ocr_status", json!({}), 8_000, None)
            .await?;
        serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid ocr_status response: {err}")))
    }

    async fn stream_start(
        &self,
        device_id: &str,
        request: PhoneStreamStartRequest,
    ) -> PhoneResult<PhoneStreamResult> {
        let session_id = self.policy.active_owner(device_id);
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.stream_start",
                params,
                10_000,
                session_id,
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid stream_start response: {err}")))
    }

    async fn stream_stop(&self, device_id: &str) -> PhoneResult<PhoneStreamResult> {
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.stream_stop",
                json!({}),
                10_000,
                None,
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid stream_stop response: {err}")))
    }

    async fn session_end(
        &self,
        device_id: &str,
        request: PhoneSessionEndRequest,
    ) -> PhoneResult<PhoneSessionEndResult> {
        let session_id = self.policy.active_owner(device_id);
        let params = serde_json::to_value(request).unwrap_or_else(|_| json!({}));
        let (result, _) = self
            .rpc(
                device_id,
                "device.phone.session_end",
                params,
                15_000,
                session_id,
            )
            .await?;
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = map.get_mut(device_id) {
                entry.control_state = PhoneControlState::Idle;
                entry.foreground_package = None;
                entry.foreground_app_label = None;
            }
        }
        serde_json::from_value(result)
            .map_err(|err| PhoneError::internal(format!("invalid session_end response: {err}")))
    }
}

/// Desktop runtime owner for Android virtual-screen phone control.
pub struct PhoneRuntime {
    home_dir: PathBuf,
    capability_token: String,
    agent: AgentHandle,
    gateway: RemoteGateway,
    policy: Arc<PhonePolicy>,
    driver: Arc<RemotePhoneDriver>,
    allowlist: Arc<StdMutex<HashSet<String>>>,
    readiness: Arc<StdMutex<HashMap<String, CachedPhoneReadiness>>>,
    recent_steps: Arc<StdMutex<Vec<PhoneStepSummary>>>,
    endpoint: Mutex<Option<PhoneMcpEndpoint>>,
    endpoint_url: Mutex<Option<String>>,
    event_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl PhoneRuntime {
    pub fn new(home_dir: PathBuf, agent: AgentHandle, gateway: RemoteGateway) -> Arc<Self> {
        let db_pool = agent.manager().database_pool().clone();
        let allowlist = Arc::new(StdMutex::new(load_allowlist(&home_dir)));
        let readiness = Arc::new(StdMutex::new(HashMap::new()));
        let policy = Arc::new(PhonePolicy::new());
        let driver = Arc::new(RemotePhoneDriver {
            gateway: gateway.clone(),
            db_pool,
            allowlist: Arc::clone(&allowlist),
            readiness: Arc::clone(&readiness),
            policy: Arc::clone(&policy),
        });
        let capability_token = format!(
            "pcap_{}_{}",
            RequestId::new().as_str().replace('-', ""),
            RequestId::new().as_str().replace('-', "")
        );
        Arc::new(Self {
            home_dir,
            capability_token,
            agent,
            gateway,
            policy,
            driver,
            allowlist,
            readiness,
            recent_steps: Arc::new(StdMutex::new(Vec::new())),
            endpoint: Mutex::new(None),
            endpoint_url: Mutex::new(None),
            event_task: Mutex::new(None),
        })
    }

    /// Starts the loopback MCP server, registers `vibex-phone` with `AgentManager`,
    /// and begins subscribing to device events from `RemoteGateway`.
    pub async fn start(self: &Arc<Self>) -> VibexResult<()> {
        let host: Arc<dyn PhoneMcpHost> = Arc::new(PhoneRuntimeHost {
            runtime: Arc::clone(self),
        });
        let handler = Arc::new(
            PhoneMcpHandler::new(
                Arc::clone(&self.driver) as Arc<dyn PhoneDriver>,
                Arc::clone(&self.policy),
            )
            .with_host(Arc::clone(&host)),
        );
        let endpoint = PhoneMcpEndpoint::start(handler, host)
            .await
            .map_err(|err| VibexError::process("phone_mcp_start_failed", err.message))?;
        let url = endpoint.url();
        *self.endpoint.lock().await = Some(endpoint);
        *self.endpoint_url.lock().await = Some(url.clone());

        self.agent
            .manager()
            .install_phone_mcp_tool(vibex_agent::PhoneMcpToolConfig {
                endpoint: url,
                capability_token: self.capability_token.clone(),
            })?;

        self.start_device_event_listener().await;
        Ok(())
    }

    async fn start_device_event_listener(self: &Arc<Self>) {
        let mut guard = self.event_task.lock().await;
        if guard.is_some() {
            return;
        }
        let mut rx = self.gateway.subscribe_device_events();
        let runtime = Arc::clone(self);
        *guard = Some(tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(inbound) => runtime.handle_device_event(inbound),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn handle_device_event(&self, inbound: InboundDeviceEvent) {
        let device_id = inbound.device_id.as_str().to_string();
        let kind = inbound.event.kind.as_str();
        let payload = inbound.event.payload.unwrap_or(Value::Null);
        match kind {
            "phone.readiness_changed" => {
                let mut map = self
                    .readiness
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let entry = map.entry(device_id).or_default();
                if let Some(enabled) = payload.get("enabled_by_user").and_then(Value::as_bool) {
                    entry.enabled_on_phone = enabled;
                }
                if let Some(ready) = payload.get("ready").and_then(Value::as_bool) {
                    entry.ready = ready;
                }
                if let Some(priv_val) = payload.get("privilege").cloned()
                    && let Ok(priv_mode) = serde_json::from_value(priv_val)
                {
                    entry.privilege = priv_mode;
                }
            }
            "phone.control_state_changed" => {
                let state = payload
                    .get("control_state")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<PhoneControlState>(v).ok())
                    .unwrap_or(PhoneControlState::Unknown);
                let epoch = payload.get("epoch").and_then(Value::as_u64);
                self.policy
                    .update_control_state_from_event(&device_id, state, epoch);
                {
                    let mut map = self
                        .readiness
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let entry = map.entry(device_id.clone()).or_default();
                    entry.control_state = state;
                    if let Some(e) = epoch {
                        entry.epoch = entry.epoch.max(e);
                    }
                    if state == PhoneControlState::Idle {
                        entry.foreground_package = None;
                        entry.foreground_app_label = None;
                    } else {
                        if let Some(pkg) = payload.get("foreground_package").and_then(Value::as_str)
                        {
                            entry.foreground_package = Some(pkg.to_string());
                        }
                        if let Some(label) = payload
                            .get("foreground_app_label")
                            .or_else(|| payload.get("foreground_app"))
                            .and_then(Value::as_str)
                        {
                            entry.foreground_app_label = Some(label.to_string());
                        }
                    }
                }
                if state == PhoneControlState::Idle {
                    self.policy.release_lease(&device_id, None);
                }
            }
            "phone.display_closed" | "phone.device_disconnected" => {
                self.policy.release_lease(&device_id, None);
                self.clear_cached_control_state(&device_id);
            }
            _ => {}
        }
    }

    fn clear_cached_control_state(&self, device_id: &str) {
        let mut map = self
            .readiness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = map.get_mut(device_id) {
            entry.control_state = PhoneControlState::Idle;
            entry.foreground_package = None;
            entry.foreground_app_label = None;
        }
    }

    pub fn device_summaries(&self) -> Vec<PhoneDeviceInfo> {
        self.driver.snapshot_devices_sync()
    }

    pub fn is_device_allowed(&self, device_id: &str) -> bool {
        self.allowlist
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(device_id)
    }

    pub fn set_device_allowed(&self, device_id: &str, allowed: bool) -> VibexResult<()> {
        let snapshot = {
            let mut guard = self
                .allowlist
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if allowed {
                guard.insert(device_id.to_string());
            } else {
                guard.remove(device_id);
            }
            let mut sorted: Vec<_> = guard.iter().cloned().collect();
            sorted.sort();
            sorted
        };
        if !allowed {
            let had_active_control = self.policy.active_owner(device_id).is_some()
                || self
                    .readiness
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(device_id)
                    .is_some_and(|entry| entry.control_state != PhoneControlState::Idle);
            self.policy.release_lease(device_id, None);
            self.clear_cached_control_state(device_id);
            if had_active_control && let Ok(handle) = tokio::runtime::Handle::try_current() {
                let driver = Arc::clone(&self.driver);
                let device_id = device_id.to_string();
                handle.spawn(async move {
                    let _ = driver
                        .session_end(
                            &device_id,
                            PhoneSessionEndRequest {
                                close_display: true,
                                restore_audio: true,
                            },
                        )
                        .await;
                });
            }
        }
        save_allowlist(&self.home_dir, &snapshot)
    }

    pub fn active_leases(&self) -> Vec<PhoneActiveLeaseSnapshot> {
        self.policy.active_leases()
    }

    pub fn active_lease_for_session(
        &self,
        agent_session_id: &str,
    ) -> Option<PhoneActiveLeaseSnapshot> {
        self.policy
            .active_leases()
            .into_iter()
            .find(|lease| lease.agent_session_id == agent_session_id)
    }

    /// Subscribes to phone lease lifecycle and control-state changes.
    pub fn subscribe_leases(&self) -> tokio::sync::watch::Receiver<u64> {
        self.policy.subscribe_leases()
    }

    /// Agent session IDs currently holding an active (non-stopped) phone lease.
    pub fn active_control_session_ids(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut sessions = Vec::new();
        for lease in self.policy.active_leases() {
            if lease.control_state == PhoneControlState::UserStopped {
                continue;
            }
            if seen.insert(lease.agent_session_id.clone()) {
                sessions.push(lease.agent_session_id);
            }
        }
        sessions
    }

    pub fn recent_steps(&self) -> Vec<PhoneStepSummary> {
        self.recent_steps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Writes one observed frame to disk and returns the path the timeline reads.
    ///
    /// Frames live under `<home>/phone-frames/<session>/` and are pruned to the
    /// newest [`PHONE_FRAME_RETENTION`] per session, so a long session cannot
    /// grow the tree without bound.
    pub async fn record_frame(
        &self,
        session: &PhoneMcpSession,
        device_id: &str,
        snapshot_id: &str,
        frame: &vibex_phone::PhoneScreenshotFrame,
        width: u32,
        height: u32,
    ) -> Option<String> {
        let _ = device_id;
        record_frame_to_home(
            &self.home_dir,
            &session.agent_session_id,
            snapshot_id,
            frame,
            width,
            height,
        )
        .await
    }

    /// The newest frame this runtime recorded for a session, as
    /// `(reference, width, height)`, so an action row can show what it touched.
    pub async fn last_frame(&self, agent_session_id: &str) -> Option<(String, u32, u32)> {
        last_frame_in_home(&self.home_dir, agent_session_id).await
    }

    /// Releases an active phone lease from Desktop UI (parks or closes display).
    pub async fn release_device(&self, device_id: &str, close_display: bool) -> VibexResult<()> {
        self.policy.release_lease(device_id, None);
        self.clear_cached_control_state(device_id);
        let _ = self
            .driver
            .session_end(
                device_id,
                PhoneSessionEndRequest {
                    close_display,
                    restore_audio: true,
                },
            )
            .await;
        Ok(())
    }

    /// Emergency-stops an active phone session from Desktop UI.
    pub async fn stop_device_control(&self, device_id: &str) -> VibexResult<()> {
        self.release_device(device_id, true).await
    }

    /// Hands the running app to the user's main screen, or brings it back to
    /// the virtual display, from Desktop UI.
    pub async fn handoff_device(
        &self,
        device_id: &str,
        direction: PhoneHandoffDirection,
        reason: &str,
    ) -> VibexResult<PhoneHandoffResult> {
        let result = self
            .driver
            .handoff(
                device_id,
                PhoneHandoffRequest {
                    direction,
                    reason: reason.to_string(),
                    move_to_main: direction == PhoneHandoffDirection::ToUser,
                },
            )
            .await
            .map_err(|err| VibexError::process("phone_handoff_failed", err.message.clone()))?;
        self.policy.update_control_state_from_event(
            device_id,
            result.control_state,
            Some(result.epoch),
        );
        {
            let mut map = self
                .readiness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(device_id.to_string()).or_default();
            entry.control_state = result.control_state;
            if result.epoch > 0 {
                entry.epoch = entry.epoch.max(result.epoch);
            }
        }
        Ok(result)
    }

    /// Starts a live screen stream for a watched panel.
    ///
    /// Idempotent per device: a second call restarts the device-side stream
    /// with the new parameters rather than opening a second one, so a reader
    /// changing quality does not leak a stream.
    pub async fn stream_start(
        &self,
        device_id: &str,
        request: PhoneStreamStartRequest,
    ) -> VibexResult<PhoneStreamResult> {
        self.driver
            .stream_start(device_id, request)
            .await
            .map_err(|err| VibexError::process("phone_stream_start_failed", err.message.clone()))
    }

    /// Stops a live screen stream.
    ///
    /// Called when the panel closes, hides, or the app tears down. A device
    /// that already stopped is not an error: the goal — no frames in flight —
    /// is already met.
    pub async fn stream_stop(&self, device_id: &str) -> VibexResult<PhoneStreamResult> {
        self.driver
            .stream_stop(device_id)
            .await
            .map_err(|err| VibexError::process("phone_stream_stop_failed", err.message.clone()))
    }

    /// Subscribes to live frames from every paired device.
    pub fn subscribe_frames(&self) -> tokio::sync::broadcast::Receiver<InboundPhoneFrame> {
        self.gateway.subscribe_phone_frames()
    }

    /// Queries the live status (including virtual display dimensions and epoch)
    /// for a paired phone device.
    pub async fn device_status(&self, device_id: &str) -> VibexResult<PhoneStatusSnapshot> {
        self.driver
            .status(device_id)
            .await
            .map_err(|err| VibexError::process("phone_status_failed", err.message.clone()))
    }

    /// Dispatches a direct user interaction (tap, scroll, key, text) into the
    /// phone's virtual screen from the interactive desktop window.
    pub async fn user_act(
        &self,
        device_id: &str,
        action: PhoneActionKind,
        params: Value,
    ) -> VibexResult<PhoneActResult> {
        let cached_epoch = self
            .readiness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(device_id)
            .map(|entry| entry.epoch)
            .unwrap_or(0);
        let expected_epoch = if cached_epoch > 0 {
            cached_epoch
        } else {
            self.driver
                .status(device_id)
                .await
                .map(|snap| snap.epoch)
                .unwrap_or(0)
        };
        let request = PhoneActRequest {
            expected_epoch,
            action,
            params: params.clone(),
            verify_after_ms: 150,
        };
        match self.driver.act(device_id, request).await {
            Ok(result) => Ok(result),
            Err(err) if err.code == codes::STALE_EPOCH => {
                let fresh_epoch = self
                    .driver
                    .status(device_id)
                    .await
                    .map(|snap| snap.epoch)
                    .map_err(|status_err| {
                        VibexError::process("phone_act_failed", status_err.message.clone())
                    })?;
                self.driver
                    .act(
                        device_id,
                        PhoneActRequest {
                            expected_epoch: fresh_epoch,
                            action,
                            params,
                            verify_after_ms: 150,
                        },
                    )
                    .await
                    .map_err(|retry_err| {
                        VibexError::process("phone_act_failed", retry_err.message.clone())
                    })
            }
            Err(err) => Err(VibexError::process("phone_act_failed", err.message.clone())),
        }
    }

    pub async fn shutdown(&self) {
        if let Some(task) = self.event_task.lock().await.take() {
            task.abort();
        }
        if let Some(endpoint) = self.endpoint.lock().await.take() {
            endpoint.stop();
        }
        self.endpoint_url.lock().await.take();
        for lease in self.policy.active_leases() {
            let _ = self
                .driver
                .session_end(
                    &lease.device_id,
                    PhoneSessionEndRequest {
                        close_display: true,
                        restore_audio: true,
                    },
                )
                .await;
            self.policy.release_lease(&lease.device_id, None);
            self.clear_cached_control_state(&lease.device_id);
        }
    }

    async fn last_always_allow(&self, request_id: &RequestId) -> bool {
        let db_pool = self.agent.manager().database_pool().clone();
        let request_id = request_id.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(connection) = db_pool.open() else {
                return false;
            };
            let Ok(mut statement) = connection.prepare_cached(
                "SELECT resolution_json FROM permission_requests WHERE request_id = ?1",
            ) else {
                return false;
            };
            let Ok(value) =
                statement.query_row([request_id.as_str()], |row| row.get::<_, Option<String>>(0))
            else {
                return false;
            };
            value.as_deref().is_some_and(resolution_is_always_allow)
        })
        .await
        .unwrap_or(false)
    }
}

fn resolution_is_always_allow(resolution_json: &str) -> bool {
    serde_json::from_str::<PermissionResolution>(resolution_json)
        .map(|resolution| resolution.response == PermissionResponseKind::AlwaysAllowForSession)
        .unwrap_or_else(|_| resolution_json.contains("always_allow"))
}

struct PhoneRuntimeHost {
    runtime: Arc<PhoneRuntime>,
}

#[async_trait]
impl PhoneMcpHost for PhoneRuntimeHost {
    async fn resolve_token(&self, token: &str) -> Option<PhoneMcpSession> {
        let session_id =
            vibex_core::verify_phone_mcp_session_token(&self.runtime.capability_token, token)?;
        let parsed = VibexSessionId::parse(&session_id).ok()?;
        let session = self
            .runtime
            .agent
            .manager()
            .get_session(&parsed)
            .await
            .ok()?;
        Some(PhoneMcpSession {
            agent_session_id: session.id.as_str().to_string(),
            workspace_id: Some(session.workspace_id.as_str().to_string()),
            agent_label: session.agent_id.to_string(),
        })
    }

    async fn request_permission(
        &self,
        session: &PhoneMcpSession,
        request: &PhoneApprovalRequest,
    ) -> PhonePermissionDecision {
        let Ok(agent_session_id) = VibexSessionId::parse(&session.agent_session_id) else {
            return PhonePermissionDecision::Deny;
        };
        let workspace_id = session
            .workspace_id
            .as_deref()
            .and_then(|id| vibex_core::WorkspaceId::parse(id).ok());
        let app_display = request
            .app_label
            .clone()
            .unwrap_or_else(|| request.package_name.clone());
        let requested_at_ms = unix_timestamp_ms();
        let permission = PermissionRequest {
            id: RequestId::new(),
            session_id: agent_session_id,
            project_id: None,
            workspace_id,
            provider_request_id: None,
            risk_category: PermissionRiskCategory::CustomTool,
            title: format!("Launch {app_display} on {}?", request.device_name),
            details: vec![
                PermissionActionDetail {
                    label: "Device".to_string(),
                    value: request.device_name.clone(),
                },
                PermissionActionDetail {
                    label: "Package".to_string(),
                    value: request.package_name.clone(),
                },
                PermissionActionDetail {
                    label: "Display".to_string(),
                    value: "Isolated Android virtual screen (main screen untouched)".to_string(),
                },
                PermissionActionDetail {
                    label: "Agent".to_string(),
                    value: session.agent_label.clone(),
                },
            ],
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::AlwaysAllowForSession,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms,
            expires_at_ms: Some(requested_at_ms + PHONE_APPROVAL_TTL_MS),
        };
        if let Err(err) = self
            .runtime
            .agent
            .manager()
            .record_permission_request(permission.clone())
            .await
        {
            tracing::warn!(
                target: "vibex_phone",
                code = %err.code,
                "failed to record phone app launch approval request"
            );
            return PhonePermissionDecision::Deny;
        }

        let db_pool = self.runtime.agent.manager().database_pool().clone();
        let deadline = requested_at_ms + PHONE_APPROVAL_TTL_MS;
        loop {
            tokio::time::sleep(Duration::from_millis(PHONE_APPROVAL_POLL_MS)).await;
            let resolved = tokio::task::spawn_blocking({
                let db_pool = db_pool.clone();
                let req_id = permission.id.clone();
                move || {
                    let conn = db_pool.open().ok()?;
                    PermissionRepository::get_request(&conn, &req_id).ok()?
                }
            })
            .await
            .ok()
            .flatten();
            match resolved.map(|r| r.status) {
                Some(PermissionRequestStatus::Approved) => {
                    return match self.runtime.last_always_allow(&permission.id).await {
                        true => PhonePermissionDecision::AllowForSession,
                        false => PhonePermissionDecision::ApproveOnce,
                    };
                }
                Some(PermissionRequestStatus::Denied) | Some(PermissionRequestStatus::Expired) => {
                    return PhonePermissionDecision::Deny;
                }
                _ => {}
            }
            if unix_timestamp_ms() >= deadline {
                return PhonePermissionDecision::Deny;
            }
        }
    }

    async fn last_frame(&self, device_id: &str) -> Option<(String, u32, u32)> {
        // Frames are keyed by the session that owns the device, so two devices
        // in flight never show each other's screen.
        let owner = self.runtime.policy.active_owner(device_id)?;
        self.runtime.last_frame(&owner).await
    }

    async fn record_frame(
        &self,
        session: &PhoneMcpSession,
        device_id: &str,
        snapshot_id: &str,
        frame: &vibex_phone::PhoneScreenshotFrame,
        width: u32,
        height: u32,
    ) -> Option<String> {
        self.runtime
            .record_frame(session, device_id, snapshot_id, frame, width, height)
            .await
    }

    async fn report_event(&self, _session: &PhoneMcpSession, kind: &str, payload: Value) {
        let device_id = payload
            .get("device_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let summary = match kind {
            "phone.launched" => format!(
                "Launched {} on virtual display",
                payload
                    .get("package_name")
                    .and_then(Value::as_str)
                    .unwrap_or("app")
            ),
            "phone.observed" => format!(
                "Observed virtual screen ({} UI nodes)",
                payload
                    .get("node_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            ),
            "phone.acted" => format!(
                "Executed phone action: {}",
                payload
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("action")
            ),
            "phone.handoff" => {
                let dir = payload
                    .get("direction")
                    .and_then(Value::as_str)
                    .unwrap_or("to_user");
                let reason = payload
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("manual step");
                if dir == "from_user" {
                    format!("Returned phone app to AI: {reason}")
                } else {
                    format!("Handed off phone app to user: {reason}")
                }
            }
            "phone.session_ended" => "Released phone virtual screen".to_string(),
            other => other.to_string(),
        };
        {
            let mut steps = self
                .runtime
                .recent_steps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            steps.push(PhoneStepSummary {
                at_ms: unix_timestamp_ms(),
                device_id,
                kind: kind.to_string(),
                summary,
            });
            if steps.len() > 64 {
                let overflow = steps.len() - 64;
                steps.drain(0..overflow);
            }
        }
    }
}

/// Directory under the Vibex home that holds observed phone frames.
const PHONE_FRAMES_DIR: &str = "phone-frames";

/// How many frames one Agent session keeps on disk.
const PHONE_FRAME_RETENTION: usize = 40;

static PHONE_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

async fn record_frame_to_home(
    home_dir: &Path,
    agent_session_id: &str,
    snapshot_id: &str,
    frame: &vibex_phone::PhoneScreenshotFrame,
    width: u32,
    height: u32,
) -> Option<String> {
    if frame.bytes.is_empty() {
        return None;
    }
    let extension = match frame.mime_type.as_str() {
        "image/png" => "png",
        _ => "jpg",
    };
    let session_dir = home_dir
        .join(PHONE_FRAMES_DIR)
        .join(sanitize_frame_segment(agent_session_id));
    if tokio::fs::create_dir_all(&session_dir).await.is_err() {
        return None;
    }
    let stem = format!(
        "{}-{}-{}x{}",
        unix_timestamp_ms(),
        sanitize_frame_segment(snapshot_id),
        width,
        height
    );
    let path = session_dir.join(format!("{stem}.{extension}"));
    let seq = PHONE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = session_dir.join(format!(".frame-{}-{seq}.tmp", std::process::id()));

    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).await.ok()?;
    let publish_result = async {
        file.write_all(&frame.bytes).await?;
        file.flush().await?;
        drop(file);
        tokio::fs::rename(&tmp, &path).await
    }
    .await;
    if publish_result.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
        return None;
    }
    prune_frames(&session_dir).await;
    Some(path.display().to_string())
}

async fn last_frame_in_home(home_dir: &Path, agent_session_id: &str) -> Option<(String, u32, u32)> {
    let session_dir = home_dir
        .join(PHONE_FRAMES_DIR)
        .join(sanitize_frame_segment(agent_session_id));
    let mut entries = tokio::fs::read_dir(&session_dir).await.ok()?;
    // The newest stem wins; names start with a fixed-width timestamp, so a
    // plain string comparison orders them the way they were written.
    let mut newest: Option<(String, String, u32, u32)> = None;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // `<timestamp>-<snapshot>-<width>x<height>.<ext>`
        let Some((stem, _)) = name.rsplit_once('.') else {
            continue;
        };
        let Some((_, size)) = stem.rsplit_once('-') else {
            continue;
        };
        let Some((width, height)) = size.split_once('x') else {
            continue;
        };
        let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else {
            continue;
        };
        if newest
            .as_ref()
            .is_none_or(|(previous, _, _, _)| stem > previous.as_str())
        {
            newest = Some((
                stem.to_string(),
                entry.path().display().to_string(),
                width,
                height,
            ));
        }
    }
    newest.map(|(_, path, width, height)| (path, width, height))
}

/// Keeps a session or snapshot id from escaping its directory.
fn sanitize_frame_segment(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Maximum number of directory entries inspected in one phone-frame retention pass.
const MAX_PHONE_FRAME_PRUNE_SCAN_ENTRIES: usize = 4_096;

/// Maximum byte size accepted when reading `phone-control-devices.json`.
const MAX_PHONE_ALLOWLIST_BYTES: usize = 256 * 1024;

/// Drops the oldest frames once a session holds more than the retention limit.
async fn prune_frames(session_dir: &Path) {
    prune_frames_with_scan_limit(session_dir, MAX_PHONE_FRAME_PRUNE_SCAN_ENTRIES).await;
}

async fn prune_frames_with_scan_limit(session_dir: &Path, max_scan_entries: usize) {
    let Ok(mut entries) = tokio::fs::read_dir(session_dir).await else {
        return;
    };
    let mut paths = Vec::new();
    let mut scanned = 0usize;
    while scanned < max_scan_entries {
        let Ok(Some(entry)) = entries.next_entry().await else {
            break;
        };
        scanned += 1;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if !entry
            .file_type()
            .await
            .ok()
            .is_some_and(|ft| !ft.is_symlink() && ft.is_file())
        {
            continue;
        }
        paths.push(entry.path());
    }
    if paths.len() <= PHONE_FRAME_RETENTION {
        return;
    }
    paths.sort();
    let overflow = paths.len() - PHONE_FRAME_RETENTION;
    for path in paths.into_iter().take(overflow) {
        let _ = tokio::fs::remove_file(path).await;
    }
}

fn load_allowlist(home_dir: &Path) -> HashSet<String> {
    let path = home_dir.join(PHONE_ALLOWLIST_FILE);
    crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
        &path,
        MAX_PHONE_ALLOWLIST_BYTES,
    )
    .ok()
    .and_then(|raw| serde_json::from_str::<PersistedPhoneAllowlist>(&raw).ok())
    .map(|parsed| parsed.allowed_device_ids.into_iter().collect())
    .unwrap_or_default()
}

fn save_allowlist(home_dir: &Path, ids: &[String]) -> VibexResult<()> {
    let path = home_dir.join(PHONE_ALLOWLIST_FILE);
    let parent = path.parent().ok_or_else(|| {
        VibexError::storage(
            "phone_allowlist_dir_failed",
            "phone allowlist path must have a parent directory",
        )
    })?;
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(|err| {
            VibexError::storage(
                "phone_allowlist_dir_failed",
                format!("failed to create phone allowlist directory: {err}"),
            )
        })?;
    }
    let payload = PersistedPhoneAllowlist {
        allowed_device_ids: ids.to_vec(),
    };
    let encoded = serde_json::to_string_pretty(&payload).map_err(|err| {
        VibexError::storage(
            "phone_allowlist_encode_failed",
            format!("failed to serialize phone allowlist: {err}"),
        )
    })?;
    let seq = PHONE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{PHONE_ALLOWLIST_FILE}.tmp.{}.{seq}",
        std::process::id()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(|err| {
        VibexError::storage(
            "phone_allowlist_write_failed",
            format!("failed to create temporary phone allowlist file: {err}"),
        )
    })?;
    let write_and_rename = (|| -> std::io::Result<()> {
        file.write_all(encoded.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &path)?;
        Ok(())
    })();
    if let Err(err) = write_and_rename {
        let _ = std::fs::remove_file(&tmp);
        return Err(VibexError::storage(
            "phone_allowlist_write_failed",
            format!("failed to write phone allowlist: {err}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[test]
    fn phone_device_list_never_includes_a_compute_worker() {
        use vibex_core::{
            RemoteClaimPairingCodeRequest, RemoteCreatePairingCodeRequest,
            RemoteDevicePermissionLevel,
        };
        use vibex_remote::{
            RemoteDispatcher, RemoteGatewayConfig, RemoteServiceConfig, RemoteTrustService,
        };

        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("vibex.db");
        let mut conn = vibex_db::open_database(&db_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        let claim = |code: String, name: &str, key: &str| RemoteClaimPairingCodeRequest {
            pairing_code: code,
            display_name: name.to_string(),
            public_key: Some(key.to_string()),
        };
        let phone_code = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let phone = RemoteTrustService::claim_pairing_code(
            &conn,
            claim(phone_code.pairing_code, "Pixel", "phone-key"),
        )
        .unwrap();
        let worker_code =
            RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000)).unwrap();
        RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            claim(worker_code.pairing_code, "build-box", "worker-key"),
        )
        .unwrap();
        drop(conn);

        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            db_path.clone(),
            directory.path().join("identity.json"),
        );
        let driver = RemotePhoneDriver {
            gateway,
            db_pool: vibex_db::DbConnectionPool::new(&db_path),
            allowlist: Arc::new(StdMutex::new(HashSet::new())),
            readiness: Arc::new(StdMutex::new(HashMap::new())),
            policy: Arc::new(PhonePolicy::new()),
        };
        let devices = driver.snapshot_devices_sync();
        assert_eq!(
            devices
                .iter()
                .map(|device| device.device_id.clone())
                .collect::<Vec<_>>(),
            vec![phone.device.device_id.as_str().to_string()]
        );
    }

    #[test]
    fn a_session_id_cannot_escape_its_frame_directory() {
        assert_eq!(sanitize_frame_segment("../../etc"), "______etc");
        assert_eq!(sanitize_frame_segment("sess-1_a"), "sess-1_a");
        assert_eq!(sanitize_frame_segment("sess/../x"), "sess____x");
    }

    #[tokio::test]
    async fn pruning_keeps_only_the_newest_frames() {
        let dir = std::env::temp_dir().join(format!("vibex-frames-{}", RequestId::new().as_str()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        for index in 0..PHONE_FRAME_RETENTION + 5 {
            let path = dir.join(format!("{index:013}-snap-720x1600.jpg"));
            tokio::fs::write(&path, b"x").await.unwrap();
        }
        prune_frames(&dir).await;
        let mut names = Vec::new();
        let mut entries = tokio::fs::read_dir(&dir).await.unwrap();
        while let Ok(Some(entry)) = entries.next_entry().await {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        assert_eq!(names.len(), PHONE_FRAME_RETENTION);
        // The oldest five went first.
        assert!(names[0].starts_with("0000000000005"));
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn resolution_parser_distinguishes_one_off_from_session_allow() {
        let one_off = PermissionResolution {
            request_id: RequestId::new(),
            session_id: VibexSessionId::new(),
            response: PermissionResponseKind::Approve,
            responder_device_id: None,
            provider_resolution_id: None,
            note: Some("note mentioning always_allow should not fool parser".to_string()),
            resolved_at_ms: 1_700_000_000_000,
            responder: None,
        };
        let always = PermissionResolution {
            response: PermissionResponseKind::AlwaysAllowForSession,
            ..one_off.clone()
        };
        assert!(!resolution_is_always_allow(
            &serde_json::to_string(&one_off).unwrap()
        ));
        assert!(resolution_is_always_allow(
            &serde_json::to_string(&always).unwrap()
        ));
    }

    #[test]
    fn save_allowlist_writes_atomically_with_0600_and_no_tmp_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        save_allowlist(dir.path(), &["dev-1".to_string()]).unwrap();
        save_allowlist(dir.path(), &["dev-1".to_string(), "dev-2".to_string()]).unwrap();

        let loaded = load_allowlist(dir.path());
        assert_eq!(loaded.len(), 2);
        assert!(loaded.contains("dev-1"));
        assert!(loaded.contains("dev-2"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let path = dir.path().join(PHONE_ALLOWLIST_FILE);
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec![PHONE_ALLOWLIST_FILE.to_string()]);
    }

    #[tokio::test]
    async fn record_frame_and_last_frame_publish_cleanly_and_ignore_hidden_tmp_files() {
        let dir = tempfile::tempdir().unwrap();
        let frame = PhoneScreenshotFrame {
            mime_type: "image/png".to_string(),
            bytes: b"\x89PNG\r\n\x1a\npayload".to_vec(),
        };
        let recorded = record_frame_to_home(dir.path(), "sess-1", "snap-1", &frame, 720, 1600)
            .await
            .expect("frame should be written");
        assert!(recorded.ends_with(".png"));
        assert_eq!(tokio::fs::read(&recorded).await.unwrap(), frame.bytes);

        let session_dir = dir.path().join(PHONE_FRAMES_DIR).join("sess-1");
        let mut names = Vec::new();
        let mut entries = tokio::fs::read_dir(&session_dir).await.unwrap();
        while let Ok(Some(entry)) = entries.next_entry().await {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        assert_eq!(names.len(), 1);
        assert!(!names[0].starts_with('.'));

        // Hidden in-flight temp files (even ones matching the WxH stem pattern with a higher timestamp)
        // must be ignored by `last_frame_in_home`.
        tokio::fs::write(session_dir.join(".frame-999-1.tmp"), b"partial")
            .await
            .unwrap();
        tokio::fs::write(
            session_dir.join(".9999999999999-snap-1080x2400.tmp"),
            b"partial",
        )
        .await
        .unwrap();

        let (latest_path, width, height) = last_frame_in_home(dir.path(), "sess-1")
            .await
            .expect("real frame should still be returned");
        assert_eq!(latest_path, recorded);
        assert_eq!((width, height), (720, 1600));
    }

    #[tokio::test]
    async fn prune_frames_ignores_hidden_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let session_dir = dir.path().join("frames");
        tokio::fs::create_dir_all(&session_dir).await.unwrap();
        let hidden_tmp = session_dir.join(".frame-12345-1.tmp");
        tokio::fs::write(&hidden_tmp, b"in-flight").await.unwrap();
        for index in 0..PHONE_FRAME_RETENTION + 3 {
            let path = session_dir.join(format!("{index:013}-snap-720x1600.jpg"));
            tokio::fs::write(&path, b"x").await.unwrap();
        }

        prune_frames(&session_dir).await;

        assert!(
            tokio::fs::try_exists(&hidden_tmp).await.unwrap(),
            "prune_frames must never delete hidden temp files"
        );
        let mut visible = Vec::new();
        let mut entries = tokio::fs::read_dir(&session_dir).await.unwrap();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') {
                visible.push(name);
            }
        }
        visible.sort();
        assert_eq!(visible.len(), PHONE_FRAME_RETENTION);
        assert!(visible[0].starts_with("0000000000003"));
    }

    #[test]
    fn load_allowlist_rejects_symlinks_directories_and_oversize_files() {
        let dir = tempfile::tempdir().unwrap();
        let allowlist_path = dir.path().join(PHONE_ALLOWLIST_FILE);

        // Directory at allowlist path returns empty set.
        std::fs::create_dir_all(&allowlist_path).unwrap();
        assert!(load_allowlist(dir.path()).is_empty());
        std::fs::remove_dir_all(&allowlist_path).unwrap();

        // Oversize regular file (> MAX_PHONE_ALLOWLIST_BYTES) returns empty set.
        let mut huge = String::from(r#"{"allowedDeviceIds":["dev-1"]}"#);
        huge.push_str(&" ".repeat(MAX_PHONE_ALLOWLIST_BYTES + 16));
        std::fs::write(&allowlist_path, huge).unwrap();
        assert!(load_allowlist(dir.path()).is_empty());
        std::fs::remove_file(&allowlist_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let external = dir.path().join("external.json");
            std::fs::write(&external, r#"{"allowedDeviceIds":["dev-secret"]}"#).unwrap();
            symlink(&external, &allowlist_path).unwrap();
            assert!(
                load_allowlist(dir.path()).is_empty(),
                "load_allowlist must reject symlinks via O_NOFOLLOW"
            );
        }
    }

    #[tokio::test]
    async fn prune_frames_skips_symlinks_and_subdirectories() {
        let dir = tempfile::tempdir().unwrap();
        let session_dir = dir.path().join("frames");
        tokio::fs::create_dir_all(&session_dir).await.unwrap();

        let subdir = session_dir.join("0000000000000-subdir");
        tokio::fs::create_dir_all(&subdir).await.unwrap();

        #[cfg(unix)]
        let (target_file, link_path) = {
            let target = dir.path().join("outside-target.jpg");
            tokio::fs::write(&target, b"keep").await.unwrap();
            let link = session_dir.join("0000000000000-link-720x1600.jpg");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            (target, link)
        };

        for index in 1..=(PHONE_FRAME_RETENTION + 4) {
            let path = session_dir.join(format!("{index:013}-snap-720x1600.jpg"));
            tokio::fs::write(&path, b"x").await.unwrap();
        }

        prune_frames(&session_dir).await;

        assert!(
            subdir.is_dir(),
            "prune_frames must never remove directories"
        );
        #[cfg(unix)]
        {
            assert!(
                std::fs::symlink_metadata(&link_path).is_ok(),
                "prune_frames must never unlink symlinks"
            );
            assert_eq!(tokio::fs::read(&target_file).await.unwrap(), b"keep");
        }

        let mut regular_frames = Vec::new();
        let mut entries = tokio::fs::read_dir(&session_dir).await.unwrap();
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry
                .file_type()
                .await
                .ok()
                .is_some_and(|ft| !ft.is_symlink() && ft.is_file())
            {
                regular_frames.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        regular_frames.sort();
        assert_eq!(regular_frames.len(), PHONE_FRAME_RETENTION);
        assert!(regular_frames[0].starts_with("0000000000005"));

        // Verify scan cap bounds how many entries are inspected in one pass.
        let capped_dir = dir.path().join("capped-frames");
        tokio::fs::create_dir_all(&capped_dir).await.unwrap();
        let total = PHONE_FRAME_RETENTION + 10;
        let scan_cap = PHONE_FRAME_RETENTION + 2;
        for index in 0..total {
            let path = capped_dir.join(format!("{index:013}-snap-720x1600.jpg"));
            tokio::fs::write(&path, b"x").await.unwrap();
        }
        prune_frames_with_scan_limit(&capped_dir, scan_cap).await;
        let mut remaining = 0usize;
        let mut entries = tokio::fs::read_dir(&capped_dir).await.unwrap();
        while let Ok(Some(_)) = entries.next_entry().await {
            remaining += 1;
        }
        assert_eq!(
            remaining,
            total - (scan_cap - PHONE_FRAME_RETENTION),
            "prune_frames_with_scan_limit must stop scanning after max_scan_entries"
        );
    }

    #[tokio::test]
    async fn phone_runtime_recovers_from_poisoned_readiness_allowlist_and_recent_steps_mutexes() {
        use crate::DesktopRuntimeFacade as _;

        let dir = tempfile::tempdir().unwrap();
        let runtime =
            crate::DesktopRuntime::start(crate::DesktopRuntimeConfig::isolated_test(dir.path()))
                .await
                .expect("start runtime");
        let phone = runtime.phone();

        // Poison allowlist, readiness, and recent_steps mutexes.
        let allowlist = Arc::clone(&phone.allowlist);
        let _ = std::thread::spawn(move || {
            let mut guard = allowlist.lock().unwrap();
            guard.insert("dev-before-poison".to_string());
            panic!("intentional allowlist poison");
        })
        .join();
        assert!(phone.allowlist.is_poisoned());

        let readiness = Arc::clone(&phone.readiness);
        let _ = std::thread::spawn(move || {
            let mut guard = readiness.lock().unwrap();
            guard.insert(
                "dev-1".to_string(),
                CachedPhoneReadiness {
                    ready: true,
                    epoch: 42,
                    ..CachedPhoneReadiness::default()
                },
            );
            panic!("intentional readiness poison");
        })
        .join();
        assert!(phone.readiness.is_poisoned());

        let recent_steps = Arc::clone(&phone.recent_steps);
        let _ = std::thread::spawn(move || {
            let mut guard = recent_steps.lock().unwrap();
            guard.push(PhoneStepSummary {
                at_ms: 1,
                device_id: "dev-1".to_string(),
                kind: "phone.observed".to_string(),
                summary: "before poison".to_string(),
            });
            panic!("intentional recent_steps poison");
        })
        .join();
        assert!(phone.recent_steps.is_poisoned());

        assert!(phone.is_device_allowed("dev-before-poison"));
        phone
            .set_device_allowed("dev-after-poison", true)
            .expect("set_device_allowed should recover from poisoned allowlist mutex");
        assert!(phone.is_device_allowed("dev-after-poison"));

        phone.clear_cached_control_state("dev-1");
        assert_eq!(phone.recent_steps().len(), 1);
        assert_eq!(phone.recent_steps()[0].summary, "before poison");

        let _ = phone.device_summaries();
        runtime.shutdown().await.expect("shutdown runtime");
    }
}
