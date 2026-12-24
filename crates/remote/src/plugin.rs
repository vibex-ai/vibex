//! Remote v2 Plugin RPC dispatcher serving paired Desktop, Mobile (`nsh`),
//! and TUI clients directly from `DesktopRuntime`'s authoritative
//! [`PluginConfigService`].
//!
//! Enforces bounded Remote v2 search payloads (`limit <= 50`) and SHA-256
//! verified UI bundle hydration (`fetch_plugin_ui_bundle`).

use std::path::PathBuf;

use serde_json::Value;
use vibex_config_switch::PluginConfigService;
use vibex_core::{RemotePluginAction, VibexError, VibexResult};

const REMOTE_PLUGIN_SEARCH_MAX_LIMIT: usize = 50;

pub async fn execute_plugin_action(
    db_path: PathBuf,
    action: RemotePluginAction,
) -> VibexResult<Value> {
    let home_dir = db_path
        .parent()
        .map(PathBuf::from)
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
            to_json(service.preview_plugin_theme(request)?)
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use vibex_config_switch::{PluginScaffoldRequest, PluginStarterTemplate};
    use vibex_core::{
        PluginDetailRequest, PluginInstalledListResponse, PluginLocalAttachRequest,
        PluginUiBundleBytes, PluginUiBundleRequest,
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

        // Scaffold and attach a Native UI plugin on the authority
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
        let attach_val = execute_plugin_action(
            db_path.clone(),
            RemotePluginAction::AttachLocal {
                request: PluginLocalAttachRequest {
                    directory: scaffold.directory,
                    created_by_session_id: None,
                    approved_permissions: vec!["storage".to_owned()],
                },
                idempotency_key: None,
            },
        )
        .await
        .expect("attach remote");
        assert_eq!(attach_val["slug"], "mobile-panel");

        // List installed over Remote v2
        let list_val = execute_plugin_action(db_path.clone(), RemotePluginAction::ListInstalled)
            .await
            .expect("list");
        let list: PluginInstalledListResponse =
            serde_json::from_value(list_val).expect("decode list");
        assert_eq!(list.plugins.len(), 1);
        let pid = list.plugins[0].plugin_id.clone();

        // Detail over Remote v2
        let detail_val = execute_plugin_action(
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
}
