//! Stable, versioned `@vibex/api` v1 wire contracts (`plugin_api_v1`).
//!
//! All payloads crossing the `nsh` `HostChannel` boundary between Vibex and
//! third-party plugins are projected through these dedicated `v1` structs
//! rather than serializing internal `vibex-core` domain structs directly.
//!
//! Compatibility guarantee:
//! - Existing fields in `*V1` structs MUST NOT be renamed, removed, or change
//!   wire type within `v1`.
//! - Additive optional fields (`#[serde(default, skip_serializing_if = "Option::is_none")]`)
//!   are safe across minor host upgrades.
//! - Future surfaces (`apps/mobile`, `apps/tui`) consume the same capability
//!   negotiation payload (`PluginApiCapabilitiesV1`) without changing plugin
//!   wire contracts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CURRENT_NSH_RUNTIME_VERSION, PLUGIN_API_VERSION, PLUGIN_MANIFEST_SCHEMA_VERSION,
    PluginOAuthStatus, PluginProxyHttpResponse, PluginSlotKind,
};

/// Feature & version negotiation snapshot returned by zero-privilege RPC
/// `vibex.app.capabilities`.
///
/// Plugins use this payload for progressive enhancement instead of hard-coding
/// host version checks, and future Mobile/TUI hosts can accurately report
/// their supported slot and RPC subsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiCapabilitiesV1 {
    pub api_version: String,
    pub manifest_schema_version: String,
    pub vibex_version: String,
    pub nsh_runtime_version: String,
    /// Host surface hosting this plugin (`"desktop"`, `"server"`, `"mobile"`, `"tui"`).
    pub surface: String,
    pub supported_slots: Vec<PluginSlotKind>,
    pub supported_methods: Vec<String>,
    pub granted_capabilities: Vec<String>,
    /// Indicates readiness flags for cross-surface and connector features.
    pub features: PluginApiFeatureFlagsV1,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFeatureFlagsV1 {
    pub oauth_fixed_loopback: bool,
    pub oauth_custom_scheme: bool,
    pub oauth_client_credentials: bool,
    pub oauth_device_code: bool,
    pub private_network_proxy: bool,
    pub webhooks: bool,
    pub schedules: bool,
    pub im_channel_bridge: bool,
    pub compact_mobile_ui: bool,
}

impl PluginApiCapabilitiesV1 {
    pub fn desktop_default(
        vibex_version: impl Into<String>,
        supported_methods: Vec<String>,
        granted_capabilities: Vec<String>,
    ) -> Self {
        Self {
            api_version: PLUGIN_API_VERSION.to_owned(),
            manifest_schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            vibex_version: vibex_version.into(),
            nsh_runtime_version: CURRENT_NSH_RUNTIME_VERSION.to_owned(),
            surface: "desktop".to_owned(),
            supported_slots: vec![
                PluginSlotKind::RightRail,
                PluginSlotKind::WorkbenchTab,
                PluginSlotKind::CustomEditor,
                PluginSlotKind::BotStage,
                PluginSlotKind::BotInspector,
                PluginSlotKind::SettingsPage,
                PluginSlotKind::StatusBar,
                PluginSlotKind::FloatingWindow,
            ],
            supported_methods,
            granted_capabilities,
            features: PluginApiFeatureFlagsV1 {
                oauth_fixed_loopback: true,
                oauth_custom_scheme: true,
                oauth_client_credentials: true,
                oauth_device_code: true,
                private_network_proxy: true,
                webhooks: true,
                schedules: true,
                im_channel_bridge: true,
                compact_mobile_ui: false,
            },
        }
    }

    pub fn server_headless(
        vibex_version: impl Into<String>,
        supported_methods: Vec<String>,
        granted_capabilities: Vec<String>,
    ) -> Self {
        Self {
            api_version: PLUGIN_API_VERSION.to_owned(),
            manifest_schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            vibex_version: vibex_version.into(),
            nsh_runtime_version: CURRENT_NSH_RUNTIME_VERSION.to_owned(),
            surface: "server".to_owned(),
            supported_slots: Vec::new(),
            supported_methods,
            granted_capabilities,
            features: PluginApiFeatureFlagsV1 {
                oauth_fixed_loopback: false,
                oauth_custom_scheme: false,
                oauth_client_credentials: true,
                oauth_device_code: true,
                private_network_proxy: true,
                webhooks: true,
                schedules: true,
                im_channel_bridge: true,
                compact_mobile_ui: false,
            },
        }
    }
}

/// Stable `@vibex/api` v1 workspace summary (`vibex.workspace.activeWorkspace`
/// and elements of `vibex.workspace.listWorkspaces`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiWorkspaceV1 {
    pub workspace_id: String,
    pub project_name: String,
    pub root_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Stable `@vibex/api` v1 file entry (`vibex.workspace.listFiles`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFileEntryV1 {
    pub name: String,
    pub path: String,
    /// `"file"` or `"directory"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

/// Stable `@vibex/api` v1 file read payload (`vibex.workspace.readFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFileReadV1 {
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub truncated: bool,
}

/// Stable `@vibex/api` v1 file write acknowledgement (`vibex.workspace.writeFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFileWriteV1 {
    pub ok: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// Stable `@vibex/api` v1 Git status entry (`vibex.git.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiGitStatusEntryV1 {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub unstaged: bool,
}

/// Stable `@vibex/api` v1 Git status summary (`vibex.git.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiGitStatusV1 {
    pub branch: Option<String>,
    pub clean: bool,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<PluginApiGitStatusEntryV1>,
}

/// Stable `@vibex/api` v1 active session snapshot (`vibex.agent.activeSession`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiSessionV1 {
    pub session_id: String,
    pub mode: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

/// Stable `@vibex/api` v1 theme snapshot (`vibex.theme.current`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiThemeV1 {
    pub theme_id: String,
    pub mode: String,
    pub is_dark: bool,
    pub catalog_generation: u64,
    pub reduced_motion: bool,
    pub ambient_shader_allowed: bool,
}

/// Stable `@vibex/api` v1 HTTP response (`vibex.http.request`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiHttpResponseV1 {
    pub status: u16,
    pub ok: bool,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    #[serde(default)]
    pub json: Option<Value>,
}

impl From<PluginProxyHttpResponse> for PluginApiHttpResponseV1 {
    fn from(resp: PluginProxyHttpResponse) -> Self {
        Self {
            status: resp.status,
            ok: resp.ok,
            headers: resp.headers,
            body: resp.body,
            json: resp.json,
        }
    }
}

/// Stable `@vibex/api` v1 OAuth connection summary (`vibex.auth.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiOAuthStatusV1 {
    pub connected: bool,
    pub provider_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

impl From<PluginOAuthStatus> for PluginApiOAuthStatusV1 {
    fn from(status: PluginOAuthStatus) -> Self {
        Self {
            connected: status.connected,
            provider_name: status.provider_name,
            account_label: status.account_label,
            expires_at_ms: status.expires_at_ms,
            scopes: status.scopes,
        }
    }
}

/// Stable `@vibex/api` v1 inbound webhook event delivered to a plugin's
/// headless handler (`webhook.received`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiWebhookEventV1 {
    pub hook_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub body_text: String,
    #[serde(default)]
    pub json: Option<Value>,
    pub received_at_ms: i64,
}

/// Stable `@vibex/api` v1 scheduled polling tick payload (`schedule.tick`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiScheduleTickV1 {
    pub schedule_id: String,
    pub triggered_at_ms: i64,
    #[serde(default)]
    pub arguments: Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn golden_plugin_api_v1_capabilities_contract_fields_remain_stable() {
        let caps = PluginApiCapabilitiesV1::desktop_default(
            "0.2.0",
            vec!["vibex.app.capabilities".to_owned()],
            vec!["storage".to_owned()],
        );
        let serialized = serde_json::to_value(&caps).expect("serialize capabilities v1");
        assert_eq!(serialized["apiVersion"], json!(PLUGIN_API_VERSION));
        assert_eq!(
            serialized["manifestSchemaVersion"],
            json!(PLUGIN_MANIFEST_SCHEMA_VERSION)
        );
        assert_eq!(serialized["vibexVersion"], json!("0.2.0"));
        assert_eq!(
            serialized["nshRuntimeVersion"],
            json!(CURRENT_NSH_RUNTIME_VERSION)
        );
        assert_eq!(serialized["surface"], json!("desktop"));
        assert!(serialized["supportedSlots"].is_array());
        assert!(serialized["supportedMethods"].is_array());
        assert!(serialized["grantedCapabilities"].is_array());
        assert_eq!(serialized["features"]["oauthFixedLoopback"], json!(true));
        assert_eq!(serialized["features"]["oauthCustomScheme"], json!(true));
        assert_eq!(serialized["features"]["privateNetworkProxy"], json!(true));
        assert_eq!(serialized["features"]["webhooks"], json!(true));
        assert_eq!(serialized["features"]["schedules"], json!(true));
        assert_eq!(serialized["features"]["imChannelBridge"], json!(true));

        let roundtrip: PluginApiCapabilitiesV1 =
            serde_json::from_value(serialized).expect("deserialize capabilities v1");
        assert_eq!(roundtrip, caps);
    }

    #[test]
    fn golden_plugin_api_v1_workspace_git_and_http_shapes_are_frozen() {
        let ws = PluginApiWorkspaceV1 {
            workspace_id: "ws_1".to_owned(),
            project_name: "vibex".to_owned(),
            root_path: "/repo".to_owned(),
            branch: Some("main".to_owned()),
        };
        let ws_val = serde_json::to_value(&ws).expect("serialize ws");
        assert_eq!(
            ws_val,
            json!({
                "workspaceId": "ws_1",
                "projectName": "vibex",
                "rootPath": "/repo",
                "branch": "main"
            })
        );

        let status = PluginApiGitStatusV1 {
            branch: Some("main".to_owned()),
            clean: false,
            ahead: 1,
            behind: 0,
            entries: vec![PluginApiGitStatusEntryV1 {
                path: "src/lib.rs".to_owned(),
                status: "modified".to_owned(),
                staged: true,
                unstaged: false,
            }],
        };
        let status_val = serde_json::to_value(&status).expect("serialize git status");
        assert_eq!(status_val["branch"], json!("main"));
        assert_eq!(status_val["clean"], json!(false));
        assert_eq!(status_val["entries"][0]["path"], json!("src/lib.rs"));
        assert_eq!(status_val["entries"][0]["staged"], json!(true));

        let read_res = PluginApiFileReadV1 {
            path: "README.md".to_owned(),
            content: "hello".to_owned(),
            revision: Some("rev1".to_owned()),
            truncated: false,
        };
        let read_val = serde_json::to_value(&read_res).expect("serialize file read");
        assert_eq!(
            read_val,
            json!({
                "path": "README.md",
                "content": "hello",
                "revision": "rev1",
                "truncated": false
            })
        );
    }
}
