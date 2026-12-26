//! Platform-neutral Plugin & Marketplace backend trait consumed by Desktop,
//! Mobile, and TUI clients.

use vibex_core::{
    InstalledPlugin, MarketIcon, PluginAutoUpdateRequest, PluginBatchIdsRequest, PluginBatchResult,
    PluginCallOwnMcpToolRequest, PluginCheckReport, PluginDetailRequest, PluginDetailResponse,
    PluginEnabledThemePayload, PluginId, PluginInstallArchiveBytesRequest,
    PluginInstallInspectRequest, PluginInstallPlan, PluginInstallRequest,
    PluginInstalledListResponse, PluginKvDeleteRequest, PluginKvGetRequest, PluginKvListRequest,
    PluginKvListResponse, PluginKvSetRequest, PluginLocalAttachRequest, PluginLocalCheckRequest,
    PluginMarketDetail, PluginMarketDetailRequest, PluginMarketSearchRequest,
    PluginMarketSearchResponse, PluginOAuthCodeExchangeRequest, PluginOAuthConnectParams,
    PluginOAuthDeviceAuthStart, PluginOAuthStatus, PluginPermissionsUpdateRequest,
    PluginPinVersionRequest, PluginProxyHttpRequest, PluginProxyHttpResponse, PluginPublishRequest,
    PluginPublisherAccount, PluginPublisherDeviceAuthChallenge,
    PluginPublisherDeviceAuthPollRequest, PluginPublisherDeviceAuthStatus, PluginScaffoldRequest,
    PluginScaffoldResult, PluginSecretSetRequest, PluginSecretStatus, PluginSetEnabledRequest,
    PluginSettingsUpdateRequest, PluginSwitchVersionRequest, PluginThemePreviewPayload,
    PluginThemePreviewRequest, PluginToolsExposedRequest, PluginUiBundleBytes,
    PluginUiBundleRequest, PluginUninstallRequest, PluginUpdateCheckResponse, PluginUpdateRequest,
    PluginVisibilityRequest, PluginWithdrawVersionRequest, PublishedPluginSummary,
    PublishedPluginVersion, PublishedPluginsResponse,
};

use crate::{BackendBound, BackendError, BackendFuture, MutationRequest};

pub trait PluginBackend: BackendBound {
    // -----------------------------------------------------------------------
    // Installed & lifecycle
    // -----------------------------------------------------------------------

    fn list_installed_plugins(&self) -> BackendFuture<'_, PluginInstalledListResponse>;

    fn get_plugin_detail(
        &self,
        request: PluginDetailRequest,
    ) -> BackendFuture<'_, PluginDetailResponse>;

    fn set_plugin_enabled(
        &self,
        request: MutationRequest<PluginSetEnabledRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn set_plugin_settings(
        &self,
        request: MutationRequest<PluginSettingsUpdateRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn set_plugin_secret(
        &self,
        request: MutationRequest<PluginSecretSetRequest>,
    ) -> BackendFuture<'_, PluginSecretStatus>;

    fn set_plugin_permissions(
        &self,
        request: MutationRequest<PluginPermissionsUpdateRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn set_plugin_auto_update(
        &self,
        request: MutationRequest<PluginAutoUpdateRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn set_plugin_tools_exposed(
        &self,
        request: MutationRequest<PluginToolsExposedRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn mark_plugins_kept(
        &self,
        request: MutationRequest<PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, ()>;

    fn batch_disable_plugins(
        &self,
        request: MutationRequest<PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, PluginBatchResult>;

    fn batch_uninstall_plugins(
        &self,
        request: MutationRequest<PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, PluginBatchResult>;

    // -----------------------------------------------------------------------
    // Marketplace & updates
    // -----------------------------------------------------------------------

    fn search_plugin_market(
        &self,
        request: PluginMarketSearchRequest,
    ) -> BackendFuture<'_, PluginMarketSearchResponse>;

    fn get_plugin_market_detail(
        &self,
        request: PluginMarketDetailRequest,
    ) -> BackendFuture<'_, PluginMarketDetail>;

    fn get_plugin_market_icon(&self, plugin_id: PluginId) -> BackendFuture<'_, MarketIcon>;

    fn inspect_plugin_install(
        &self,
        request: PluginInstallInspectRequest,
    ) -> BackendFuture<'_, PluginInstallPlan>;

    fn install_plugin(
        &self,
        request: MutationRequest<PluginInstallRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn check_plugin_updates(&self) -> BackendFuture<'_, PluginUpdateCheckResponse>;

    fn update_plugin(
        &self,
        request: MutationRequest<PluginUpdateRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn switch_plugin_version(
        &self,
        request: MutationRequest<PluginSwitchVersionRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn pin_plugin_version(
        &self,
        request: MutationRequest<PluginPinVersionRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn uninstall_plugin(
        &self,
        request: MutationRequest<PluginUninstallRequest>,
    ) -> BackendFuture<'_, ()>;

    // -----------------------------------------------------------------------
    // Local development, theme preview, publisher auth & publishing
    // -----------------------------------------------------------------------

    fn check_local_plugin(
        &self,
        request: PluginLocalCheckRequest,
    ) -> BackendFuture<'_, PluginCheckReport>;

    fn attach_local_plugin(
        &self,
        request: MutationRequest<PluginLocalAttachRequest>,
    ) -> BackendFuture<'_, InstalledPlugin>;

    fn preview_plugin_theme(
        &self,
        request: PluginThemePreviewRequest,
    ) -> BackendFuture<'_, PluginThemePreviewPayload>;

    fn get_publisher_account(&self) -> BackendFuture<'_, Option<PluginPublisherAccount>>;

    fn start_publisher_device_auth(&self) -> BackendFuture<'_, PluginPublisherDeviceAuthChallenge>;

    fn poll_publisher_device_auth(
        &self,
        request: PluginPublisherDeviceAuthPollRequest,
    ) -> BackendFuture<'_, PluginPublisherDeviceAuthStatus>;

    fn sign_out_publisher(&self, request: MutationRequest<()>) -> BackendFuture<'_, ()>;

    fn list_my_published_plugins(&self) -> BackendFuture<'_, PublishedPluginsResponse>;

    fn publish_plugin(
        &self,
        request: MutationRequest<PluginPublishRequest>,
    ) -> BackendFuture<'_, PublishedPluginVersion>;

    fn set_published_visibility(
        &self,
        request: MutationRequest<PluginVisibilityRequest>,
    ) -> BackendFuture<'_, PublishedPluginSummary>;

    fn withdraw_published_version(
        &self,
        request: MutationRequest<PluginWithdrawVersionRequest>,
    ) -> BackendFuture<'_, ()>;

    // -----------------------------------------------------------------------
    // Remote client UI bundle hydration (verified by SHA-256)
    // -----------------------------------------------------------------------

    fn fetch_plugin_ui_bundle(
        &self,
        request: PluginUiBundleRequest,
    ) -> BackendFuture<'_, PluginUiBundleBytes>;

    fn scaffold_plugin(
        &self,
        _request: MutationRequest<PluginScaffoldRequest>,
    ) -> BackendFuture<'_, PluginScaffoldResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_scaffold_unavailable",
                "Plugin scaffolding is unavailable on this backend",
            ))
        })
    }

    fn install_plugin_archive_bytes(
        &self,
        _request: MutationRequest<PluginInstallArchiveBytesRequest>,
    ) -> BackendFuture<'_, InstalledPlugin> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_archive_upload_unavailable",
                "Archive upload install is unavailable on this backend",
            ))
        })
    }

    fn list_enabled_plugin_themes(&self) -> BackendFuture<'_, Vec<PluginEnabledThemePayload>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn get_plugin_oauth_status(
        &self,
        _plugin_id: PluginId,
    ) -> BackendFuture<'_, PluginOAuthStatus> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth is unavailable on this backend",
            ))
        })
    }

    fn prepare_plugin_oauth_connect(
        &self,
        _plugin_id: PluginId,
    ) -> BackendFuture<'_, PluginOAuthConnectParams> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth is unavailable on this backend",
            ))
        })
    }

    fn exchange_plugin_oauth_code(
        &self,
        _request: MutationRequest<PluginOAuthCodeExchangeRequest>,
    ) -> BackendFuture<'_, PluginOAuthStatus> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth is unavailable on this backend",
            ))
        })
    }

    fn connect_plugin_oauth_client_credentials(
        &self,
        _request: MutationRequest<PluginId>,
    ) -> BackendFuture<'_, PluginOAuthStatus> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth is unavailable on this backend",
            ))
        })
    }

    fn start_plugin_oauth_device_flow(
        &self,
        _plugin_id: PluginId,
    ) -> BackendFuture<'_, PluginOAuthDeviceAuthStart> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth device flow is unavailable on this backend",
            ))
        })
    }

    fn poll_plugin_oauth_device_flow(
        &self,
        _device_code_id: String,
    ) -> BackendFuture<'_, PluginPublisherDeviceAuthStatus> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth device flow is unavailable on this backend",
            ))
        })
    }

    fn clear_plugin_oauth_tokens(
        &self,
        _request: MutationRequest<PluginId>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_oauth_unavailable",
                "Plugin OAuth is unavailable on this backend",
            ))
        })
    }

    fn proxy_plugin_http_request(
        &self,
        _request: PluginProxyHttpRequest,
    ) -> BackendFuture<'_, PluginProxyHttpResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_http_proxy_unavailable",
                "Authority HTTP proxy is unavailable on this backend",
            ))
        })
    }

    fn plugin_kv_get(&self, _request: PluginKvGetRequest) -> BackendFuture<'_, serde_json::Value> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_kv_unavailable",
                "Authority plugin KV store is unavailable on this backend",
            ))
        })
    }

    fn plugin_kv_set(
        &self,
        _request: MutationRequest<PluginKvSetRequest>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_kv_unavailable",
                "Authority plugin KV store is unavailable on this backend",
            ))
        })
    }

    fn plugin_kv_delete(
        &self,
        _request: MutationRequest<PluginKvDeleteRequest>,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_kv_unavailable",
                "Authority plugin KV store is unavailable on this backend",
            ))
        })
    }

    fn plugin_kv_list(
        &self,
        _request: PluginKvListRequest,
    ) -> BackendFuture<'_, PluginKvListResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_kv_unavailable",
                "Authority plugin KV store is unavailable on this backend",
            ))
        })
    }

    fn touch_plugin_last_used(&self, _plugin_id: PluginId) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    fn call_plugin_own_mcp_tool(
        &self,
        _request: PluginCallOwnMcpToolRequest,
    ) -> BackendFuture<'_, serde_json::Value> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "plugin_mcp_call_unavailable",
                "Plugin MCP tool invocation is unavailable on this backend",
            ))
        })
    }
}
