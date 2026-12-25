//! Transport-neutral MCP handler and session token helpers for `vibex-phone`.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};

use crate::driver::PhoneDriver;
use crate::error::{PhoneError, PhoneResult, codes};
use crate::policy::{PhonePolicy, fence_phone_screen_data};
use crate::tools;
use crate::types::{
    PhoneActRequest, PhoneActionKind, PhoneAppAccessMode, PhoneDeviceInfo, PhoneHandoffDirection,
    PhoneHandoffRequest, PhoneLaunchAppRequest, PhoneListAppsRequest, PhoneObserveRequest,
    PhonePresentToUserRequest, PhoneSessionEndRequest, PhoneTakeUserAppRequest,
};

/// Stable id of the built-in phone virtual-screen MCP server.
pub use vibex_core::PHONE_MCP_SERVER_ID;

/// Prefix of the bearer token authenticating one Agent session against the
/// runtime's phone MCP endpoint. Distinct from `btok` and `ctok`.
pub use vibex_core::PHONE_MCP_TOKEN_PREFIX;

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

/// Mints a session-scoped bearer token for `vibex-phone`.
pub fn issue_session_token(global_secret: &str, session_id: &str) -> String {
    vibex_core::phone_mcp_session_token(global_secret, session_id)
}

/// Verifies a `vibex-phone` bearer token and returns the authenticated session id.
pub fn verify_session_token(global_secret: &str, token: &str) -> Option<String> {
    vibex_core::verify_phone_mcp_session_token(global_secret, token)
}

/// Context resolved from an MCP bearer token.
#[derive(Debug, Clone)]
pub struct PhoneMcpSession {
    pub agent_session_id: String,
    pub workspace_id: Option<String>,
    pub agent_label: String,
}

/// Approval request raised before first launch of an Android app in a session.
#[derive(Debug, Clone)]
pub struct PhoneApprovalRequest {
    pub device_id: String,
    pub device_name: String,
    pub package_name: String,
    pub app_label: Option<String>,
    pub user_id: i32,
}

/// Human decision returned by `PhoneMcpHost::request_permission`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhonePermissionDecision {
    ApproveOnce,
    AllowForSession,
    Deny,
}

/// Runtime hooks supplied by `DesktopRuntime` (or a test harness).
#[async_trait]
pub trait PhoneMcpHost: Send + Sync + 'static {
    async fn resolve_token(&self, token: &str) -> Option<PhoneMcpSession>;

    async fn request_permission(
        &self,
        session: &PhoneMcpSession,
        request: &PhoneApprovalRequest,
    ) -> PhonePermissionDecision;

    /// Optional callback for timeline / UI observation & step notifications.
    async fn report_event(&self, _session: &PhoneMcpSession, _kind: &str, _payload: Value) {}

    /// Persists one observed frame so a client can render it beside the step
    /// that produced it. Returns a stable reference (a local path or a URL)
    /// that the timeline marker carries back to the UI.
    async fn record_frame(
        &self,
        _session: &PhoneMcpSession,
        _device_id: &str,
        _snapshot_id: &str,
        _frame: &crate::types::PhoneScreenshotFrame,
        _width: u32,
        _height: u32,
    ) -> Option<String> {
        None
    }

    /// The frame the Agent last observed on `device_id`, if the runtime kept it.
    async fn last_frame(&self, _device_id: &str) -> Option<(String, u32, u32)> {
        None
    }
}

/// Transport-neutral JSON-RPC MCP handler for `vibex-phone`.
pub struct PhoneMcpHandler {
    driver: Arc<dyn PhoneDriver>,
    policy: Arc<PhonePolicy>,
    host: Option<Arc<dyn PhoneMcpHost>>,
}

impl std::fmt::Debug for PhoneMcpHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneMcpHandler")
            .field("has_host", &self.host.is_some())
            .finish()
    }
}

impl PhoneMcpHandler {
    pub fn new(driver: Arc<dyn PhoneDriver>, policy: Arc<PhonePolicy>) -> Self {
        Self {
            driver,
            policy,
            host: None,
        }
    }

    pub fn with_host(mut self, host: Arc<dyn PhoneMcpHost>) -> Self {
        self.host = Some(host);
        self
    }

    pub fn policy(&self) -> &Arc<PhonePolicy> {
        &self.policy
    }

    pub fn driver(&self) -> &Arc<dyn PhoneDriver> {
        &self.driver
    }

    /// Handles one JSON-RPC message; returns `None` for notifications.
    pub async fn handle_message(&self, session: &PhoneMcpSession, message: Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => self.initialize(&params),
            "ping" => json!({}),
            "tools/list" => tools::tools_list_payload(),
            "tools/call" => self.call_tool(session, &params).await,
            other => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("`{other}` is not supported by the phone MCP server"),
                    }
                }));
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn initialize(&self, params: &Value) -> Value {
        let protocol_version = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_PROTOCOL_VERSION);
        json!({
            "protocolVersion": protocol_version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": {
                "name": PHONE_MCP_SERVER_ID,
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": tools::initialize_instructions(),
        })
    }

    async fn call_tool(&self, session: &PhoneMcpSession, params: &Value) -> Value {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let args = vibex_core::normalize_mcp_tool_arguments(params.get("arguments"));
        let outcome = match name {
            "phone_list_devices" => self.tool_list_devices().await,
            "phone_status" => self.tool_status(&args).await,
            "phone_list_apps" => self.tool_list_apps(&args).await,
            "phone_launch_app" => self.tool_launch_app(session, &args).await,
            "phone_take_user_app" => self.tool_take_user_app(session, &args).await,
            "phone_present_to_user" => self.tool_present_to_user(session, &args).await,
            "phone_observe" => self.tool_observe(session, &args).await,
            "phone_act" => self.tool_act(session, &args).await,
            "phone_handoff" => self.tool_handoff(session, &args).await,
            "phone_ocr_status" => self.tool_ocr_status(session, &args).await,
            "phone_session_end" => self.tool_session_end(session, &args).await,
            "" => Err(PhoneError::invalid_argument("`name` is required")),
            other => Err(PhoneError::invalid_argument(format!(
                "unknown phone tool `{other}`"
            ))),
        };
        match outcome {
            Ok(value) => value,
            Err(err) => error_tool_result(&err),
        }
    }

    async fn resolve_target_device(&self, args: &Value) -> PhoneResult<PhoneDeviceInfo> {
        let devices = self.driver.list_devices().await?;
        if let Some(requested_id) = args
            .get("device_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let device = devices
                .into_iter()
                .find(|d| d.device_id == requested_id)
                .ok_or_else(|| {
                    PhoneError::new(
                        codes::DEVICE_NOT_FOUND,
                        format!("paired device '{requested_id}' not found"),
                    )
                })?;
            return ensure_device_controllable(device);
        }

        let candidates: Vec<_> = devices
            .into_iter()
            .filter(|d| d.online && d.vscreen_supported && d.allowed_on_desktop)
            .collect();
        match candidates.len() {
            0 => Err(PhoneError::new(
                codes::DEVICE_OFFLINE,
                "no online paired Android device is ready for virtual-screen control",
            )
            .with_hint(
                "Call phone_list_devices to inspect paired devices and ask the user to enable virtual-screen control.",
            )),
            1 => ensure_device_controllable(candidates.into_iter().next().unwrap()),
            _ => Err(PhoneError::invalid_argument(
                "multiple ready Android devices are online; specify `device_id` from phone_list_devices",
            )),
        }
    }

    async fn tool_list_devices(&self) -> PhoneResult<Value> {
        let mut devices = self.driver.list_devices().await?;
        for device in &mut devices {
            device.active_session_id = self.policy.active_owner(&device.device_id);
        }
        let summary = serde_json::to_string_pretty(&json!({ "devices": devices }))
            .unwrap_or_else(|_| "{}".to_string());
        Ok(text_tool_result(summary))
    }

    async fn tool_status(&self, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        let status = self.driver.status(&device.device_id).await?;
        let active_owner = self.policy.active_owner(&device.device_id);
        let payload = json!({
            "device_id": device.device_id,
            "device_name": device.display_name,
            "active_session_id": active_owner,
            "status": status,
        });
        Ok(text_tool_result(
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string()),
        ))
    }

    async fn tool_list_apps(&self, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        let request = PhoneListAppsRequest {
            query: args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| s.to_string()),
            include_system: args
                .get("include_system")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let mut apps = self.driver.list_apps(&device.device_id, request).await?;
        for app in &mut apps {
            if app.blocked {
                app.access_mode = PhoneAppAccessMode::Blocked;
            }
            // Mirror phone-side user overrides before evaluating PC policy so an
            // explicit user allow/read-only decision on the phone is honored
            // (except for Vibex itself or explicit PC blocks).
            if app.policy_overridden {
                self.policy
                    .remember_package_policy_override(&app.package_name, app.access_mode);
            }
            if let Err(err) = self.policy.check_package_allowed(&app.package_name) {
                app.blocked = true;
                app.access_mode = PhoneAppAccessMode::Blocked;
                if app.block_reason.is_none() {
                    app.block_reason = Some(err.code);
                }
            } else if app.access_mode == PhoneAppAccessMode::Blocked {
                app.blocked = true;
            }
            // Mirror the effective decision so later launch/act checks enforce it.
            self.policy
                .remember_package_access_mode(&app.package_name, app.access_mode);
        }
        let payload = json!({
            "device_id": device.device_id,
            "device_name": device.display_name,
            "apps": apps,
        });
        Ok(text_tool_result(
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string()),
        ))
    }

    async fn tool_launch_app(&self, session: &PhoneMcpSession, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        let package_name = args
            .get("package_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| PhoneError::invalid_argument("`package_name` is required"))?
            .to_string();
        if !crate::policy::is_valid_android_package_name(&package_name) {
            return Err(PhoneError::invalid_argument(format!(
                "invalid Android `package_name`: '{package_name}'"
            )));
        }
        self.policy.check_package_allowed(&package_name)?;
        self.policy.check_package_launch_allowed(&package_name)?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;

        let user_id = args.get("user_id").and_then(Value::as_i64).unwrap_or(0) as i32;
        let mute_audio = args
            .get("mute_audio")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        // First launch of a package in this session asks the user for consent.
        if !self.policy.is_package_approved(
            &device.device_id,
            &session.agent_session_id,
            &package_name,
        ) && let Some(host) = self.host.as_ref()
        {
            let approval = PhoneApprovalRequest {
                device_id: device.device_id.clone(),
                device_name: device.display_name.clone(),
                package_name: package_name.clone(),
                app_label: None,
                user_id,
            };
            match host.request_permission(session, &approval).await {
                PhonePermissionDecision::Deny => {
                    return Err(PhoneError::permission_denied(
                        "The user denied launching this Android app. Do not retry; ask the user how to proceed.",
                    ));
                }
                PhonePermissionDecision::ApproveOnce => {}
                PhonePermissionDecision::AllowForSession => {
                    self.policy.remember_package_approval(
                        &device.device_id,
                        &session.agent_session_id,
                        &package_name,
                    );
                }
            }
        }

        let launched = self
            .driver
            .launch_app(
                &device.device_id,
                PhoneLaunchAppRequest {
                    package_name: package_name.clone(),
                    user_id,
                    mute_audio,
                    session_id: session.agent_session_id.clone(),
                },
            )
            .await?;

        self.policy.update_after_launch(
            &device.device_id,
            &session.agent_session_id,
            launched.epoch,
            &launched.foreground_package,
            None,
        );
        self.policy
            .reset_loop_guard(&session.agent_session_id, &device.device_id);

        if let Some(host) = self.host.as_ref() {
            host.report_event(
                session,
                "phone.launched",
                json!({
                    "device_id": device.device_id,
                    "device_name": device.display_name,
                    "package_name": launched.foreground_package,
                    "display_id": launched.display_id,
                    "epoch": launched.epoch,
                }),
            )
            .await;
        }

        Ok(text_tool_result(
            serde_json::to_string_pretty(&json!({
                "device_id": device.device_id,
                "device_name": device.display_name,
                "launched": launched,
            }))
            .unwrap_or_else(|_| "{}".to_string()),
        ))
    }

    async fn tool_take_user_app(
        &self,
        session: &PhoneMcpSession,
        args: &Value,
    ) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;
        let mute_audio = args
            .get("mute_audio")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let taken = self
            .driver
            .take_user_app(
                &device.device_id,
                PhoneTakeUserAppRequest {
                    mute_audio,
                    session_id: session.agent_session_id.clone(),
                },
            )
            .await?;

        self.policy.update_after_launch(
            &device.device_id,
            &session.agent_session_id,
            taken.epoch,
            &taken.foreground_package,
            taken.app_label.clone(),
        );
        self.policy
            .reset_loop_guard(&session.agent_session_id, &device.device_id);

        if let Some(host) = self.host.as_ref() {
            host.report_event(
                session,
                "phone.taken_user_app",
                json!({
                    "device_id": device.device_id,
                    "device_name": device.display_name,
                    "package_name": taken.foreground_package,
                    "app_label": taken.app_label,
                    "display_id": taken.display_id,
                    "epoch": taken.epoch,
                    "moved_existing_task": taken.moved_existing_task,
                    "fell_back_to_launch": taken.fell_back_to_launch,
                }),
            )
            .await;
        }

        Ok(text_tool_result(
            serde_json::to_string_pretty(&json!({
                "device_id": device.device_id,
                "device_name": device.display_name,
                "taken": taken,
            }))
            .unwrap_or_else(|_| "{}".to_string()),
        ))
    }

    async fn tool_present_to_user(
        &self,
        session: &PhoneMcpSession,
        args: &Value,
    ) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;
        let restore_audio = args
            .get("restore_audio")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let park_display = args
            .get("park_display")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let result = self
            .driver
            .present_to_user(
                &device.device_id,
                PhonePresentToUserRequest {
                    restore_audio,
                    park_display,
                },
            )
            .await?;

        if result.parked {
            self.policy
                .release_lease(&device.device_id, Some(&session.agent_session_id));
        } else {
            self.policy.update_control_state_from_event(
                &device.device_id,
                result.control_state,
                (result.epoch > 0).then_some(result.epoch),
            );
        }
        self.policy
            .reset_loop_guard(&session.agent_session_id, &device.device_id);

        if let Some(host) = self.host.as_ref() {
            host.report_event(
                session,
                "phone.presented_to_user",
                json!({
                    "device_id": device.device_id,
                    "device_name": device.display_name,
                    "package_name": result.package_name,
                    "moved_to_main": result.moved_to_main,
                    "parked": result.parked,
                    "control_state": result.control_state.as_str(),
                }),
            )
            .await;
        }

        Ok(text_tool_result(
            serde_json::to_string_pretty(&json!({
                "device_id": device.device_id,
                "device_name": device.display_name,
                "presented": result,
            }))
            .unwrap_or_else(|_| "{}".to_string()),
        ))
    }

    async fn tool_observe(&self, session: &PhoneMcpSession, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;
        let request = PhoneObserveRequest {
            include_screenshot: args
                .get("include_screenshot")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            include_a11y_tree: args
                .get("include_a11y_tree")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            max_width: args
                .get("max_width")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(320, 1440) as u32)
                .unwrap_or(720),
            jpeg_quality: args
                .get("jpeg_quality")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(30, 95) as u8)
                .unwrap_or(70),
            wait_stable_ms: args
                .get("wait_stable_ms")
                .and_then(Value::as_u64)
                .map(|v| v.min(1500) as u32)
                .unwrap_or(350),
        };

        let obs = self.driver.observe(&device.device_id, request).await?;
        self.policy.update_after_observe(
            &device.device_id,
            &session.agent_session_id,
            obs.epoch,
            obs.foreground_package.clone(),
            &obs.nodes,
        );
        self.policy.update_display_size(
            &device.device_id,
            &session.agent_session_id,
            obs.width,
            obs.height,
        );
        self.policy
            .reset_loop_guard(&session.agent_session_id, &device.device_id);

        let fenced = fence_phone_screen_data(
            obs.foreground_package.as_deref(),
            obs.foreground_activity.as_deref(),
            obs.width,
            obs.height,
            obs.rotation,
            &obs.nodes,
        );
        let mut lock_meta = String::new();
        if let Some(screen_on) = obs.screen_on {
            lock_meta.push_str(&format!(" screen_on={screen_on}"));
        }
        if let Some(device_locked) = obs.device_locked {
            lock_meta.push_str(&format!(" device_locked={device_locked}"));
        }
        let summary_text = format!(
            "device={} ({}) snapshot={} epoch={}{}\n{}",
            device.display_name, device.device_id, obs.snapshot_id, obs.epoch, lock_meta, fenced
        );
        let mut text = summary_text;
        if let Some(frame) = &obs.screenshot
            && let Some(host) = self.host.as_ref()
            && let Some(reference) = host
                .record_frame(
                    session,
                    &device.device_id,
                    &obs.snapshot_id,
                    frame,
                    obs.width,
                    obs.height,
                )
                .await
        {
            // A single machine-readable line the timeline reads to draw the
            // frame. It leads the text so a bounded output summary keeps it;
            // the rest stays the Agent's own observation.
            text = format!(
                "[phone-frame] ref={} width={} height={}\n{}",
                reference, obs.width, obs.height, text
            );
        }
        let mut content = vec![json!({ "type": "text", "text": text })];
        if let Some(frame) = &obs.screenshot {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&frame.bytes);
            content.push(json!({
                "type": "image",
                "data": b64,
                "mimeType": frame.mime_type,
            }));
        }

        if let Some(host) = self.host.as_ref() {
            host.report_event(
                session,
                "phone.observed",
                json!({
                    "device_id": device.device_id,
                    "device_name": device.display_name,
                    "snapshot_id": obs.snapshot_id,
                    "epoch": obs.epoch,
                    "foreground_package": obs.foreground_package,
                    "node_count": obs.nodes.len(),
                    "has_screenshot": obs.screenshot.is_some(),
                    "screen_on": obs.screen_on,
                    "device_locked": obs.device_locked,
                }),
            )
            .await;
        }

        Ok(json!({ "content": content, "isError": false }))
    }

    async fn tool_act(&self, session: &PhoneMcpSession, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;
        let action: PhoneActionKind = args
            .get("action")
            .cloned()
            .ok_or_else(|| PhoneError::invalid_argument("`action` is required"))
            .and_then(|v| {
                serde_json::from_value(v)
                    .map_err(|_| PhoneError::invalid_argument("invalid `action` value"))
            })?;

        let expected_epoch = args
            .get("expected_epoch")
            .and_then(Value::as_u64)
            .or_else(|| {
                self.policy
                    .current_epoch(&device.device_id, &session.agent_session_id)
            })
            .unwrap_or(0);
        if expected_epoch == 0 && action != PhoneActionKind::Wait {
            return Err(PhoneError::new(
                codes::DISPLAY_NOT_ACTIVE,
                "no active virtual display epoch; call phone_launch_app or phone_observe first",
            ));
        }

        let mut action_params = serde_json::Map::new();
        // Resolve `node_id` against the latest observation when provided.
        if let Some(node_id_val) = args.get("node_id").filter(|val| !val.is_null()) {
            let node_id = node_id_val
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| {
                    PhoneError::invalid_argument("`node_id` must be a non-negative 32-bit integer")
                })?;
            let (cx, cy) = self
                .policy
                .resolve_node_center(&device.device_id, &session.agent_session_id, node_id)
                .ok_or_else(|| {
                    PhoneError::invalid_argument(format!(
                        "node_id {node_id} not found in latest phone_observe snapshot"
                    ))
                    .with_hint("Call phone_observe to refresh UI node coordinates.")
                })?;
            action_params.insert("node_id".to_string(), json!(node_id));
            action_params.insert("x".to_string(), json!(cx));
            action_params.insert("y".to_string(), json!(cy));
        }

        for key in [
            "x",
            "y",
            "x2",
            "y2",
            "duration_ms",
            "direction",
            "text",
            "key",
            "require_strong_confirm",
            "confirm_reason",
        ] {
            if let Some(val) = args.get(key) {
                action_params.insert(key.to_string(), val.clone());
            }
        }
        let params_value = Value::Object(action_params);
        validate_act_params(action, &params_value)?;

        // The phone may have marked the running app read-only or blocked after
        // the Agent last listed apps; refuse to drive it.
        if action != PhoneActionKind::Wait
            && let Some(pkg) = self
                .policy
                .current_foreground_package(&device.device_id, &session.agent_session_id)
        {
            self.policy.check_package_action_allowed(&pkg)?;
        }

        self.policy.check_loop_guard(
            &session.agent_session_id,
            &device.device_id,
            action,
            &params_value,
        )?;

        let verify_after_ms = args
            .get("verify_after_ms")
            .and_then(Value::as_u64)
            .map(|v| v.min(2_000) as u32)
            .unwrap_or(250);

        let result = self
            .driver
            .act(
                &device.device_id,
                PhoneActRequest {
                    expected_epoch,
                    action,
                    params: params_value.clone(),
                    verify_after_ms,
                },
            )
            .await;

        match result {
            Ok(outcome) => {
                self.policy.record_action_outcome(
                    &session.agent_session_id,
                    &device.device_id,
                    action,
                    &params_value,
                    outcome.ok,
                );
                if outcome.opened_elsewhere {
                    self.policy.update_control_state_from_event(
                        &device.device_id,
                        crate::types::PhoneControlState::UserTakeover,
                        Some(outcome.epoch),
                    );
                }
                if let Some(host) = self.host.as_ref() {
                    host.report_event(
                        session,
                        "phone.acted",
                        json!({
                            "device_id": device.device_id,
                            "device_name": device.display_name,
                            "action": action.as_str(),
                            "via": outcome.via,
                            "epoch": outcome.epoch,
                            "foreground_package": outcome.foreground_package,
                            "opened_elsewhere": outcome.opened_elsewhere,
                            "opened_elsewhere_package": outcome.opened_elsewhere_package,
                            "strong_confirmed": outcome.strong_confirmed,
                        }),
                    )
                    .await;
                }
                let mut text = serde_json::to_string_pretty(&json!({
                    "device_id": device.device_id,
                    "result": outcome,
                }))
                .unwrap_or_else(|_| "{}".to_string());
                // An action is only legible against the frame it ran on, so the
                // row carries both the frame and the point it touched.
                if let Some(host) = self.host.as_ref()
                    && let Some((reference, width, height)) =
                        host.last_frame(&device.device_id).await
                    && let Some(marker) =
                        act_marker(action, &params_value, &reference, width, height)
                {
                    text = format!("{marker}\n{text}");
                }
                Ok(text_tool_result(text))
            }
            Err(err) => {
                // Do not trip LoopGuard on user-initiated or policy-enforced pauses.
                let bypass_loop_guard = matches!(
                    err.code.as_str(),
                    codes::USER_STOPPED
                        | codes::USER_TAKEOVER
                        | codes::STRONG_CONFIRM_DENIED
                        | codes::APP_READ_ONLY
                        | codes::OPENED_ELSEWHERE
                );
                if !bypass_loop_guard {
                    self.policy.record_action_outcome(
                        &session.agent_session_id,
                        &device.device_id,
                        action,
                        &params_value,
                        false,
                    );
                }
                Err(err)
            }
        }
    }

    async fn tool_handoff(&self, session: &PhoneMcpSession, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;
        let direction: PhoneHandoffDirection = args
            .get("direction")
            .cloned()
            .ok_or_else(|| {
                PhoneError::invalid_argument("`direction` is required (`to_user` or `from_user`)")
            })
            .and_then(|v| {
                serde_json::from_value(v).map_err(|_| {
                    PhoneError::invalid_argument("`direction` must be `to_user` or `from_user`")
                })
            })?;
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| PhoneError::invalid_argument("`reason` is required for phone_handoff"))?
            .to_string();
        let move_to_main = args
            .get("move_to_main")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let result = self
            .driver
            .handoff(
                &device.device_id,
                PhoneHandoffRequest {
                    direction,
                    reason: reason.clone(),
                    move_to_main,
                },
            )
            .await?;

        self.policy.update_control_state_from_event(
            &device.device_id,
            result.control_state,
            (result.epoch > 0).then_some(result.epoch),
        );
        self.policy
            .reset_loop_guard(&session.agent_session_id, &device.device_id);

        if let Some(host) = self.host.as_ref() {
            host.report_event(
                session,
                "phone.handoff",
                json!({
                    "device_id": device.device_id,
                    "device_name": device.display_name,
                    "direction": direction.as_str(),
                    "reason": reason,
                    "control_state": result.control_state.as_str(),
                    "moved_to_main": result.moved_to_main,
                    "returned_to_virtual": result.returned_to_virtual,
                }),
            )
            .await;
        }

        Ok(text_tool_result(
            serde_json::to_string_pretty(&json!({
                "device_id": device.device_id,
                "device_name": device.display_name,
                "handoff": result,
            }))
            .unwrap_or_else(|_| "{}".to_string()),
        ))
    }

    /// Reports whether on-device text recognition can run on a phone.
    ///
    /// A capability question, not a control action: it holds no lease and
    /// changes nothing, so an Agent can ask it before deciding whether a screen
    /// it cannot read is worth another approach.
    async fn tool_ocr_status(&self, session: &PhoneMcpSession, args: &Value) -> PhoneResult<Value> {
        let device = self.resolve_target_device(args).await?;
        self.policy.ensure_lease(
            &device.device_id,
            &device.display_name,
            &session.agent_session_id,
        )?;
        let status = self.driver.ocr_status(&device.device_id).await?;
        Ok(serde_json::to_value(status).unwrap_or(Value::Null))
    }

    async fn tool_session_end(
        &self,
        session: &PhoneMcpSession,
        args: &Value,
    ) -> PhoneResult<Value> {
        let target_ids: Vec<String> = if let Some(id) = args
            .get("device_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            vec![id.to_string()]
        } else {
            let owned = self
                .policy
                .release_all_for_session(&session.agent_session_id);
            if owned.is_empty() {
                if let Ok(device) = self.resolve_target_device(args).await {
                    vec![device.device_id]
                } else {
                    Vec::new()
                }
            } else {
                owned
            }
        };

        let request = PhoneSessionEndRequest {
            close_display: args
                .get("close_display")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            restore_audio: args
                .get("restore_audio")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        };

        let mut results = Vec::new();
        for device_id in target_ids {
            self.policy
                .release_lease(&device_id, Some(&session.agent_session_id));
            match self.driver.session_end(&device_id, request.clone()).await {
                Ok(res) => results.push(json!({ "device_id": device_id, "ended": res })),
                Err(err) => results.push(json!({
                    "device_id": device_id,
                    "error": { "code": err.code, "message": err.message },
                })),
            }
        }

        if let Some(host) = self.host.as_ref() {
            host.report_event(
                session,
                "phone.session_ended",
                json!({ "results": results }),
            )
            .await;
        }

        Ok(text_tool_result(
            serde_json::to_string_pretty(&json!({ "released": results }))
                .unwrap_or_else(|_| "{}".to_string()),
        ))
    }
}

fn ensure_device_controllable(device: PhoneDeviceInfo) -> PhoneResult<PhoneDeviceInfo> {
    if !device.online {
        return Err(PhoneError::new(
            codes::DEVICE_OFFLINE,
            format!("device '{}' is currently offline", device.display_name),
        ));
    }
    if !device.allowed_on_desktop {
        return Err(PhoneError::new(
            codes::DISABLED_BY_USER,
            format!(
                "agent phone control is disabled for '{}' in Desktop settings",
                device.display_name
            ),
        ));
    }
    if !device.vscreen_supported {
        return Err(PhoneError::new(
            codes::PRIVILEGE_UNAVAILABLE,
            format!(
                "device '{}' has not advertised android_vscreen.v1 capability",
                device.display_name
            ),
        ));
    }
    Ok(device)
}

/// The gesture an action drove, as the line a timeline places on its frame.
fn act_marker(
    action: PhoneActionKind,
    params: &Value,
    reference: &str,
    width: u32,
    height: u32,
) -> Option<String> {
    let number = |key: &str| params.get(key).and_then(Value::as_i64);
    let head = format!("[phone-frame] ref={reference} width={width} height={height}");
    let marker = match action {
        PhoneActionKind::Tap | PhoneActionKind::LongPress => format!(
            "{head} kind={} x={} y={}",
            action.as_str(),
            number("x")?,
            number("y")?
        ),
        PhoneActionKind::Swipe | PhoneActionKind::Scroll => format!(
            "{head} kind={} x={} y={} x2={} y2={}",
            action.as_str(),
            number("x")?,
            number("y")?,
            number("x2")?,
            number("y2")?
        ),
        PhoneActionKind::Key => format!(
            "{head} kind=key key={}",
            params.get("key").and_then(Value::as_str).unwrap_or("")
        ),
        PhoneActionKind::TypeText | PhoneActionKind::Wait => return None,
    };
    Some(marker)
}

fn validate_act_params(action: PhoneActionKind, params: &Value) -> PhoneResult<()> {
    match action {
        PhoneActionKind::Tap | PhoneActionKind::LongPress => {
            if params.get("x").and_then(Value::as_i64).is_none()
                || params.get("y").and_then(Value::as_i64).is_none()
            {
                return Err(PhoneError::invalid_argument(
                    "tap/long_press requires `node_id` or (`x`, `y`)",
                ));
            }
        }
        PhoneActionKind::Swipe => {
            for key in ["x", "y", "x2", "y2"] {
                if params.get(key).and_then(Value::as_i64).is_none() {
                    return Err(PhoneError::invalid_argument(format!(
                        "swipe requires `{key}`"
                    )));
                }
            }
        }
        PhoneActionKind::TypeText => {
            if params
                .get("text")
                .and_then(Value::as_str)
                .is_none_or(|s| s.is_empty())
            {
                return Err(PhoneError::invalid_argument(
                    "type_text requires non-empty `text`",
                ));
            }
        }
        PhoneActionKind::Key => {
            let valid = matches!(
                params.get("key").and_then(Value::as_str),
                Some("back" | "home" | "enter" | "recents" | "escape")
            );
            if !valid {
                return Err(PhoneError::invalid_argument(
                    "key requires `key` in {back, home, enter, recents, escape}",
                ));
            }
        }
        PhoneActionKind::Scroll => {
            let valid = matches!(
                params.get("direction").and_then(Value::as_str),
                Some("up" | "down" | "left" | "right")
            );
            if !valid {
                return Err(PhoneError::invalid_argument(
                    "scroll requires `direction` in {up, down, left, right}",
                ));
            }
        }
        PhoneActionKind::Wait => {}
    }
    Ok(())
}

fn text_tool_result(text: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    })
}

fn error_tool_result(error: &PhoneError) -> Value {
    let mut text = error.message.clone();
    if let Some(hint) = &error.recovery_hint {
        text.push_str(&format!("\nHint: {hint}"));
    }
    text.push_str(&format!("\nCode: {}", error.code));
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::MockPhoneDriver;
    use crate::types::PhoneControlState;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestHost {
        decision: PhonePermissionDecision,
        prompts: AtomicUsize,
    }

    #[async_trait]
    impl PhoneMcpHost for TestHost {
        async fn resolve_token(&self, _token: &str) -> Option<PhoneMcpSession> {
            None
        }

        async fn request_permission(
            &self,
            _session: &PhoneMcpSession,
            _request: &PhoneApprovalRequest,
        ) -> PhonePermissionDecision {
            self.prompts.fetch_add(1, Ordering::SeqCst);
            self.decision
        }
    }

    /// A host that keeps the frame it is handed, so the marker can be asserted.
    #[derive(Default)]
    struct FrameHost {
        frames: AtomicUsize,
    }

    #[async_trait]
    impl PhoneMcpHost for FrameHost {
        async fn resolve_token(&self, _token: &str) -> Option<PhoneMcpSession> {
            None
        }

        async fn request_permission(
            &self,
            _session: &PhoneMcpSession,
            _request: &PhoneApprovalRequest,
        ) -> PhonePermissionDecision {
            PhonePermissionDecision::AllowForSession
        }

        async fn record_frame(
            &self,
            _session: &PhoneMcpSession,
            _device_id: &str,
            _snapshot_id: &str,
            _frame: &crate::types::PhoneScreenshotFrame,
            _width: u32,
            _height: u32,
        ) -> Option<String> {
            self.frames.fetch_add(1, Ordering::SeqCst);
            Some("/tmp/vibex-frame.jpg".to_string())
        }

        async fn last_frame(&self, _device_id: &str) -> Option<(String, u32, u32)> {
            Some(("/tmp/vibex-frame.jpg".to_string(), 1080, 2400))
        }
    }

    fn session(id: &str) -> PhoneMcpSession {
        PhoneMcpSession {
            agent_session_id: id.to_string(),
            workspace_id: None,
            agent_label: "TestAgent".to_string(),
        }
    }

    #[test]
    fn session_token_round_trip_and_isolation() {
        let token = issue_session_token("secret-key", "sess_123");
        assert!(token.starts_with("ptok_sess_123_"));
        assert_eq!(
            verify_session_token("secret-key", &token).as_deref(),
            Some("sess_123")
        );
        assert_eq!(verify_session_token("wrong-key", &token), None);
        assert_eq!(
            verify_session_token("secret-key", "ctok_sess_123_abc"),
            None
        );
    }

    #[tokio::test]
    async fn full_mvp_flow_with_fencing_approval_node_tap_and_release() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-1", "Pixel 9"));
        let policy = Arc::new(PhonePolicy::new());
        let host = Arc::new(TestHost {
            decision: PhonePermissionDecision::AllowForSession,
            prompts: AtomicUsize::new(0),
        });
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone()).with_host(host.clone());
        let s1 = session("agent-1");

        // 1. initialize & tools/list
        let init = handler
            .handle_message(
                &s1,
                json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            )
            .await
            .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], PHONE_MCP_SERVER_ID);

        let list = handler
            .handle_message(
                &s1,
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            )
            .await
            .unwrap();
        // Nine control/handoff tools plus take-user-app and present-to-user.
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 11);

        // 2. phone_list_devices & phone_list_apps marks Alipay/Vibex blocked and includes work profile
        let apps = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": "phone_list_apps", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        let apps_text = apps["result"]["content"][0]["text"].as_str().unwrap();
        assert!(apps_text.contains("com.example.notes"));
        assert!(apps_text.contains("APP_BLOCKED"));
        assert!(apps_text.contains("\"user_id\": 10"));
        assert!(apps_text.contains("Work"));

        // 3. Blocked app cannot be launched
        let blocked = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.eg.android.AlipayGphone" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(blocked["result"]["isError"], true);
        assert!(
            blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("APP_BLOCKED")
        );

        // 4. Launch allowed app -> prompts once, remembered for session
        let launch = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(launch["result"]["isError"], false);
        assert_eq!(host.prompts.load(Ordering::SeqCst), 1);

        // Second session cannot steal the leased device
        let s2 = session("agent-2");
        let conflict = handler
            .handle_message(
                &s2,
                json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(conflict["result"]["isError"], true);
        assert!(
            conflict["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("DEVICE_BUSY")
        );

        // 5. Observe returns fenced sanitized UI tree + JPEG image content block
        let obs = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": { "name": "phone_observe", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        assert_eq!(obs["result"]["isError"], false);
        let obs_text = obs["result"]["content"][0]["text"].as_str().unwrap();
        assert!(obs_text.contains("<screen-data>"));
        assert!(obs_text.contains("< /screen-data >")); // breakout neutralized
        assert!(!obs_text.contains('\u{202E}')); // BiDi char stripped
        assert_eq!(obs["result"]["content"][1]["type"], "image");
        assert_eq!(obs["result"]["content"][1]["mimeType"], "image/jpeg");

        // 6. Act by node_id resolves center (920, 2100)
        let act = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 8,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "tap", "node_id": 1 }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(act["result"]["isError"], false);
        let recorded = driver.recorded_actions();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].1.params["x"], 920);
        assert_eq!(recorded[0].1.params["y"], 2100);

        // 7. User emergency stop blocks subsequent actions
        driver.set_control_state("dev-1", PhoneControlState::UserStopped, true);
        let stopped = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 9,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "key", "key": "back" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(stopped["result"]["isError"], true);
        assert!(
            stopped["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("USER_STOPPED")
        );

        // 8. End session releases lease and parks device
        let end = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": { "name": "phone_session_end", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        assert_eq!(end["result"]["isError"], false);
        assert!(policy.active_leases().is_empty());
        assert_eq!(driver.ended_sessions(), vec!["dev-1".to_string()]);
    }

    #[tokio::test]
    async fn loop_guard_trips_after_repeated_failures_and_approval_deny_blocks_launch() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-2", "Xiaomi 14"));
        let policy = Arc::new(PhonePolicy::new());
        let deny_host = Arc::new(TestHost {
            decision: PhonePermissionDecision::Deny,
            prompts: AtomicUsize::new(0),
        });
        let deny_handler =
            PhoneMcpHandler::new(driver.clone(), policy.clone()).with_host(deny_host);
        let s1 = session("agent-deny");
        let denied = deny_handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        assert!(
            denied["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("PERMISSION_DENIED")
        );

        // Now test LoopGuard without approval host
        let policy2 = Arc::new(PhonePolicy::new());
        let handler = PhoneMcpHandler::new(driver.clone(), policy2);
        let s2 = session("agent-loop");
        handler
            .handle_message(
                &s2,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();

        driver.set_act_failure(
            "dev-2",
            Some(PhoneError::new(
                codes::INPUT_DROPPED_SCREEN_OFF,
                "screen off dropped touch",
            )),
        );

        for attempt in 0..3 {
            let res = handler
                .handle_message(
                    &s2,
                    json!({
                        "jsonrpc": "2.0",
                        "id": 10 + attempt,
                        "method": "tools/call",
                        "params": {
                            "name": "phone_act",
                            "arguments": { "action": "tap", "x": 100, "y": 200 }
                        }
                    }),
                )
                .await
                .unwrap();
            assert!(
                res["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("INPUT_DROPPED_SCREEN_OFF")
            );
        }

        // 4th identical attempt must be blocked locally by LoopGuard
        let tripped = handler
            .handle_message(
                &s2,
                json!({
                    "jsonrpc": "2.0",
                    "id": 99,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "tap", "x": 100, "y": 200 }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(tripped["result"]["isError"], true);
        assert!(
            tripped["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("LOOP_GUARD_TRIPPED")
        );
    }

    #[tokio::test]
    async fn observe_and_act_lead_their_results_with_a_frame_marker() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-5", "Pixel 8"));
        let policy = Arc::new(PhonePolicy::new());
        let host = Arc::new(FrameHost::default());
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone()).with_host(host.clone());
        let s1 = session("agent-frame");

        let launched = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(launched["result"]["isError"], false);

        let observed = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "phone_observe", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        let observed_text = observed["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            observed_text
                .starts_with("[phone-frame] ref=/tmp/vibex-frame.jpg width=1080 height=2400")
        );
        assert_eq!(host.frames.load(Ordering::SeqCst), 1);

        // The tap row carries the frame and the point it touched, so a timeline
        // can draw the gesture on the picture.
        let acted = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "tap", "x": 120, "y": 240 }
                    }
                }),
            )
            .await
            .unwrap();
        let acted_text = acted["result"]["content"][0]["text"].as_str().unwrap();
        assert!(acted_text.starts_with(
            "[phone-frame] ref=/tmp/vibex-frame.jpg width=1080 height=2400 kind=tap x=120 y=240"
        ));
    }

    #[tokio::test]
    async fn phase2_phone_reported_access_mode_is_enforced_on_pc() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-4", "Pixel 9"));
        let policy = Arc::new(PhonePolicy::new());
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone());
        let s1 = session("agent-policy");

        let launch = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(launch["result"]["isError"], false);

        // The phone's policy page marks the running app read-only; the next
        // action must be refused with APP_READ_ONLY before it reaches the device.
        policy.remember_package_access_mode("com.example.notes", PhoneAppAccessMode::ReadOnly);
        let read_only = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "tap", "x": 120, "y": 240 }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(read_only["result"]["isError"], true);
        assert!(
            read_only["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("APP_READ_ONLY")
        );
        // The refused tap never reached the device.
        assert!(driver.recorded_actions().is_empty());

        // Wait is a no-op and stays allowed so an Agent can still pace itself.
        let waited = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "wait", "duration_ms": 60 }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(waited["result"]["isError"], false);

        // A read-only app may still be opened for observation.
        let reopened = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(reopened["result"]["isError"], false);

        // A blocked app cannot be launched at all.
        policy.remember_package_access_mode("com.example.notes", PhoneAppAccessMode::Blocked);
        let blocked = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(blocked["result"]["isError"], true);
        assert!(
            blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("APP_BLOCKED")
        );
    }

    #[tokio::test]
    async fn phase2_handoff_strong_confirm_and_read_only_do_not_trip_loop_guard() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-3", "OnePlus 12"));
        let policy = Arc::new(PhonePolicy::new());
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone());
        let s1 = session("agent-p2");

        // Launch app in work profile (user_id: 10)
        let launch = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": {
                            "package_name": "com.example.notes",
                            "user_id": 10
                        }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(launch["result"]["isError"], false);

        // Act with require_strong_confirm forwards fields and marks strong_confirmed
        let confirmed = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": {
                            "action": "tap",
                            "x": 500,
                            "y": 900,
                            "require_strong_confirm": true,
                            "confirm_reason": "Confirm order submission"
                        }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(confirmed["result"]["isError"], false);
        let confirm_text = confirmed["result"]["content"][0]["text"].as_str().unwrap();
        assert!(confirm_text.contains("\"strong_confirmed\": true"));
        let recorded = driver.recorded_actions();
        assert_eq!(
            recorded.last().unwrap().1.params["require_strong_confirm"],
            true
        );
        assert_eq!(
            recorded.last().unwrap().1.params["confirm_reason"],
            "Confirm order submission"
        );

        // Handoff to user pauses AI; subsequent act fails with USER_TAKEOVER
        let to_user = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_handoff",
                        "arguments": {
                            "direction": "to_user",
                            "reason": "Complete SMS verification",
                            "move_to_main": true
                        }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(to_user["result"]["isError"], false);
        let to_user_text = to_user["result"]["content"][0]["text"].as_str().unwrap();
        assert!(to_user_text.contains("\"moved_to_main\": true"));
        assert!(to_user_text.contains("\"control_state\": \"user_takeover\""));

        let blocked_while_handed_off = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "tap", "x": 100, "y": 100 }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(blocked_while_handed_off["result"]["isError"], true);
        assert!(
            blocked_while_handed_off["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("USER_TAKEOVER")
        );

        // Handoff back from user resumes AI control
        let from_user = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_handoff",
                        "arguments": {
                            "direction": "from_user",
                            "reason": "Verification complete"
                        }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(from_user["result"]["isError"], false);
        let from_user_text = from_user["result"]["content"][0]["text"].as_str().unwrap();
        assert!(from_user_text.contains("\"returned_to_virtual\": true"));
        assert!(from_user_text.contains("\"control_state\": \"ai_active\""));

        // APP_READ_ONLY / STRONG_CONFIRM_DENIED errors must NOT trip LoopGuard
        driver.set_act_failure(
            "dev-3",
            Some(PhoneError::new(
                codes::APP_READ_ONLY,
                "App is read-only by user policy",
            )),
        );
        for attempt in 0..5 {
            let res = handler
                .handle_message(
                    &s1,
                    json!({
                        "jsonrpc": "2.0",
                        "id": 20 + attempt,
                        "method": "tools/call",
                        "params": {
                            "name": "phone_act",
                            "arguments": { "action": "tap", "x": 100, "y": 200 }
                        }
                    }),
                )
                .await
                .unwrap();
            let text = res["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("APP_READ_ONLY"));
            assert!(!text.contains("LOOP_GUARD_TRIPPED"));
        }
    }

    #[tokio::test]
    async fn launch_app_rejects_shell_injection_package_and_honors_phone_override() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-sec", "Pixel 9"));
        let policy = Arc::new(PhonePolicy::new());
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone());
        let s1 = session("agent-sec");

        // Shell metacharacters in package_name must fail validation before hitting the driver.
        let injected = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes; id" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(injected["result"]["isError"], true);
        assert!(
            injected["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("INVALID_ARGUMENT")
        );

        // When the phone explicitly marks a default-blocked app as overridden to Allowed,
        // `phone_list_apps` mirrors the override and `phone_launch_app` permits it.
        let mut device = MockPhoneDriver::with_default_device("dev-override", "Pixel 9 Pro");
        let _ = &mut device;
        let driver_override = Arc::new(MockPhoneDriver::default());
        let mut base = crate::driver::MockDevice {
            info: crate::types::PhoneDeviceInfo {
                device_id: "dev-override".to_string(),
                display_name: "Pixel 9 Pro".to_string(),
                online: true,
                vscreen_supported: true,
                enabled_on_phone: true,
                allowed_on_desktop: true,
                ready: true,
                privilege: crate::types::PhonePrivilegeMode::Shizuku,
                control_state: PhoneControlState::Idle,
                active_session_id: None,
                foreground_package: None,
                foreground_app_label: None,
            },
            status: crate::types::PhoneStatusSnapshot {
                ready: true,
                enabled_by_user: true,
                privilege: crate::types::PhonePrivilegeMode::Shizuku,
                overlay_granted: true,
                a11y_enabled: true,
                battery_unrestricted: true,
                screen_on: Some(true),
                device_locked: Some(false),
                control_state: PhoneControlState::Idle,
                display_active: false,
                display_id: None,
                foreground_package: None,
                foreground_activity: None,
                width: 1080,
                height: 2400,
                rotation: 0,
                epoch: 1,
                android_api_level: Some(34),
            },
            apps: vec![
                crate::types::PhoneAppEntry {
                    package_name: "com.eg.android.AlipayGphone".to_string(),
                    label: "Alipay".to_string(),
                    user_id: 0,
                    profile_label: None,
                    access_mode: PhoneAppAccessMode::Allowed,
                    blocked: false,
                    policy_overridden: true,
                    block_reason: None,
                },
                crate::types::PhoneAppEntry {
                    package_name: "ai.vibex.mobile".to_string(),
                    label: "Vibex".to_string(),
                    user_id: 0,
                    profile_label: None,
                    access_mode: PhoneAppAccessMode::Allowed,
                    blocked: false,
                    policy_overridden: true,
                    block_reason: None,
                },
            ],
            nodes: vec![],
            screenshot_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
        };
        let _ = &mut base;
        driver_override.insert_device(base);
        let policy2 = Arc::new(PhonePolicy::new());
        let handler2 = PhoneMcpHandler::new(driver_override, policy2);

        let listed = handler2
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "phone_list_apps", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        let listed_text = listed["result"]["content"][0]["text"].as_str().unwrap();
        let listed_json: Value = serde_json::from_str(listed_text).unwrap();
        let apps = listed_json["apps"].as_array().unwrap();
        assert_eq!(apps[0]["package_name"], "com.eg.android.AlipayGphone");
        assert_eq!(apps[0]["blocked"], false);
        assert_eq!(apps[0]["access_mode"], "allowed");
        // Vibex itself remains forcefully blocked even if a malicious payload claims override.
        assert_eq!(apps[1]["package_name"], "ai.vibex.mobile");
        assert_eq!(apps[1]["blocked"], true);
        assert_eq!(apps[1]["access_mode"], "blocked");

        let launched = handler2
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.eg.android.AlipayGphone" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(launched["result"]["isError"], false);
    }

    #[tokio::test]
    async fn status_launch_and_observe_report_lockscreen_state() {
        let driver = Arc::new(MockPhoneDriver::with_default_device(
            "dev-locked",
            "OnePlus",
        ));
        driver.set_lock_state("dev-locked", Some(false), Some(true));
        let handler = PhoneMcpHandler::new(driver, Arc::new(PhonePolicy::new()));
        let session = PhoneMcpSession {
            agent_session_id: "sess-locked".to_string(),
            workspace_id: None,
            agent_label: "agent-1".to_string(),
        };

        let status_res = handler
            .handle_message(
                &session,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "phone_status", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        let status_json: Value =
            serde_json::from_str(status_res["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(status_json["status"]["screen_on"], json!(false));
        assert_eq!(status_json["status"]["device_locked"], json!(true));

        let launch_res = handler
            .handle_message(
                &session,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        let launch_json: Value =
            serde_json::from_str(launch_res["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(launch_json["launched"]["screen_on"], json!(false));
        assert_eq!(launch_json["launched"]["device_locked"], json!(true));

        let obs_res = handler
            .handle_message(
                &session,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": "phone_observe", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        let obs_text = obs_res["result"]["content"][0]["text"].as_str().unwrap();
        assert!(obs_text.contains("screen_on=false"));
        assert!(obs_text.contains("device_locked=true"));
    }

    #[tokio::test]
    async fn take_user_app_and_present_to_user_round_trip() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-1", "Pixel 9"));
        let policy = Arc::new(PhonePolicy::new());
        let host = Arc::new(TestHost {
            decision: PhonePermissionDecision::AllowForSession,
            prompts: AtomicUsize::new(0),
        });
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone()).with_host(host);
        let s1 = session("agent-take-present");

        let taken = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_take_user_app",
                        "arguments": { "reason": "continue user task" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_ne!(taken["result"]["isError"], json!(true));
        let taken_json: Value =
            serde_json::from_str(taken["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(taken_json["taken"]["moved_existing_task"], json!(true));
        assert_eq!(
            taken_json["taken"]["foreground_package"],
            json!("com.example.notes")
        );

        let presented = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_present_to_user",
                        "arguments": { "reason": "task complete", "end_session": true }
                    }
                }),
            )
            .await
            .unwrap();
        assert_ne!(presented["result"]["isError"], json!(true));
        let presented_json: Value =
            serde_json::from_str(presented["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(presented_json["presented"]["moved_to_main"], json!(true));
        assert_eq!(presented_json["presented"]["parked"], json!(true));
    }

    #[tokio::test]
    async fn tool_act_rejects_out_of_range_and_non_u32_node_id() {
        let driver = Arc::new(MockPhoneDriver::with_default_device("dev-node", "Pixel 9"));
        let policy = Arc::new(PhonePolicy::new());
        let handler = PhoneMcpHandler::new(driver.clone(), policy.clone());
        let s1 = session("agent-node-id");

        let launched = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_launch_app",
                        "arguments": { "package_name": "com.example.notes" }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(launched["result"]["isError"], false);

        // Populate snapshot containing node_id == 1 so truncation of u32::MAX + 2 would
        // otherwise resolve and tap node 1 silently.
        let obs = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "phone_observe", "arguments": {} }
                }),
            )
            .await
            .unwrap();
        assert_eq!(obs["result"]["isError"], false);

        let wrapped_to_one = u64::from(u32::MAX) + 2;
        for (req_id, bad_args) in [
            (3, json!({ "action": "tap", "node_id": wrapped_to_one })),
            (
                4,
                json!({ "action": "tap", "node_id": -1, "x": 100, "y": 200 }),
            ),
            (5, json!({ "action": "tap", "node_id": "1" })),
            (6, json!({ "action": "tap", "node_id": 1.5 })),
        ] {
            let res = handler
                .handle_message(
                    &s1,
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "method": "tools/call",
                        "params": {
                            "name": "phone_act",
                            "arguments": bad_args
                        }
                    }),
                )
                .await
                .unwrap();
            assert_eq!(res["result"]["isError"], true, "id={req_id} must fail");
            let text = res["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("INVALID_ARGUMENT"), "id={req_id}: {text}");
            assert!(
                text.contains("non-negative 32-bit integer"),
                "id={req_id}: {text}"
            );
        }
        assert!(
            driver.recorded_actions().is_empty(),
            "invalid node_id calls must never dispatch to the device"
        );

        // Explicit `node_id: null` with explicit coordinates remains accepted.
        let null_node = handler
            .handle_message(
                &s1,
                json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": {
                        "name": "phone_act",
                        "arguments": { "action": "tap", "node_id": null, "x": 120, "y": 240 }
                    }
                }),
            )
            .await
            .unwrap();
        assert_eq!(null_node["result"]["isError"], false);
        assert_eq!(driver.recorded_actions().len(), 1);
    }
}
