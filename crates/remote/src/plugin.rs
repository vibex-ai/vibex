//! Remote v2 Plugin RPC dispatcher serving paired Desktop, Mobile (`nsh`),
//! and TUI clients directly from `DesktopRuntime`'s authoritative
//! [`PluginConfigService`].
//!
//! Enforces bounded Remote v2 search payloads (`limit <= 50`) and SHA-256
//! verified UI bundle hydration (`fetch_plugin_ui_bundle`).

use std::path::PathBuf;

use serde_json::Value;
use vibex_config_switch::PluginConfigService;
use vibex_core::{
    RemotePluginAction, RemotePluginChangedEvent, VibexError, VibexResult,
    is_valid_plugin_public_https_url,
};

const REMOTE_PLUGIN_SEARCH_MAX_LIMIT: usize = 50;

/// Rejects host-local filesystem operations over Remote v2 RPCs.
///
/// Paired remote devices may install, inspect, configure, and manage plugins
/// from the marketplace or public HTTPS URLs, but must never probe, attach,
/// read, or publish arbitrary directories/files on the host filesystem.
pub(crate) fn validate_remote_plugin_action(action: &RemotePluginAction) -> VibexResult<()> {
    match action {
        RemotePluginAction::CheckLocal { .. } => Err(VibexError::permission(
            "remote_plugin_local_path_forbidden",
            "checking local plugin directories on the host is only allowed locally",
        )),
        RemotePluginAction::AttachLocal { .. } => Err(VibexError::permission(
            "remote_plugin_local_path_forbidden",
            "attaching local plugin directories on the host is only allowed locally",
        )),
        RemotePluginAction::Publish { .. } => Err(VibexError::permission(
            "remote_plugin_local_path_forbidden",
            "publishing a plugin from a host filesystem directory is only allowed locally",
        )),
        RemotePluginAction::InspectInstall { request } => {
            validate_remote_source_uri(request.source_uri.as_deref())
        }
        RemotePluginAction::Install { request, .. } => {
            validate_remote_source_uri(request.source_uri.as_deref())
        }
        _ => Ok(()),
    }
}

fn validate_remote_source_uri(source_uri: Option<&str>) -> VibexResult<()> {
    let Some(uri) = source_uri.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if !is_valid_plugin_public_https_url(uri) {
        return Err(VibexError::permission(
            "remote_plugin_local_path_forbidden",
            "remote plugin install/inspect source_uri must be a public https:// URL",
        ));
    }
    Ok(())
}

/// Lightweight pre-dispatch hint capturing what kind of change event should be
/// broadcast after a mutating plugin RPC succeeds, without cloning the full
/// action payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PluginChangeHint {
    None,
    Catalog,
    Settings(vibex_core::PluginId),
    CheckUpdates,
}

impl PluginChangeHint {
    pub(crate) fn for_action(action: &RemotePluginAction) -> Self {
        match action {
            RemotePluginAction::SetSettings { request, .. } => {
                Self::Settings(request.plugin_id.clone())
            }
            RemotePluginAction::SetSecret { request, .. } => {
                Self::Settings(request.plugin_id.clone())
            }
            RemotePluginAction::SetEnabled { .. }
            | RemotePluginAction::SetPermissions { .. }
            | RemotePluginAction::SetAutoUpdate { .. }
            | RemotePluginAction::SetToolsExposed { .. }
            | RemotePluginAction::MarkKept { .. }
            | RemotePluginAction::BatchDisable { .. }
            | RemotePluginAction::BatchUninstall { .. }
            | RemotePluginAction::Install { .. }
            | RemotePluginAction::Update { .. }
            | RemotePluginAction::SwitchVersion { .. }
            | RemotePluginAction::PinVersion { .. }
            | RemotePluginAction::Uninstall { .. }
            | RemotePluginAction::AttachLocal { .. }
            | RemotePluginAction::ScaffoldPlugin { .. }
            | RemotePluginAction::InstallArchiveBytes { .. } => Self::Catalog,
            RemotePluginAction::ExchangeOAuthCode { request, .. } => {
                Self::Settings(request.plugin_id.clone())
            }
            RemotePluginAction::ConnectOAuthClientCredentials { plugin_id, .. } => {
                Self::Settings(plugin_id.clone())
            }
            RemotePluginAction::ClearOAuthTokens { plugin_id, .. } => {
                Self::Settings(plugin_id.clone())
            }
            RemotePluginAction::CheckUpdates => Self::CheckUpdates,
            RemotePluginAction::ListInstalled
            | RemotePluginAction::GetDetail { .. }
            | RemotePluginAction::SearchMarket { .. }
            | RemotePluginAction::GetMarketDetail { .. }
            | RemotePluginAction::GetMarketIcon { .. }
            | RemotePluginAction::InspectInstall { .. }
            | RemotePluginAction::CheckLocal { .. }
            | RemotePluginAction::PreviewTheme { .. }
            | RemotePluginAction::ListEnabledThemes
            | RemotePluginAction::GetOAuthStatus { .. }
            | RemotePluginAction::PrepareOAuthConnect { .. }
            | RemotePluginAction::StartOAuthDeviceFlow { .. }
            | RemotePluginAction::PollOAuthDeviceFlow { .. }
            | RemotePluginAction::ProxyHttpRequest { .. }
            | RemotePluginAction::KvGet { .. }
            | RemotePluginAction::KvSet { .. }
            | RemotePluginAction::KvDelete { .. }
            | RemotePluginAction::KvList { .. }
            | RemotePluginAction::TouchLastUsed { .. }
            | RemotePluginAction::CallOwnMcpTool { .. }
            | RemotePluginAction::GetPublisherAccount
            | RemotePluginAction::StartPublisherDeviceAuth
            | RemotePluginAction::PollPublisherDeviceAuth { .. }
            | RemotePluginAction::SignOutPublisher { .. }
            | RemotePluginAction::ListMyPublished
            | RemotePluginAction::Publish { .. }
            | RemotePluginAction::SetPublishedVisibility { .. }
            | RemotePluginAction::WithdrawPublishedVersion { .. }
            | RemotePluginAction::FetchUiBundle { .. } => Self::None,
        }
    }

    pub(crate) fn into_event(self, result: &Value) -> Option<RemotePluginChangedEvent> {
        match self {
            Self::None => None,
            Self::Catalog => Some(RemotePluginChangedEvent::CatalogChanged),
            Self::Settings(plugin_id) => {
                Some(RemotePluginChangedEvent::SettingsChanged { plugin_id })
            }
            Self::CheckUpdates => {
                let quarantined = result
                    .get("blockedByAdvisory")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty());
                quarantined.then_some(RemotePluginChangedEvent::CatalogChanged)
            }
        }
    }
}

pub async fn execute_plugin_action(
    home_dir: Option<PathBuf>,
    db_path: PathBuf,
    action: RemotePluginAction,
) -> VibexResult<Value> {
    validate_remote_plugin_action(&action)?;
    let home_dir = home_dir
        .or_else(|| db_path.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));

    tokio::task::spawn_blocking(move || {
        let service = PluginConfigService::new(home_dir, db_path);
        dispatch_sync(&service, action)
    })
    .await
    .map_err(|err| {
        VibexError::storage(
            "remote_plugin_task_failed",
            format!("remote plugin task failed: {err}"),
        )
    })?
}

fn to_json<T: serde::Serialize>(val: T) -> VibexResult<Value> {
    serde_json::to_value(val).map_err(|err| {
        VibexError::storage(
            "remote_plugin_serialize_failed",
            format!("failed to serialize plugin RPC payload: {err}"),
        )
    })
}

fn dispatch_sync(service: &PluginConfigService, action: RemotePluginAction) -> VibexResult<Value> {
    match action {
        RemotePluginAction::ListInstalled => to_json(service.list_installed_plugins()?),
        RemotePluginAction::GetDetail { request } => {
            to_json(service.get_plugin_detail(&request.plugin_id)?)
        }
        RemotePluginAction::SetEnabled { request, .. } => {
            to_json(service.set_plugin_enabled(request)?)
        }
        RemotePluginAction::SetSettings { request, .. } => {
            to_json(service.set_plugin_settings(request)?)
        }
        RemotePluginAction::SetSecret { request, .. } => {
            to_json(service.set_plugin_secret(request)?)
        }
        RemotePluginAction::SetPermissions { request, .. } => {
            to_json(service.set_plugin_permissions(request)?)
        }
        RemotePluginAction::SetAutoUpdate { request, .. } => {
            to_json(service.set_plugin_auto_update(request)?)
        }
        RemotePluginAction::SetToolsExposed { request, .. } => {
            to_json(service.set_plugin_tools_exposed(request)?)
        }
        RemotePluginAction::MarkKept { request, .. } => {
            service.mark_plugins_kept(request)?;
            Ok(Value::Null)
        }
        RemotePluginAction::BatchDisable { request, .. } => {
            to_json(service.batch_disable_plugins(request)?)
        }
        RemotePluginAction::BatchUninstall { request, .. } => {
            to_json(service.batch_uninstall_plugins(request)?)
        }
        RemotePluginAction::SearchMarket { mut request } => {
            // Remote v2 bounded payload invariant: cap page size <= 50.
            request.limit = if request.limit == 0 {
                24
            } else {
                request.limit.min(REMOTE_PLUGIN_SEARCH_MAX_LIMIT)
            };
            to_json(service.search_plugin_market(request)?)
        }
        RemotePluginAction::GetMarketDetail { request } => {
            to_json(service.get_plugin_market_detail(request)?)
        }
        RemotePluginAction::GetMarketIcon { plugin_id } => {
            to_json(service.get_plugin_market_icon(&plugin_id)?)
        }
        RemotePluginAction::InspectInstall { request } => {
            to_json(service.inspect_plugin_install(request)?)
        }
        RemotePluginAction::Install {
            request,
            idempotency_key,
        } => to_json(service.install_plugin(request, idempotency_key.as_deref())?),
        RemotePluginAction::CheckUpdates => to_json(service.check_plugin_updates()?),
        RemotePluginAction::Update {
            request,
            idempotency_key,
        } => to_json(service.update_plugin(request, idempotency_key.as_deref())?),
        RemotePluginAction::SwitchVersion {
            request,
            idempotency_key,
        } => to_json(service.switch_plugin_version(request, idempotency_key.as_deref())?),
        RemotePluginAction::PinVersion { request, .. } => {
            to_json(service.pin_plugin_version(request)?)
        }
        RemotePluginAction::Uninstall { request, .. } => {
            service.uninstall_plugin(request)?;
            Ok(Value::Null)
        }
        RemotePluginAction::CheckLocal { request } => {
            to_json(service.check_local_plugin(std::path::Path::new(&request.directory))?)
        }
        RemotePluginAction::AttachLocal { request, .. } => {
            to_json(service.attach_local_plugin(request)?)
        }
        RemotePluginAction::PreviewTheme { request } => {
            let mut preview = service.preview_plugin_theme(request)?;
            // Host-local directories are only valid on the authority host; clear `asset_dir`
            // so Remote v2 clients never receive or probe host-local filesystem paths.
            preview.asset_dir = None;
            to_json(preview)
        }
        RemotePluginAction::GetPublisherAccount => to_json(service.get_publisher_account()?),
        RemotePluginAction::StartPublisherDeviceAuth => {
            to_json(service.start_publisher_device_auth()?)
        }
        RemotePluginAction::PollPublisherDeviceAuth { request } => {
            to_json(service.poll_publisher_device_auth(request)?)
        }
        RemotePluginAction::SignOutPublisher { .. } => {
            service.sign_out_publisher()?;
            Ok(Value::Null)
        }
        RemotePluginAction::ListMyPublished => to_json(service.list_published_plugins_full()?),
        RemotePluginAction::Publish {
            request,
            idempotency_key,
        } => to_json(service.publish_plugin(request, idempotency_key.as_deref())?),
        RemotePluginAction::SetPublishedVisibility { request, .. } => {
            to_json(service.set_published_visibility(request)?)
        }
        RemotePluginAction::WithdrawPublishedVersion { request, .. } => {
            service.withdraw_published_version(request)?;
            Ok(Value::Null)
        }
        RemotePluginAction::FetchUiBundle { request } => {
            to_json(service.fetch_plugin_ui_bundle(request)?)
        }
        RemotePluginAction::ScaffoldPlugin { mut request, .. } => {
            // Remote clients may only scaffold inside the runtime's managed
            // `<vibex_home>/plugin-dev/<slug>` directory; ignore any caller path.
            request.target_parent_dir = None;
            let mut scaffolded = service.scaffold_plugin(request)?;
            let approved_permissions: Vec<String> = scaffolded
                .manifest
                .capabilities
                .canonical_keys()
                .into_iter()
                .collect();
            service.attach_local_plugin(vibex_core::PluginLocalAttachRequest {
                directory: scaffolded.directory.clone(),
                created_by_session_id: None,
                approved_permissions,
            })?;
            // Redact host-local absolute path from Remote v2 responses.
            let raw_dir = scaffolded.directory.clone();
            let redacted_dir = format!("plugins/dev/{}", scaffolded.manifest.slug);
            scaffolded.starter_prompt = scaffolded.starter_prompt.replace(&raw_dir, &redacted_dir);
            scaffolded.directory = redacted_dir;
            to_json(scaffolded)
        }
        RemotePluginAction::InstallArchiveBytes {
            request,
            idempotency_key,
        } => to_json(service.install_plugin_archive_bytes(request, idempotency_key.as_deref())?),
        RemotePluginAction::ListEnabledThemes => {
            to_json(service.list_enabled_plugin_theme_payloads()?)
        }
        RemotePluginAction::GetOAuthStatus { plugin_id } => {
            to_json(service.plugin_oauth_status(&plugin_id)?)
        }
        RemotePluginAction::PrepareOAuthConnect { plugin_id } => {
            to_json(service.prepare_plugin_oauth_connect(&plugin_id)?)
        }
        RemotePluginAction::ExchangeOAuthCode { request, .. } => {
            to_json(service.exchange_plugin_oauth_code(request)?)
        }
        RemotePluginAction::ConnectOAuthClientCredentials { plugin_id, .. } => {
            to_json(service.connect_plugin_oauth_client_credentials(&plugin_id)?)
        }
        RemotePluginAction::StartOAuthDeviceFlow { plugin_id } => {
            to_json(service.start_plugin_oauth_device_flow(&plugin_id)?)
        }
        RemotePluginAction::PollOAuthDeviceFlow { device_code_id } => {
            to_json(service.poll_plugin_oauth_device_flow(&device_code_id)?)
        }
        RemotePluginAction::ClearOAuthTokens { plugin_id, .. } => {
            service.clear_plugin_oauth_tokens(&plugin_id)?;
            Ok(Value::Null)
        }
        RemotePluginAction::ProxyHttpRequest { request } => {
            to_json(service.proxy_plugin_http_request(request)?)
        }
        RemotePluginAction::KvGet { request } => service.plugin_kv_get(request),
        RemotePluginAction::KvSet { request } => {
            service.plugin_kv_set(request)?;
            Ok(Value::Null)
        }
        RemotePluginAction::KvDelete { request } => to_json(service.plugin_kv_delete(request)?),
        RemotePluginAction::KvList { request } => to_json(service.plugin_kv_list(request)?),
        RemotePluginAction::TouchLastUsed { plugin_id } => {
            to_json(service.touch_plugin_last_used_throttled(&plugin_id)?)
        }
        RemotePluginAction::CallOwnMcpTool { request } => service.call_plugin_own_mcp_tool(request),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use vibex_config_switch::{PluginScaffoldRequest, PluginStarterTemplate};
    use vibex_core::{
        PluginDetailRequest, PluginInstallInspectRequest, PluginInstallRequest,
        PluginInstalledListResponse, PluginLocalAttachRequest, PluginLocalCheckRequest,
        PluginPublishRequest, PluginThemePreviewPayload, PluginThemePreviewRequest,
        PluginUiBundleBytes, PluginUiBundleRequest, PluginVisibility,
    };

    #[tokio::test]
    async fn remote_v2_plugin_rpc_roundtrips_list_detail_and_verified_ui_bundle() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-remote-plugin-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");

        // Scaffold and attach a Native UI plugin locally on the authority
        let svc = PluginConfigService::new(&home, &db_path);
        let scaffold = svc
            .scaffold_plugin(PluginScaffoldRequest {
                template: PluginStarterTemplate::NativeUi,
                slug: "mobile-panel".to_owned(),
                name: "Mobile Panel".to_owned(),
                publisher: Some("local".to_owned()),
                description: None,
                target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
            })
            .expect("scaffold");
        let attached = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: scaffold.directory,
                created_by_session_id: None,
                approved_permissions: vec!["storage".to_owned()],
            })
            .expect("attach locally on authority");
        assert_eq!(attached.slug, "mobile-panel");

        // List installed over Remote v2
        let list_val = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::ListInstalled,
        )
        .await
        .expect("list");
        let list: PluginInstalledListResponse =
            serde_json::from_value(list_val).expect("decode list");
        assert_eq!(list.plugins.len(), 1);
        let pid = list.plugins[0].plugin_id.clone();

        // Detail over Remote v2
        let detail_val = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::GetDetail {
                request: PluginDetailRequest {
                    plugin_id: pid.clone(),
                },
            },
        )
        .await
        .expect("detail");
        assert_eq!(detail_val["plugin"]["slug"], "mobile-panel");

        // Hydrate SHA-256 verified UI bundle for remote Desktop / Mobile nsh client
        let bundle_val = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::FetchUiBundle {
                request: PluginUiBundleRequest {
                    plugin_id: pid,
                    version: "0.1.0".to_owned(),
                    entry: "ui/bundle.js".to_owned(),
                },
            },
        )
        .await
        .expect("fetch bundle");
        let bundle: PluginUiBundleBytes =
            serde_json::from_value(bundle_val).expect("decode bundle");
        assert_eq!(bundle.sha256.len(), 64);
        assert!(
            String::from_utf8(bundle.bytes)
                .unwrap()
                .contains("vibex.workspace.activeWorkspace")
        );
    }

    #[tokio::test]
    async fn remote_v2_plugin_rpc_forbids_host_local_filesystem_actions() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-remote-plugin-deny-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");

        let forbidden_actions = vec![
            RemotePluginAction::CheckLocal {
                request: PluginLocalCheckRequest {
                    directory: "/etc".to_owned(),
                },
            },
            RemotePluginAction::AttachLocal {
                request: PluginLocalAttachRequest {
                    directory: "/etc".to_owned(),
                    created_by_session_id: None,
                    approved_permissions: Vec::new(),
                },
                idempotency_key: None,
            },
            RemotePluginAction::Publish {
                request: PluginPublishRequest {
                    source_dir: "/etc".to_owned(),
                    visibility: PluginVisibility::Private,
                    release_notes: String::new(),
                    submit_registry_pr: false,
                },
                idempotency_key: None,
            },
            RemotePluginAction::InspectInstall {
                request: PluginInstallInspectRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some("file:///etc/passwd".to_owned()),
                },
            },
            RemotePluginAction::Install {
                request: PluginInstallRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some("/etc/passwd".to_owned()),
                    approved_permissions: Vec::new(),
                },
                idempotency_key: None,
            },
            RemotePluginAction::Install {
                request: PluginInstallRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some("https://127.0.0.1/evil.vbx".to_owned()),
                    approved_permissions: Vec::new(),
                },
                idempotency_key: None,
            },
        ];

        for action in forbidden_actions {
            let err = execute_plugin_action(Some(home.clone()), db_path.clone(), action)
                .await
                .expect_err("host-local path action must be rejected remotely");
            assert_eq!(err.code, "remote_plugin_local_path_forbidden");
        }

        // Public HTTPS source_uri passes validation.
        assert!(
            validate_remote_plugin_action(&RemotePluginAction::InspectInstall {
                request: PluginInstallInspectRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some(
                        "https://github.com/vibex-ai/example/releases/download/v1.0.0/plugin.vbx"
                            .to_owned()
                    ),
                },
            })
            .is_ok()
        );
    }

    #[tokio::test]
    async fn remote_v2_preview_theme_redacts_host_local_asset_dir() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-remote-plugin-theme-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");

        // Scaffold and attach a Theme plugin locally on the authority.
        let svc = PluginConfigService::new(&home, &db_path);
        let scaffold = svc
            .scaffold_plugin(PluginScaffoldRequest {
                template: PluginStarterTemplate::Theme,
                slug: "harbor-theme".to_owned(),
                name: "Harbor Theme".to_owned(),
                publisher: Some("local".to_owned()),
                description: None,
                target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
            })
            .expect("scaffold theme");
        let attached = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: scaffold.directory,
                created_by_session_id: None,
                approved_permissions: Vec::new(),
            })
            .expect("attach theme locally on authority");

        let preview_req = PluginThemePreviewRequest {
            plugin_id: attached.plugin_id.clone(),
            version: None,
            theme_slug: String::new(),
        };

        // Authority-local preview populates host-local `asset_dir`.
        let local_preview = svc
            .preview_plugin_theme(preview_req.clone())
            .expect("local preview theme");
        assert!(
            local_preview.asset_dir.is_some(),
            "local authority preview should include asset_dir"
        );

        // Remote v2 PreviewTheme RPC must redact `asset_dir`.
        let remote_val = execute_plugin_action(
            Some(home),
            db_path,
            RemotePluginAction::PreviewTheme {
                request: preview_req,
            },
        )
        .await
        .expect("remote preview theme");
        assert!(
            remote_val.get("assetDir").is_none() || remote_val["assetDir"].is_null(),
            "remote PreviewTheme JSON must omit or null assetDir: {remote_val}"
        );
        let remote_preview: PluginThemePreviewPayload =
            serde_json::from_value(remote_val).expect("decode remote preview");
        assert_eq!(remote_preview.asset_dir, None);
        assert_eq!(remote_preview.plugin_id, local_preview.plugin_id);
        assert_eq!(remote_preview.theme_id, local_preview.theme_id);
        assert_eq!(remote_preview.theme_json, local_preview.theme_json);
    }

    #[tokio::test]
    async fn remote_v2_scaffold_plugin_confines_directory_attaches_and_lists_enabled_themes() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-remote-plugin-scaffold-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");

        let scaffold_val = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::ScaffoldPlugin {
                request: PluginScaffoldRequest {
                    template: PluginStarterTemplate::Theme,
                    slug: "remote-harbor".to_owned(),
                    name: "Remote Harbor".to_owned(),
                    publisher: Some("local".to_owned()),
                    description: Some("Theme created remotely".to_owned()),
                    // Must be ignored by the authority so remote callers cannot
                    // escape `<vibex_home>/plugin-dev/<slug>`.
                    target_parent_dir: Some("/tmp/should-be-ignored".to_owned()),
                },
                idempotency_key: Some("scaffold-1".to_owned()),
            },
        )
        .await
        .expect("remote scaffold");
        let scaffolded: vibex_core::PluginScaffoldResult =
            serde_json::from_value(scaffold_val).expect("decode scaffold result");
        assert_eq!(scaffolded.directory, "plugins/dev/remote-harbor");
        assert!(
            home.join("plugins/dev/remote-harbor/vibex-plugin.json")
                .is_file()
        );

        let themes_val =
            execute_plugin_action(Some(home), db_path, RemotePluginAction::ListEnabledThemes)
                .await
                .expect("list enabled themes");
        let themes: Vec<vibex_core::PluginEnabledThemePayload> =
            serde_json::from_value(themes_val).expect("decode enabled themes");
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].plugin_id, scaffolded.plugin_id);
        assert!(!themes[0].theme_json.is_empty());
    }

    #[tokio::test]
    async fn remote_v2_plugin_kv_and_touch_last_used_roundtrip() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-remote-plugin-kv-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");

        let svc = PluginConfigService::new(&home, &db_path);
        let scaffold = svc
            .scaffold_plugin(PluginScaffoldRequest {
                template: PluginStarterTemplate::NativeUi,
                slug: "kv-remote-demo".to_owned(),
                name: "KV Remote Demo".to_owned(),
                publisher: Some("local".to_owned()),
                description: None,
                target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
            })
            .expect("scaffold");
        let attached = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: scaffold.directory,
                created_by_session_id: None,
                approved_permissions: vec!["storage".to_owned()],
            })
            .expect("attach");
        let pid = attached.plugin_id.clone();

        execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::KvSet {
                request: vibex_core::PluginKvSetRequest {
                    plugin_id: pid.clone(),
                    key: "prefs/theme".to_owned(),
                    value: serde_json::json!({ "compact": true }),
                },
            },
        )
        .await
        .expect("kv set");

        let got = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::KvGet {
                request: vibex_core::PluginKvGetRequest {
                    plugin_id: pid.clone(),
                    key: "prefs/theme".to_owned(),
                },
            },
        )
        .await
        .expect("kv get");
        assert_eq!(got, serde_json::json!({ "compact": true }));

        let list_val = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::KvList {
                request: vibex_core::PluginKvListRequest {
                    plugin_id: pid.clone(),
                    prefix: Some("prefs/".to_owned()),
                },
            },
        )
        .await
        .expect("kv list");
        let list: vibex_core::PluginKvListResponse =
            serde_json::from_value(list_val).expect("decode kv list");
        assert_eq!(list.keys, vec!["prefs/theme".to_owned()]);

        let deleted = execute_plugin_action(
            Some(home.clone()),
            db_path.clone(),
            RemotePluginAction::KvDelete {
                request: vibex_core::PluginKvDeleteRequest {
                    plugin_id: pid.clone(),
                    key: "prefs/theme".to_owned(),
                },
            },
        )
        .await
        .expect("kv delete");
        assert_eq!(deleted, Value::Bool(true));

        let touched = execute_plugin_action(
            Some(home),
            db_path,
            RemotePluginAction::TouchLastUsed { plugin_id: pid },
        )
        .await
        .expect("touch last used");
        assert_eq!(touched, Value::Bool(true));
    }
}
