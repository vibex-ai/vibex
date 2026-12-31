//! Typed management facades used by the GPUI desktop shell.
//!
//! The GPUI surface deliberately talks to these methods instead of opening a
//! database or touching native configuration files itself. The methods are
//! small projections over the existing repositories/services so the existing
//! scheduler, automation runner, Relay, diagnostics, and backup semantics stay
//! authoritative.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use sha2::{Digest, Sha256};
use url::Url;
use vibex_agent::AutomationGraphRunner;
use vibex_backup::{
    BackupCreateRequest, BackupCreateResult, BackupInspection, BackupRestoreRequest,
    BackupRestoreResult, create_backup, inspect_backup, restore_backup,
};
use vibex_core::{
    AutomationGraph, AutomationGraphCreateRequest, AutomationGraphDefinitionUpdateRequest,
    AutomationGraphId, AutomationGraphListRequest, AutomationGraphUpdateRequest, AutomationRun,
    AutomationRunCancelRequest, AutomationRunListRequest, AutomationRunResumeRequest,
    AutomationRunStartRequest, AutomationRunStep, AutomationRunStepListRequest, DeviceId,
    DiagnosticBundle, DiagnosticBundleRequest, RemoteAuditListRequest, RemoteAuditRecord,
    RemoteCancelPairingOfferRequest, RemoteCreatePairingCodeRequest,
    RemoteCreatePairingCodeResponse, RemoteCreatePairingOfferRequest,
    RemoteCreatePairingOfferResponse, RemoteDeleteDeviceRequest, RemoteDeviceDetail,
    RemotePairingOfferSummary, RemoteRenameDeviceRequest, RemoteRestoreDeviceRequest,
    RemoteRevokeDeviceRequest, ScheduledTask, ScheduledTaskAttentionListRequest,
    ScheduledTaskAttentionSummary, ScheduledTaskAuditListRequest, ScheduledTaskAuditRecord,
    ScheduledTaskCreateRequest, ScheduledTaskId, ScheduledTaskListRequest, ScheduledTaskRun,
    ScheduledTaskRunListRequest, ScheduledTaskUpdateRequest, VibexError, VibexResult,
};
use vibex_db::{
    AutomationGraphRepository, RemoteAuditRepository, RemoteDeviceRepository,
    ScheduledTaskRepository,
};
#[cfg(test)]
use vibex_db::{apply_migrations, database_is_current, open_database};
use vibex_diagnostics::assert_no_sensitive_sentinels;
use vibex_remote::RemoteTrustService;

use crate::{AutomationHandle, BackupHandle, DiagnosticsHandle, ProviderHandle, ScheduledHandle};

/// Provider/config-switch operations exposed as a typed desktop boundary.
/// The GPUI layer can use this facade without depending on the config-switch
/// implementation type or opening a database itself.
#[derive(Clone)]
pub struct ProviderManagementFacade {
    service: vibex_config_switch::ProviderConfigService,
    runtime_probe: vibex_agent_acp::AgentRuntimeProbeService,
    mutation_guard: ManagementMutationGuard,
}

impl ProviderManagementFacade {
    pub fn list_agents(
        &self,
        request: vibex_core::AgentListRequest,
    ) -> VibexResult<vibex_core::AgentListResponse> {
        self.service.list_agents(request)
    }

    /// Lists Agents without re-probing every installed CLI.
    ///
    /// The Config Center bundle is read on every mutation; discovery is
    /// refreshed by the page's first load and by Agent mutations instead.
    pub fn list_agents_cached(
        &self,
        request: vibex_core::AgentListRequest,
    ) -> VibexResult<vibex_core::AgentListResponse> {
        self.service.list_agents_cached(request)
    }

    pub fn managed_install_progress(
        &self,
        agent_id: &vibex_core::AgentId,
    ) -> Option<vibex_core::AgentManagedInstallProgress> {
        self.service.managed_install_progress(agent_id)
    }

    pub fn create_custom_agent(
        &self,
        request: vibex_core::CustomAgentCreateRequest,
    ) -> VibexResult<vibex_core::AgentSnapshotEntry> {
        let _claim = self
            .mutation_guard
            .claim(format!("agent:custom:create:{}", request.agent_id))?;
        self.service.create_custom_agent(request)
    }

    pub fn delete_custom_agent(
        &self,
        request: vibex_core::CustomAgentDeleteRequest,
    ) -> VibexResult<()> {
        let _claim = self
            .mutation_guard
            .claim(format!("agent:custom:delete:{}", request.agent_id))?;
        self.service.delete_custom_agent(request)
    }

    pub fn refresh_detected_agent_versions(&self) -> VibexResult<usize> {
        self.service.refresh_detected_agent_versions()
    }

    pub fn list_agent_catalog(&self) -> VibexResult<vibex_core::AgentCatalogListResponse> {
        self.service.list_agent_catalog()
    }

    pub fn update_agent_config(
        &self,
        request: vibex_core::AgentUpdateConfigRequest,
    ) -> VibexResult<vibex_core::AgentSnapshotEntry> {
        let _claim = self
            .mutation_guard
            .claim(format!("agent:update:{}", request.agent_id))?;
        self.service.update_agent_config(request)
    }

    pub fn refresh_agent_snapshot(
        &self,
        request: vibex_core::AgentRefreshSnapshotRequest,
    ) -> VibexResult<vibex_core::AgentRefreshSnapshotResponse> {
        self.service.refresh_agent_snapshot(request)
    }

    pub fn list_profiles(&self) -> VibexResult<Vec<vibex_core::ProviderProfile>> {
        self.service.list_profiles()
    }

    pub fn update_agent_auth_environment(
        &self,
        request: vibex_core::AgentAuthEnvironmentUpdateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "agent:auth-env:{}:{}",
            request.agent_id, request.provider_profile_id
        ))?;
        self.service.update_agent_auth_environment(request)
    }

    pub fn list_model_provider_profiles(
        &self,
    ) -> VibexResult<Vec<vibex_core::ModelProviderProfile>> {
        self.service.list_model_provider_profiles()
    }

    pub fn list_model_routes(&self) -> VibexResult<Vec<vibex_core::ModelRoute>> {
        self.service.list_model_routes()
    }

    pub fn list_all_agent_model_route_bindings(
        &self,
    ) -> VibexResult<Vec<vibex_core::AgentModelRouteBinding>> {
        self.service.list_all_agent_model_route_bindings()
    }

    /// Every explicit unified default source row.
    pub fn list_agent_model_source_defaults(
        &self,
    ) -> VibexResult<Vec<vibex_core::AgentModelSourceDefault>> {
        self.service.list_agent_model_source_defaults()
    }

    pub fn get_agent_model_source_default(
        &self,
        request: vibex_core::AgentModelSourceDefaultRequest,
    ) -> VibexResult<vibex_core::AgentModelSourceDefault> {
        self.service.get_agent_model_source_default(request)
    }

    pub fn set_agent_model_source_default(
        &self,
        request: vibex_core::SetAgentModelSourceDefaultRequest,
    ) -> VibexResult<vibex_core::AgentModelSourceDefault> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-model-source:{}:{}",
            request.agent_id,
            request.scope.storage_key()
        ))?;
        self.service.set_agent_model_source_default(request)
    }

    pub fn clear_agent_model_source_default(
        &self,
        request: vibex_core::ClearAgentModelSourceDefaultRequest,
    ) -> VibexResult<bool> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-model-source:{}:{}",
            request.agent_id,
            request.scope.storage_key()
        ))?;
        self.service.clear_agent_model_source_default(request)
    }

    /// The shared Providers a reader created, without the machinery.
    pub fn list_visible_model_provider_profiles(
        &self,
    ) -> VibexResult<Vec<vibex_core::ModelProviderProfile>> {
        self.service.list_visible_model_provider_profiles()
    }

    /// The ACP config a launch should use, v2 runtime Profile first.
    pub fn get_acp_profile_config_for_launch(
        &self,
        provider_profile_id: vibex_core::ProviderProfileId,
    ) -> VibexResult<vibex_core::AcpProviderConfig> {
        self.service
            .get_acp_profile_config_for_launch(provider_profile_id)
    }

    /// Deletes a shared Provider and the bindings that point at it.
    pub fn delete_model_provider_profile(
        &self,
        provider_id: &vibex_core::ModelProviderProfileId,
    ) -> VibexResult<()> {
        let _claim = self.mutation_guard.claim("provider:model-profile:delete")?;
        self.service.delete_model_provider_profile(provider_id)
    }

    pub fn create_model_provider_profile(
        &self,
        request: vibex_core::ModelProviderProfileCreateRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile> {
        let _claim = self.mutation_guard.claim("provider:model-profile:create")?;
        self.service.create_model_provider_profile(request)
    }

    pub fn update_model_provider_profile(
        &self,
        request: vibex_core::ModelProviderProfileUpdateRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:model-profile:update:{}",
            request.profile.id
        ))?;
        self.service.update_model_provider_profile(request)
    }

    pub fn list_agent_runtime_profiles(
        &self,
        agent_id: &vibex_core::AgentId,
    ) -> VibexResult<Vec<vibex_core::AgentRuntimeProfile>> {
        self.service.list_agent_runtime_profiles(agent_id)
    }

    pub fn create_agent_runtime_profile(
        &self,
        request: vibex_core::AgentRuntimeProfileCreateRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProfile> {
        let _claim = self.mutation_guard.claim("provider:agent-runtime:create")?;
        self.service.create_agent_runtime_profile(request)
    }

    pub fn update_agent_runtime_profile(
        &self,
        request: vibex_core::AgentRuntimeProfileUpdateRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-runtime:update:{}",
            request.profile.id
        ))?;
        self.service.update_agent_runtime_profile(request)
    }

    pub fn list_agent_model_provider_bindings(
        &self,
        request: vibex_core::AgentModelProviderBindingListRequest,
    ) -> VibexResult<Vec<vibex_core::AgentModelProviderBinding>> {
        self.service.list_agent_model_provider_bindings(request)
    }

    /// Every binding, for the Config Center's cross-Agent aggregation.
    pub fn list_all_agent_model_provider_bindings(
        &self,
    ) -> VibexResult<Vec<vibex_core::AgentModelProviderBinding>> {
        self.service.list_all_agent_model_provider_bindings()
    }

    pub fn create_agent_model_provider_binding(
        &self,
        request: vibex_core::AgentModelProviderBindingCreateRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderBinding> {
        let _claim = self.mutation_guard.claim("provider:agent-binding:create")?;
        self.service.create_agent_model_provider_binding(request)
    }

    pub fn update_agent_model_provider_binding(
        &self,
        request: vibex_core::AgentModelProviderBindingUpdateRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderBinding> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-binding:update:{}",
            request.binding.id
        ))?;
        self.service.update_agent_model_provider_binding(request)
    }

    pub fn agent_provider_projection_capability(
        &self,
        request: vibex_core::AgentProviderProjectionCapabilityRequest,
    ) -> VibexResult<vibex_core::AgentProviderProjectionCapability> {
        self.service.agent_provider_projection_capability(request)
    }

    pub fn preview_agent_provider_projection(
        &self,
        request: vibex_core::AgentProviderProjectionPreviewRequest,
    ) -> VibexResult<vibex_core::AgentProviderProjectionPreview> {
        self.service.preview_agent_provider_projection(request)
    }

    pub fn start_agent_runtime_probe(
        &self,
        request: vibex_core::AgentRuntimeProbeStartRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:runtime-probe:start:{}",
            request.runtime_profile_id
        ))?;
        let record = self.runtime_probe.request(request)?;
        self.runtime_probe.spawn(record.id.clone())?;
        Ok(record)
    }

    pub fn get_agent_runtime_probe(
        &self,
        probe_id: &vibex_core::AgentRuntimeProbeId,
    ) -> VibexResult<Option<vibex_core::AgentRuntimeProbeRecord>> {
        self.runtime_probe.get(probe_id)
    }

    pub fn list_agent_runtime_probes(
        &self,
        request: vibex_core::AgentRuntimeProbeListRequest,
    ) -> VibexResult<Vec<vibex_core::AgentRuntimeProbeRecord>> {
        self.runtime_probe.list(request)
    }

    pub fn cancel_agent_runtime_probe(
        &self,
        request: vibex_core::AgentRuntimeProbeCancelRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:runtime-probe:cancel:{}",
            request.probe_id
        ))?;
        self.runtime_probe
            .cancel(&request.probe_id, request.expected_revision)
    }

    pub fn mutate_provider_credential_secret(
        &self,
        request: vibex_core::ProviderCredentialSecretMutationRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:credential-secret:{}",
            request.model_provider_profile_id
        ))?;
        self.service.mutate_provider_credential_secret(request)
    }

    /// Reads one shared Provider Key's stored value for an explicit reveal.
    pub fn get_model_provider_credential_secret(
        &self,
        request: vibex_core::ModelProviderCredentialSecretRequest,
    ) -> VibexResult<vibex_core::ModelProviderCredentialSecretResponse> {
        self.service.get_model_provider_credential_secret(request)
    }

    pub fn get_profile(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
    ) -> VibexResult<Option<vibex_core::ProviderProfile>> {
        self.service.get_profile(provider_profile_id)
    }

    pub fn list_agent_model_provider_profiles(
        &self,
        request: vibex_core::AgentModelProviderProfileListRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderProfileListResponse> {
        self.service.list_agent_model_provider_profiles(request)
    }

    pub fn create_agent_model_provider_profile(
        &self,
        request: vibex_core::AgentModelProviderProfileCreateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim("provider:agent-profile:create")?;
        self.service.create_agent_model_provider_profile(request)
    }

    pub fn update_agent_model_provider_profile(
        &self,
        request: vibex_core::AgentModelProviderProfileUpdateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-profile:update:{}",
            request.provider_profile_id
        ))?;
        self.service.update_agent_model_provider_profile(request)
    }

    pub fn delete_agent_model_provider_profile(
        &self,
        request: vibex_core::AgentModelProviderProfileDeleteRequest,
    ) -> VibexResult<()> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-profile:delete:{}",
            request.provider_profile_id
        ))?;
        self.service.delete_agent_model_provider_profile(request)
    }

    pub fn test_model_provider_credential(
        &self,
        request: vibex_core::ModelProviderKeyTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        self.service.test_model_provider_credential(request)
    }

    pub fn test_model_provider_proxy(
        &self,
        request: vibex_core::ModelProviderProxyTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        self.service.test_model_provider_proxy(request)
    }

    pub fn probe_model_provider_endpoints(
        &self,
        request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> VibexResult<vibex_core::ModelProviderEndpointProbeResponse> {
        self.service.probe_model_provider_endpoints(request)
    }

    pub fn fetch_model_provider_profile_models(
        &self,
        request: vibex_core::ModelProviderFetchModelsRequest,
    ) -> VibexResult<vibex_core::ModelProviderFetchModelsResponse> {
        self.service.fetch_model_provider_profile_models(request)
    }

    pub fn test_model_provider_profile(
        &self,
        request: vibex_core::ModelProviderTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        self.service.test_model_provider_profile(request)
    }

    pub fn fetch_agent_model_provider_profile_models(
        &self,
        request: vibex_core::AgentModelProviderProfileFetchModelsRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderProfileFetchModelsResponse> {
        self.service
            .fetch_agent_model_provider_profile_models(request)
    }

    /// Lists Models from an endpoint the editor has not saved yet. Nothing about
    /// the draft is persisted, and the typed key is used for this call only.
    pub fn fetch_agent_model_provider_draft_models(
        &self,
        request: vibex_core::AgentModelProviderDraftFetchModelsRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderDraftFetchModelsResponse> {
        self.service
            .fetch_agent_model_provider_draft_models(request)
    }

    pub fn test_agent_model_provider_profile(
        &self,
        request: vibex_core::AgentModelProviderProfileTestRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderProfileTestResult> {
        self.service.test_agent_model_provider_profile(request)
    }

    pub fn get_agent_model_provider_profile_secret_value(
        &self,
        request: vibex_core::AgentModelProviderProfileSecretValueRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderProfileSecretValueResponse> {
        self.service
            .get_agent_model_provider_profile_secret_value(request)
    }

    pub fn update_agent_model_provider_profile_secret_value(
        &self,
        request: vibex_core::AgentModelProviderProfileSecretValueUpdateRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderProfileSecretValueResponse> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-profile:secret:{}",
            request.provider_profile_id
        ))?;
        self.service
            .update_agent_model_provider_profile_secret_value(request)
    }

    pub fn get_agent_model_provider_default(
        &self,
        request: vibex_core::AgentModelProviderDefaultRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderDefaultSelection> {
        self.service.get_agent_model_provider_default(request)
    }

    pub fn set_agent_model_provider_default(
        &self,
        request: vibex_core::AgentModelProviderSetDefaultRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderDefaultSelection> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-profile:default:{}",
            request.provider_profile_id
        ))?;
        self.service.set_agent_model_provider_default(request)
    }

    pub fn get_agent_model_provider_failover(
        &self,
        request: vibex_core::AgentModelProviderFailoverListRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderFailoverListResponse> {
        self.service.get_agent_model_provider_failover(request)
    }

    pub fn get_agent_model_provider_display_order(
        &self,
        request: vibex_core::AgentModelProviderDisplayOrderListRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderDisplayOrderListResponse> {
        self.service.get_agent_model_provider_display_order(request)
    }

    pub fn set_agent_model_provider_display_order(
        &self,
        request: vibex_core::AgentModelProviderDisplayOrderSetRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderDisplayOrderSetResponse> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-profile:display-order:{}",
            request.agent_id
        ))?;
        self.service.set_agent_model_provider_display_order(request)
    }

    pub fn set_agent_model_provider_failover(
        &self,
        request: vibex_core::AgentModelProviderFailoverSetRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderFailoverListResponse> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:agent-profile:failover:{}",
            request.agent_id
        ))?;
        self.service.set_agent_model_provider_failover(request)
    }

    pub fn list_acp_catalog_presets(
        &self,
    ) -> VibexResult<vibex_core::AcpProviderCatalogListResponse> {
        self.service.list_acp_catalog_presets()
    }

    pub fn create_acp_profile(
        &self,
        request: vibex_core::AcpProviderProfileCreateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim("provider:acp-profile:create")?;
        self.service.create_acp_profile(request)
    }

    pub fn get_acp_profile_config(
        &self,
        provider_profile_id: vibex_core::ProviderProfileId,
    ) -> VibexResult<vibex_core::AcpProviderConfig> {
        self.service.get_acp_profile_config(provider_profile_id)
    }

    pub fn update_acp_profile_config(
        &self,
        request: vibex_core::AcpProviderProfileUpdateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:acp-profile:config:{}",
            request.provider_profile_id
        ))?;
        self.service.update_acp_profile_config(request)
    }

    pub fn preview_injection(
        &self,
        request: vibex_core::ProviderInjectionPreviewRequest,
    ) -> VibexResult<vibex_core::ProviderInjectionPreview> {
        self.service.preview_injection(request)
    }

    pub fn create_profile(
        &self,
        request: vibex_core::ProviderProfileCreateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim("provider:profile:create")?;
        self.service.create_profile(request)
    }

    pub fn update_profile(
        &self,
        request: vibex_core::ProviderProfileUpdateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:profile:update:{}",
            request.provider_profile_id
        ))?;
        self.service.update_profile(request)
    }

    pub fn duplicate_profile(
        &self,
        request: vibex_core::ProviderProfileDuplicateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim("provider:profile:duplicate")?;
        self.service.duplicate_profile(request)
    }

    /// Gives one Agent its own Profile for a Provider another Agent holds.
    pub fn bind_provider_to_agent(
        &self,
        request: vibex_core::AgentModelProviderBindRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let _claim = self.mutation_guard.claim("provider:profile:bind")?;
        self.service.bind_provider_to_agent(request)
    }

    pub fn delete_profile(
        &self,
        request: vibex_core::ProviderProfileDeleteRequest,
    ) -> VibexResult<()> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:profile:delete:{}",
            request.provider_profile_id
        ))?;
        self.service.delete_profile(request)
    }

    pub fn list_mcp_servers(&self) -> VibexResult<Vec<vibex_core::McpServer>> {
        self.service.list_mcp_servers()
    }

    pub fn create_mcp_server(
        &self,
        request: vibex_core::McpServerCreateRequest,
    ) -> VibexResult<vibex_core::McpServer> {
        let _claim = self.mutation_guard.claim("provider:mcp:create")?;
        self.service.create_mcp_server(request)
    }

    pub fn update_mcp_server(
        &self,
        request: vibex_core::McpServerUpdateRequest,
    ) -> VibexResult<vibex_core::McpServer> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:mcp:update:{}", request.mcp_server_id))?;
        self.service.update_mcp_server(request)
    }

    pub fn delete_mcp_server(
        &self,
        request: vibex_core::McpServerDeleteRequest,
    ) -> VibexResult<()> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:mcp:delete:{}", request.mcp_server_id))?;
        self.service.delete_mcp_server(request)
    }

    pub fn set_mcp_server_provider_matrix(
        &self,
        request: vibex_core::McpServerSetProviderMatrixRequest,
    ) -> VibexResult<vibex_core::McpServer> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:mcp:provider-matrix:{}",
            request.mcp_server_id
        ))?;
        self.service.set_mcp_server_provider_matrix(request)
    }

    pub fn set_mcp_server_agent_matrix(
        &self,
        request: vibex_core::McpServerSetAgentMatrixRequest,
    ) -> VibexResult<vibex_core::McpServer> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:mcp:agent-matrix:{}",
            request.mcp_server_id
        ))?;
        self.service.set_mcp_server_agent_matrix(request)
    }

    pub fn list_mcp_server_agent_matrix(
        &self,
        request: vibex_core::McpServerAgentMatrixListRequest,
    ) -> VibexResult<Vec<vibex_core::McpServerAgentMatrix>> {
        self.service.list_mcp_server_agent_matrix(request)
    }

    pub fn list_mcp_servers_for_agent(
        &self,
        request: vibex_core::McpServerForAgentListRequest,
    ) -> VibexResult<Vec<vibex_core::McpServer>> {
        self.service.list_mcp_servers_for_agent(request)
    }

    pub fn discover_mcp_sources(
        &self,
        request: vibex_core::McpServerDiscoverRequest,
    ) -> VibexResult<vibex_core::McpServerDiscoveryResponse> {
        self.service.discover_mcp_sources(request)
    }

    pub fn import_mcp_servers(
        &self,
        request: vibex_core::McpServerImportRequest,
    ) -> VibexResult<vibex_core::McpServerImportResult> {
        let _claim = self.mutation_guard.claim("provider:mcp:import")?;
        self.service.import_mcp_servers(request)
    }

    pub fn validate_mcp_server(
        &self,
        request: vibex_core::McpServerValidateRequest,
    ) -> VibexResult<vibex_core::McpServerValidationResult> {
        self.service.validate_mcp_server(request)
    }

    pub fn search_mcp_market(
        &self,
        request: vibex_core::McpMarketSearchRequest,
    ) -> VibexResult<vibex_core::McpMarketSearchResponse> {
        self.service.search_mcp_market(request)
    }

    /// Loads the picture one market entry published.
    pub fn mcp_market_icon(&self, entry_id: &str) -> VibexResult<vibex_core::McpMarketIcon> {
        self.service.mcp_market_icon(entry_id)
    }

    pub fn install_mcp_market_entry(
        &self,
        request: vibex_core::McpMarketInstallRequest,
    ) -> VibexResult<vibex_core::McpMarketInstallResult> {
        self.service.install_mcp_market_entry(request)
    }

    pub fn list_skills(&self) -> VibexResult<Vec<vibex_core::Skill>> {
        self.service.list_skills()
    }

    pub fn create_skill(
        &self,
        request: vibex_core::SkillCreateRequest,
    ) -> VibexResult<vibex_core::Skill> {
        let _claim = self.mutation_guard.claim("provider:skill:create")?;
        self.service.create_skill(request)
    }

    pub fn update_skill(
        &self,
        request: vibex_core::SkillUpdateRequest,
    ) -> VibexResult<vibex_core::Skill> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:skill:update:{}", request.skill_id))?;
        self.service.update_skill(request)
    }

    pub fn delete_skill(&self, request: vibex_core::SkillDeleteRequest) -> VibexResult<()> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:skill:delete:{}", request.skill_id))?;
        self.service.delete_skill(request)
    }

    pub fn set_skill_provider_matrix(
        &self,
        request: vibex_core::SkillSetProviderMatrixRequest,
    ) -> VibexResult<vibex_core::Skill> {
        let _claim = self.mutation_guard.claim(format!(
            "provider:skill:provider-matrix:{}",
            request.skill_id
        ))?;
        self.service.set_skill_provider_matrix(request)
    }

    pub fn set_skill_agent_matrix(
        &self,
        request: vibex_core::SkillSetAgentMatrixRequest,
    ) -> VibexResult<vibex_core::Skill> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:skill:agent-matrix:{}", request.skill_id))?;
        self.service.set_skill_agent_matrix(request)
    }

    pub fn list_skill_agent_matrix(
        &self,
        request: vibex_core::SkillAgentMatrixListRequest,
    ) -> VibexResult<Vec<vibex_core::SkillAgentMatrix>> {
        self.service.list_skill_agent_matrix(request)
    }

    pub fn list_skills_for_agent(
        &self,
        request: vibex_core::SkillForAgentListRequest,
    ) -> VibexResult<Vec<vibex_core::Skill>> {
        self.service.list_skills_for_agent(request)
    }

    pub fn discover_skill_sources(
        &self,
        request: vibex_core::SkillDiscoverRequest,
    ) -> VibexResult<vibex_core::SkillDiscoveryResponse> {
        self.service.discover_skill_sources(request)
    }

    pub fn import_skills(
        &self,
        request: vibex_core::SkillImportRequest,
    ) -> VibexResult<vibex_core::SkillImportResult> {
        let _claim = self.mutation_guard.claim("provider:skill:import")?;
        self.service.import_skills(request)
    }

    pub fn validate_skill(
        &self,
        request: vibex_core::SkillValidateRequest,
    ) -> VibexResult<vibex_core::SkillValidationResult> {
        self.service.validate_skill(request)
    }

    pub fn search_skill_market(
        &self,
        request: vibex_core::SkillMarketSearchRequest,
    ) -> VibexResult<vibex_core::SkillMarketSearchResponse> {
        self.service.search_skill_market(request)
    }

    /// Loads one market picture by the address a catalog published.
    pub fn market_asset(&self, icon_url: &str) -> VibexResult<vibex_core::MarketIcon> {
        self.service.market_asset(icon_url)
    }

    /// Reads what each of the named Skills says of itself.
    pub fn skill_market_summaries(
        &self,
        request: vibex_core::SkillMarketSummaryRequest,
    ) -> VibexResult<vibex_core::SkillMarketSummaryResponse> {
        self.service.skill_market_summaries(request)
    }

    pub fn skill_market_document(
        &self,
        request: vibex_core::SkillMarketDocumentRequest,
    ) -> VibexResult<vibex_core::SkillMarketDocument> {
        self.service.skill_market_document(request)
    }

    pub fn install_skill_market_entry(
        &self,
        request: vibex_core::SkillMarketInstallRequest,
    ) -> VibexResult<vibex_core::SkillMarketInstallResult> {
        self.service.install_skill_market_entry(request)
    }

    pub fn list_prompts(&self) -> VibexResult<Vec<vibex_core::Prompt>> {
        self.service.list_prompts()
    }

    pub fn create_prompt(
        &self,
        request: vibex_core::PromptCreateRequest,
    ) -> VibexResult<vibex_core::Prompt> {
        let _claim = self.mutation_guard.claim("provider:prompt:create")?;
        self.service.create_prompt(request)
    }

    pub fn update_prompt(
        &self,
        request: vibex_core::PromptUpdateRequest,
    ) -> VibexResult<vibex_core::Prompt> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:prompt:update:{}", request.prompt_id))?;
        self.service.update_prompt(request)
    }

    pub fn delete_prompt(&self, request: vibex_core::PromptDeleteRequest) -> VibexResult<()> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:prompt:delete:{}", request.prompt_id))?;
        self.service.delete_prompt(request)
    }

    pub fn validate_prompt(
        &self,
        request: vibex_core::PromptValidateRequest,
    ) -> VibexResult<vibex_core::PromptValidationResult> {
        self.service.validate_prompt(request)
    }

    pub fn record_prompt_usage(
        &self,
        request: vibex_core::PromptUsageRecordRequest,
    ) -> VibexResult<vibex_core::PromptUsage> {
        self.service.record_prompt_usage(request)
    }

    pub fn list_hooks(&self) -> VibexResult<Vec<vibex_core::Hook>> {
        self.service.list_hooks()
    }

    pub fn create_hook(
        &self,
        request: vibex_core::HookCreateRequest,
    ) -> VibexResult<vibex_core::Hook> {
        let _claim = self.mutation_guard.claim("provider:hook:create")?;
        self.service.create_hook(request)
    }

    pub fn update_hook(
        &self,
        request: vibex_core::HookUpdateRequest,
    ) -> VibexResult<vibex_core::Hook> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:hook:update:{}", request.hook_id))?;
        self.service.update_hook(request)
    }

    pub fn delete_hook(&self, request: vibex_core::HookDeleteRequest) -> VibexResult<()> {
        let _claim = self
            .mutation_guard
            .claim(format!("provider:hook:delete:{}", request.hook_id))?;
        self.service.delete_hook(request)
    }

    pub fn preview_hook_install(
        &self,
        request: vibex_core::HookInstallPreviewRequest,
    ) -> VibexResult<vibex_core::HookInstallPreview> {
        let _claim = self.mutation_guard.claim("provider:hook:preview-install")?;
        self.service.preview_hook_install(request)
    }

    pub fn list_health_summaries(&self) -> VibexResult<Vec<vibex_core::ProviderHealthSummary>> {
        self.service.list_health_summaries()
    }

    pub fn run_health_probes(
        &self,
        request: vibex_core::ProviderRunHealthProbesRequest,
    ) -> VibexResult<vibex_core::ProviderRunHealthProbesResult> {
        let _claim = self.mutation_guard.claim("provider:health:probe")?;
        self.service.run_health_probes(request)
    }

    pub fn list_capability_summaries(
        &self,
    ) -> VibexResult<Vec<vibex_core::ProviderCapabilitySummary>> {
        self.service.list_capability_summaries()
    }

    pub fn run_capability_probes(
        &self,
        request: vibex_core::ProviderRunCapabilityProbesRequest,
    ) -> VibexResult<vibex_core::ProviderRunCapabilityProbesResult> {
        let _claim = self.mutation_guard.claim("provider:capability:probe")?;
        self.service.run_capability_probes(request)
    }

    pub fn list_usage_summaries(
        &self,
        request: vibex_core::ProviderUsageListRequest,
    ) -> VibexResult<Vec<vibex_core::ProviderUsageSummary>> {
        self.service.list_usage_summaries(request)
    }

    pub fn list_failover_recommendations(
        &self,
        request: vibex_core::ProviderFailoverRecommendationRequest,
    ) -> VibexResult<Vec<vibex_core::ProviderFailoverRecommendation>> {
        self.service.list_failover_recommendations(request)
    }

    pub fn preview_native_import(
        &self,
        request: vibex_core::ProviderNativeImportPreviewRequest,
    ) -> VibexResult<vibex_core::ProviderNativeImportPreview> {
        self.service.preview_native_import(request)
    }

    pub fn create_profile_from_import(
        &self,
        request: vibex_core::ProviderNativeImportCreateRequest,
    ) -> VibexResult<vibex_core::ProviderNativeImportCreateResult> {
        let _claim = self.mutation_guard.claim("provider:native-import:create")?;
        self.service.create_profile_from_import(request)
    }

    pub fn preview_native_export(
        &self,
        request: vibex_core::ProviderNativeExportPreviewRequest,
    ) -> VibexResult<vibex_core::ProviderNativeExportPreview> {
        self.service.preview_native_export(request)
    }

    pub fn apply_native_export(
        &self,
        request: vibex_core::ProviderNativeExportApplyRequest,
    ) -> VibexResult<vibex_core::ProviderNativeExportApplyResult> {
        let _claim = self.mutation_guard.claim("provider:native-export:apply")?;
        self.service.apply_native_export(request)
    }

    pub fn rollback_native_export(
        &self,
        request: vibex_core::ProviderNativeExportRollbackRequest,
    ) -> VibexResult<vibex_core::ProviderNativeExportRollbackResult> {
        let _claim = self
            .mutation_guard
            .claim("provider:native-export:rollback")?;
        self.service.rollback_native_export(request)
    }

    pub fn list_native_exports(
        &self,
        request: vibex_core::ProviderNativeExportListRequest,
    ) -> VibexResult<Vec<vibex_core::ProviderNativeExportRecordSummary>> {
        self.service.list_native_exports(request)
    }
}

impl ProviderHandle {
    pub fn management(&self) -> ProviderManagementFacade {
        ProviderManagementFacade {
            service: self.service(),
            runtime_probe: self.runtime_probe_service(),
            mutation_guard: self.mutation_guard.clone(),
        }
    }
}

/// A tiny process-local idempotency guard for actions that can be triggered by
/// several UI surfaces at once. Durable repository transactions remain the
/// source of truth; this guard only coalesces duplicate local clicks.
#[derive(Clone, Default)]
pub struct ManagementMutationGuard {
    active: Arc<Mutex<BTreeSet<String>>>,
}

impl ManagementMutationGuard {
    pub fn claim(&self, key: impl Into<String>) -> VibexResult<ManagementMutationClaim> {
        let key = key.into();
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !active.insert(key.clone()) {
            return Err(VibexError::conflict(
                "management_mutation_in_progress",
                "the same management mutation is already in progress",
            ));
        }
        Ok(ManagementMutationClaim {
            key,
            active: self.active.clone(),
        })
    }
}

#[derive(Debug)]
pub struct ManagementMutationClaim {
    key: String,
    active: Arc<Mutex<BTreeSet<String>>>,
}

impl Drop for ManagementMutationClaim {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.key);
    }
}

#[cfg(test)]
fn migrated(path: &Path) -> VibexResult<rusqlite::Connection> {
    let mut connection = open_database(path)?;
    if !database_is_current(&connection)? {
        apply_migrations(&mut connection)?;
    }
    Ok(connection)
}

impl ScheduledHandle {
    pub fn list(&self, request: ScheduledTaskListRequest) -> VibexResult<Vec<ScheduledTask>> {
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::list(&conn, request)
    }

    pub fn create(&self, request: ScheduledTaskCreateRequest) -> VibexResult<ScheduledTask> {
        let _claim = self.mutation_guard.claim("scheduled:create")?;
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::create(&conn, request)
    }

    pub fn update(&self, request: ScheduledTaskUpdateRequest) -> VibexResult<ScheduledTask> {
        let _claim = self
            .mutation_guard
            .claim(format!("scheduled:update:{}", request.id))?;
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::update(&conn, request)
    }

    pub fn pause(&self, task_id: &ScheduledTaskId) -> VibexResult<ScheduledTask> {
        let _claim = self
            .mutation_guard
            .claim(format!("scheduled:pause:{task_id}"))?;
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::pause(&conn, task_id)
    }

    pub fn resume(&self, task_id: &ScheduledTaskId) -> VibexResult<ScheduledTask> {
        let _claim = self
            .mutation_guard
            .claim(format!("scheduled:resume:{task_id}"))?;
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::resume(&conn, task_id)
    }

    pub fn delete(&self, task_id: &ScheduledTaskId) -> VibexResult<ScheduledTask> {
        let _claim = self
            .mutation_guard
            .claim(format!("scheduled:delete:{task_id}"))?;
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::soft_delete(&conn, task_id)
    }

    pub fn list_runs(
        &self,
        request: ScheduledTaskRunListRequest,
    ) -> VibexResult<Vec<ScheduledTaskRun>> {
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::list_runs(&conn, request)
    }

    pub fn list_attention(
        &self,
        request: ScheduledTaskAttentionListRequest,
    ) -> VibexResult<Vec<ScheduledTaskAttentionSummary>> {
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::list_attention(&conn, request)
    }

    pub fn list_audit(
        &self,
        request: ScheduledTaskAuditListRequest,
    ) -> VibexResult<Vec<ScheduledTaskAuditRecord>> {
        let conn = self.db_pool.open_migrated()?;
        ScheduledTaskRepository::list_audit(&conn, request)
    }

    /// Claims one due task through the same atomic path used by the scheduler.
    /// This is intentionally the only manual-run primitive exposed to GPUI.
    pub fn claim_due(
        &self,
        task_id: &ScheduledTaskId,
        now_ms: i64,
    ) -> VibexResult<Option<ScheduledTaskRun>> {
        let _claim = self
            .mutation_guard
            .claim(format!("scheduled:claim:{task_id}"))?;
        let mut connection = self.db_pool.open_migrated()?;
        Ok(
            ScheduledTaskRepository::claim_due(&mut connection, task_id, now_ms)?
                .map(|(_, run)| run),
        )
    }
}

impl AutomationHandle {
    fn spawn_handle(&self) -> tokio::runtime::Handle {
        tokio::runtime::Handle::try_current().unwrap_or_else(|_| self.tokio_handle.clone())
    }

    pub fn list(&self, request: AutomationGraphListRequest) -> VibexResult<Vec<AutomationGraph>> {
        let conn = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::list(&conn, request)
    }

    pub fn create(&self, request: AutomationGraphCreateRequest) -> VibexResult<AutomationGraph> {
        let _claim = self.mutation_guard.claim("automation:create")?;
        let mut connection = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::create(&mut connection, request)
    }

    pub fn update(&self, request: AutomationGraphUpdateRequest) -> VibexResult<AutomationGraph> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:update:{}", request.id))?;
        let conn = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::update(&conn, request)
    }

    pub fn replace_definition(
        &self,
        request: AutomationGraphDefinitionUpdateRequest,
    ) -> VibexResult<AutomationGraph> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:replace:{}", request.graph_id))?;
        let mut connection = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::replace_definition(
            &mut connection,
            &request.graph_id,
            request.nodes,
            request.edges,
            request.expected_version,
        )
    }

    pub fn pause(&self, graph_id: &AutomationGraphId) -> VibexResult<AutomationGraph> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:pause:{graph_id}"))?;
        self.update_status(graph_id, vibex_core::AutomationGraphStatus::Paused)
    }

    pub fn resume(&self, graph_id: &AutomationGraphId) -> VibexResult<AutomationGraph> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:resume:{graph_id}"))?;
        self.update_status(graph_id, vibex_core::AutomationGraphStatus::Active)
    }

    pub fn archive(&self, graph_id: &AutomationGraphId) -> VibexResult<AutomationGraph> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:archive:{graph_id}"))?;
        let conn = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::soft_delete(&conn, graph_id)
    }

    pub async fn start_run(
        &self,
        request: AutomationRunStartRequest,
    ) -> VibexResult<AutomationRun> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:run:{}", request.graph_id))?;
        let now_ms = request.now_ms.unwrap_or_else(vibex_core::unix_timestamp_ms);
        let (graph, run) = AutomationGraphRunner::new(&self.manager).prepare_run(request)?;
        let manager = Arc::clone(&self.manager);
        let run_for_task = run.clone();
        self.spawn_handle().spawn(async move {
            let _ = AutomationGraphRunner::new(&manager)
                .execute_run(graph, run_for_task, now_ms)
                .await;
        });
        Ok(run)
    }

    pub async fn resume_run(
        &self,
        request: AutomationRunResumeRequest,
    ) -> VibexResult<AutomationRun> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:resume-run:{}", request.run_id))?;
        let now_ms = request.now_ms.unwrap_or_else(vibex_core::unix_timestamp_ms);
        match AutomationGraphRunner::new(&self.manager).prepare_resume_run(request)? {
            vibex_agent::ResumePreparation::Finished(run) => Ok(run),
            vibex_agent::ResumePreparation::Ready {
                graph,
                run,
                initial_loopbacks,
            } => {
                let manager = Arc::clone(&self.manager);
                let run_for_task = run.clone();
                self.spawn_handle().spawn(async move {
                    let runner = AutomationGraphRunner::new(&manager);
                    let _ = runner
                        .execute_run_with_initial_loopbacks(
                            *graph,
                            run_for_task,
                            now_ms,
                            initial_loopbacks,
                        )
                        .await;
                });
                Ok(run)
            }
        }
    }

    pub fn cancel_run(&self, request: AutomationRunCancelRequest) -> VibexResult<AutomationRun> {
        let _claim = self
            .mutation_guard
            .claim(format!("automation:cancel-run:{}", request.run_id))?;
        let (canceled, active_sessions) =
            AutomationGraphRunner::new(&self.manager).cancel_run_collecting_sessions(request)?;
        if !active_sessions.is_empty() {
            let manager = Arc::clone(&self.manager);
            self.spawn_handle().spawn(async move {
                for sid in active_sessions {
                    let _ = manager.interrupt(&sid).await;
                }
            });
        }
        Ok(canceled)
    }

    /// Auto-resumes any `WaitingForApproval` workflow run blocked on
    /// `permission_request_id` after the user approves or denies it from a
    /// session, mobile device, TUI, or inbox.
    pub fn auto_resume_for_permission(
        &self,
        permission_request_id: &vibex_core::RequestId,
        note: Option<String>,
    ) {
        let Ok(Some(run_id)) = AutomationGraphRunner::new(&self.manager)
            .find_waiting_run_for_permission(permission_request_id)
        else {
            return;
        };
        let handle = self.clone();
        self.spawn_handle().spawn(async move {
            let _ = handle
                .resume_run(AutomationRunResumeRequest {
                    run_id,
                    note,
                    now_ms: None,
                })
                .await;
        });
    }

    pub fn list_runs(&self, request: AutomationRunListRequest) -> VibexResult<Vec<AutomationRun>> {
        let conn = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::list_runs(&conn, request)
    }

    pub fn list_steps(
        &self,
        request: AutomationRunStepListRequest,
    ) -> VibexResult<Vec<AutomationRunStep>> {
        let conn = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::list_run_steps(&conn, request)
    }

    fn update_status(
        &self,
        graph_id: &AutomationGraphId,
        status: vibex_core::AutomationGraphStatus,
    ) -> VibexResult<AutomationGraph> {
        let conn = self.manager.database_pool().open_migrated()?;
        AutomationGraphRepository::update(
            &conn,
            AutomationGraphUpdateRequest {
                id: graph_id.clone(),
                title: None,
                description: None,
                clear_description: false,
                project_id: None,
                clear_project_id: false,
                workspace_id: None,
                clear_workspace_id: false,
                workspace_root: None,
                workspace_mode: None,
                provider_kind: None,
                clear_provider_kind: false,
                provider_profile_id: None,
                clear_provider_profile_id: false,
                trigger: None,
                status: Some(status),
            },
        )
    }
}

static DIAGNOSTICS_EXPORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

impl DiagnosticsHandle {
    pub fn export(&self, request: DiagnosticBundleRequest) -> VibexResult<DiagnosticBundle> {
        self.service.export_bundle(request)
    }

    /// Export through an atomic temp-file rename and verify the same redaction
    /// sentinel gate used by the diagnostics smoke command.
    pub fn export_to_path(
        &self,
        request: DiagnosticBundleRequest,
        destination: impl AsRef<Path>,
    ) -> VibexResult<DiagnosticBundle> {
        let destination = destination.as_ref();
        let _claim = self.mutation_guard.claim(format!(
            "diagnostics:export:{}",
            redacted_management_fingerprint(&destination.file_name())
        ))?;
        let bundle = self.export(request)?;
        let serialized = serde_json::to_string_pretty(&bundle).map_err(|error| {
            VibexError::storage(
                "diagnostics_export_serialize_failed",
                "failed to serialize diagnostic bundle",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.classify()))
        })?;
        assert_no_sensitive_sentinels(&serialized)?;
        let _bundle_fingerprint = redacted_management_fingerprint(&bundle.metadata);
        let parent = destination.parent().ok_or_else(|| {
            VibexError::validation(
                "diagnostics_export_destination_invalid",
                "diagnostic destination must have a parent directory",
            )
        })?;
        let file_name = destination
            .file_name()
            .map(|name| name.to_string_lossy())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    "diagnostics_export_destination_invalid",
                    "diagnostic destination must include a file name",
                )
            })?;
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|_| {
                VibexError::storage(
                    "diagnostics_export_destination_create_failed",
                    "failed to create diagnostic destination directory",
                )
            })?;
        }
        let seq = DIAGNOSTICS_EXPORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp).map_err(|_| {
            VibexError::storage(
                "diagnostics_export_write_failed",
                "failed to create temporary diagnostic bundle file",
            )
        })?;
        let write_result = file
            .write_all(serialized.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all());
        drop(file);
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
            return Err(VibexError::storage(
                "diagnostics_export_write_failed",
                "failed to write diagnostic bundle",
            ));
        }
        fs::rename(&temp, destination).map_err(|_| {
            let _ = fs::remove_file(&temp);
            VibexError::storage(
                "diagnostics_export_atomic_rename_failed",
                "failed to publish diagnostic bundle",
            )
        })?;
        Ok(bundle)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupProgress {
    Validating,
    Copying,
    Verifying,
    Restoring,
    Succeeded,
}

impl BackupHandle {
    pub fn create(&self, backup_dir: impl Into<PathBuf>) -> VibexResult<BackupCreateResult> {
        let backup_dir = backup_dir.into();
        let _claim = self.mutation_guard.claim(format!(
            "backup:create:{}",
            redacted_management_fingerprint(&backup_dir.file_name())
        ))?;
        create_backup(BackupCreateRequest {
            source_db_path: self.db_path.clone(),
            backup_dir,
        })
    }

    pub fn inspect(&self, backup_dir: impl AsRef<Path>) -> VibexResult<BackupInspection> {
        inspect_backup(backup_dir.as_ref())
    }

    pub fn restore(
        &self,
        backup_dir: impl Into<PathBuf>,
        target_db_path: impl Into<PathBuf>,
    ) -> VibexResult<BackupRestoreResult> {
        let backup_dir = backup_dir.into();
        let target_db_path = target_db_path.into();
        let _claim = self.mutation_guard.claim(format!(
            "backup:restore:{}:{}",
            redacted_management_fingerprint(&backup_dir.file_name()),
            redacted_management_fingerprint(&target_db_path.file_name())
        ))?;
        restore_backup(BackupRestoreRequest {
            backup_dir,
            target_db_path,
        })
    }
}

impl crate::RemoteHandle {
    pub fn create_pairing_code(
        &self,
        request: RemoteCreatePairingCodeRequest,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        let _claim = self.mutation_guard.claim("remote:pairing:create")?;
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::create_pairing_code(&connection, request)
    }

    /// Mints a code that pairs a compute worker and nothing else (the
    /// "Add compute worker" action). Client pairing never produces one.
    pub fn create_compute_worker_pairing_code(
        &self,
        ttl_ms: Option<u32>,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        let _claim = self
            .mutation_guard
            .claim("remote:pairing:create-compute-worker")?;
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::create_compute_worker_pairing_code(&connection, ttl_ms)
    }

    pub fn create_pairing_offer(
        &self,
        request: RemoteCreatePairingOfferRequest,
    ) -> VibexResult<RemoteCreatePairingOfferResponse> {
        let _claim = self.mutation_guard.claim("remote:pairing-offer:create")?;
        self.gateway.create_pairing_offer(request)
    }

    pub fn cancel_pairing_offer(
        &self,
        request: RemoteCancelPairingOfferRequest,
    ) -> VibexResult<RemotePairingOfferSummary> {
        let _claim = self
            .mutation_guard
            .claim(format!("remote:pairing-offer:cancel:{}", request.offer_id))?;
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::cancel_pairing_offer(&connection, request)
    }

    pub fn list_devices(&self) -> VibexResult<Vec<RemoteDeviceDetail>> {
        let connection = self.db_pool.open_migrated()?;
        Ok(RemoteDeviceRepository::list(&connection)?
            .into_iter()
            .map(|record| record.detail)
            .collect())
    }

    pub fn revoke_device(
        &self,
        request: RemoteRevokeDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let _claim = self
            .mutation_guard
            .claim(format!("remote:revoke:{}", request.device_id))?;
        let connection = self.db_pool.open_migrated()?;
        let device_id = request.device_id.clone();
        let revoked = RemoteTrustService::revoke_device(&connection, request)?;
        self.gateway.disconnect_device(&device_id);
        Ok(revoked)
    }

    /// Forgets a paired client, revoking its grant first when it still holds
    /// one. Disconnecting is unconditional because it is a no-op for a device
    /// that is not connected.
    pub fn delete_device(
        &self,
        request: RemoteDeleteDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let _claim = self
            .mutation_guard
            .claim(format!("remote:delete:{}", request.device_id))?;
        let connection = self.db_pool.open_migrated()?;
        let device_id = request.device_id.clone();
        let deleted = RemoteTrustService::delete_device(&connection, request)?;
        self.gateway.disconnect_device(&device_id);
        Ok(deleted)
    }

    /// Returns a revoked device to service with the grant it already holds.
    pub fn restore_device(
        &self,
        request: RemoteRestoreDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let _claim = self
            .mutation_guard
            .claim(format!("remote:restore:{}", request.device_id))?;
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::restore_device(&connection, request)
    }

    /// Renames a paired device in this runtime's trust store.
    ///
    /// The runtime is the authority for the name, so the renamed device reads it
    /// back from the handshake rather than keeping a second copy.
    pub fn rename_device(
        &self,
        request: RemoteRenameDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let _claim = self
            .mutation_guard
            .claim(format!("remote:rename-device:{}", request.device_id))?;
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::rename_device(&connection, request)
    }

    /// Renames this runtime.
    ///
    /// The new name is stored with the authority and published to every client,
    /// so this is the desktop-hosted runtime's half of the rename contract.
    pub fn rename_runtime(&self, display_name: &str) -> VibexResult<String> {
        let _claim = self.mutation_guard.claim("remote:rename-runtime")?;
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::rename_runtime(&connection, display_name)?;
        RemoteTrustService::runtime_display_name(&connection, &self.config.service_name)
    }

    /// The name this runtime currently publishes.
    pub fn runtime_display_name(&self) -> VibexResult<String> {
        let connection = self.db_pool.open_migrated()?;
        RemoteTrustService::runtime_display_name(&connection, &self.config.service_name)
    }

    /// Device ids that hold a live connection right now, for the device list's
    /// presence indicator.
    pub fn connected_device_ids(&self) -> Vec<DeviceId> {
        self.gateway.connected_device_ids()
    }

    pub fn list_audit(
        &self,
        request: RemoteAuditListRequest,
    ) -> VibexResult<Vec<RemoteAuditRecord>> {
        let connection = self.db_pool.open_migrated()?;
        RemoteAuditRepository::list(&connection, &request)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalOpenUrl {
    pub url: String,
}

/// Validates the v1 GPUI external-open boundary. No network probe or embedded
/// surface is allocated here; the caller may pass the validated URL to the OS.
pub fn validate_external_open_url(value: &str) -> VibexResult<ExternalOpenUrl> {
    let url = Url::parse(value.trim()).map_err(|_| {
        VibexError::validation(
            "external_url_invalid",
            "URL must be a valid HTTP or HTTPS URL",
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(VibexError::validation(
            "external_url_invalid",
            "URL must use HTTP or HTTPS and include a host",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(VibexError::validation(
            "external_url_credentials_rejected",
            "URLs must not contain embedded credentials",
        ));
    }
    Ok(ExternalOpenUrl {
        url: url.to_string(),
    })
}

/// A bounded, deterministic fingerprint useful for management mutation traces.
/// It intentionally accepts only redacted metadata and never secret values.
pub fn redacted_management_fingerprint<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_open_accepts_http_and_rejects_credentials_or_non_http() {
        assert_eq!(
            validate_external_open_url("https://example.invalid/docs")
                .unwrap()
                .url,
            "https://example.invalid/docs"
        );
        assert_eq!(
            validate_external_open_url("file:///tmp/secret")
                .unwrap_err()
                .code,
            "external_url_invalid"
        );
        assert_eq!(
            validate_external_open_url("https://user:pass@example.invalid/")
                .unwrap_err()
                .code,
            "external_url_credentials_rejected"
        );
    }

    #[test]
    fn mutation_guard_coalesces_duplicate_claims_and_releases_on_drop() {
        let guard = ManagementMutationGuard::default();
        let claim = guard.claim("scheduled:pause:test").unwrap();
        assert_eq!(
            guard.claim("scheduled:pause:test").unwrap_err().code,
            "management_mutation_in_progress"
        );
        drop(claim);
        assert!(guard.claim("scheduled:pause:test").is_ok());
    }

    #[test]
    fn redacted_fingerprint_is_stable_and_bounded() {
        let first = redacted_management_fingerprint(&serde_json::json!({
            "status": "ready",
            "secret": "must-not-be-logged"
        }));
        let second = redacted_management_fingerprint(&serde_json::json!({
            "status": "ready",
            "secret": "must-not-be-logged"
        }));
        assert_eq!(first, second);
        assert_eq!(first.len(), 16);
        assert!(!first.contains("must-not"));
    }

    #[test]
    fn provider_facade_exposes_exact_projection_capability_and_preview() {
        let directory = tempfile::tempdir().unwrap();
        let service =
            vibex_config_switch::ProviderConfigService::new(directory.path().join("vibex.db"));
        let runtime_probe = Arc::new(vibex_agent_acp::AcpRuntimeClient::new(service.clone()))
            .runtime_probe_service();
        let facade = ProviderManagementFacade {
            service,
            runtime_probe,
            mutation_guard: ManagementMutationGuard::default(),
        };
        let agent_id = vibex_core::AgentId::parse("codex").unwrap();
        let legacy = facade
            .service
            .create_profile(vibex_core::ProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                kind: vibex_core::ProviderKind::Codex,
                display_name: "Facade projection".to_string(),
                account_alias: None,
                base_url: Some("https://api.example.invalid/v1".to_string()),
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(vibex_core::ProviderOptions::empty()),
                secret_references: Vec::new(),
            })
            .unwrap();
        let binding = facade
            .list_agent_model_provider_bindings(vibex_core::AgentModelProviderBindingListRequest {
                agent_id: Some(agent_id.clone()),
                model_provider_profile_id: None,
            })
            .unwrap()
            .into_iter()
            .find(|binding| binding.legacy_provider_profile_id.as_ref() == Some(&legacy.id))
            .unwrap();
        let runtime = facade
            .list_agent_runtime_profiles(&agent_id)
            .unwrap()
            .into_iter()
            .find(|runtime| runtime.id == binding.runtime_profile_id)
            .unwrap();

        let capability = facade
            .agent_provider_projection_capability(
                vibex_core::AgentProviderProjectionCapabilityRequest {
                    runtime_profile_id: runtime.id,
                    binding_id: Some(binding.id.clone()),
                },
            )
            .unwrap();
        assert_eq!(
            capability.descriptor_id.as_ref().map(|id| id.as_str()),
            Some(vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID)
        );
        assert_eq!(capability.descriptor_version, "1");

        let preview = facade
            .preview_agent_provider_projection(vibex_core::AgentProviderProjectionPreviewRequest {
                binding_id: binding.id,
                workspace_key: "facade-workspace".to_string(),
            })
            .unwrap();
        assert_eq!(
            preview.descriptor_id.as_str(),
            vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID
        );
        assert_eq!(preview.overlay_files[0].relative_path, "config.toml");
    }

    #[test]
    fn diagnostics_export_to_tmp_destination_sets_0600_and_cleans_up_on_error() {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("vibex.db");
        let _ = migrated(&db_path).unwrap();
        let handle = DiagnosticsHandle {
            service: vibex_diagnostics::DiagnosticBundleService::new(
                vibex_diagnostics::DiagnosticBundleServiceConfig::new(db_path),
            ),
            mutation_guard: ManagementMutationGuard::default(),
        };

        // Exporting directly to a `.tmp` destination must not collide with its own temp file.
        let export_dir = directory.path().join("exports");
        let destination = export_dir.join("bundle.tmp");
        let exported = handle
            .export_to_path(
                DiagnosticBundleRequest {
                    record_limit: Some(10),
                    include_smoke_references: Some(false),
                },
                &destination,
            )
            .expect("export to .tmp destination should succeed");

        let written = fs::read_to_string(&destination).unwrap();
        let parsed: DiagnosticBundle = serde_json::from_str(&written).unwrap();
        assert_eq!(parsed.metadata, exported.metadata);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&destination).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let entries: Vec<String> = fs::read_dir(&export_dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["bundle.tmp".to_string()]);

        // Rename error (destination is an existing directory) must clean up the unique sibling temp file.
        let dir_destination = export_dir.join("existing-dir");
        fs::create_dir_all(&dir_destination).unwrap();
        let err = handle
            .export_to_path(
                DiagnosticBundleRequest {
                    record_limit: Some(10),
                    include_smoke_references: Some(false),
                },
                &dir_destination,
            )
            .expect_err("export onto existing directory must fail rename");
        assert_eq!(err.code, "diagnostics_export_atomic_rename_failed");

        let leftover_tmp = fs::read_dir(&export_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !leftover_tmp,
            "failed diagnostics export must leave zero .tmp. files behind"
        );
    }

    #[test]
    fn management_mutation_guard_recovers_from_poisoned_active_mutex() {
        let guard = ManagementMutationGuard::default();
        let _ = std::thread::spawn({
            let active = Arc::clone(&guard.active);
            move || {
                let mut set = active.lock().unwrap();
                set.insert("stale-key".to_string());
                panic!("intentional active mutex poison");
            }
        })
        .join();
        assert!(guard.active.is_poisoned());

        let claim = guard
            .claim("fresh-key")
            .expect("claim must recover from poisoned mutex");
        let conflict = guard
            .claim("fresh-key")
            .expect_err("duplicate claim must still report conflict");
        assert_eq!(conflict.code, "management_mutation_in_progress");

        drop(claim);
        guard
            .claim("fresh-key")
            .expect("drop must release key even after poison recovery");
    }

    #[test]
    fn automation_handle_runs_and_resumes_from_non_tokio_thread() {
        use std::task::{Context, Poll, Waker};
        use std::time::{Duration, Instant};

        fn poll_immediate<F: Future>(future: F) -> F::Output {
            let mut future = std::pin::pin!(future);
            let mut cx = Context::from_waker(Waker::noop());
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => output,
                Poll::Pending => panic!("automation handle start/resume unexpectedly pended"),
            }
        }

        fn wait_for_run_status(
            handle: &AutomationHandle,
            graph_id: &AutomationGraphId,
            run_id: &vibex_core::AutomationRunId,
            expected: vibex_core::AutomationRunStatus,
        ) -> AutomationRun {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let runs = handle
                    .list_runs(AutomationRunListRequest {
                        graph_id: Some(graph_id.clone()),
                        status: None,
                        limit: Some(10),
                    })
                    .expect("list runs");
                if let Some(run) = runs.into_iter().find(|r| r.id == *run_id)
                    && run.status == expected
                {
                    return run;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for automation run {run_id} to reach {expected:?}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        let directory = tempfile::tempdir().expect("tempdir");
        let workspace_dir = directory.path().join("workspace");
        fs::create_dir_all(&workspace_dir).expect("create workspace");
        fs::write(workspace_dir.join("marker.txt"), "ok").expect("write marker");
        let db_path = directory.path().join("vibex.db");
        let conn = migrated(&db_path).expect("migrate db");
        let (project, workspace) = vibex_db::WorkspaceRepository::ensure(
            &conn,
            &workspace_dir,
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .expect("ensure workspace");
        let session_id = vibex_core::VibexSessionId::new();
        let session = vibex_core::AgentSession {
            id: session_id.clone(),
            title: "Automation approval test".to_string(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").expect("agent id"),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            last_message_at_ms: 1_000,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        };
        vibex_db::SessionRepository::insert(&conn, &session).expect("insert session");
        drop(conn);

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("build tokio runtime");
        let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).expect("agent manager"));
        let handle = AutomationHandle {
            db_path: db_path.clone(),
            manager,
            tokio_handle: runtime.handle().clone(),
            mutation_guard: ManagementMutationGuard::default(),
        };

        let check_graph = handle
            .create(AutomationGraphCreateRequest {
                title: "Off-Tokio file check".to_string(),
                description: None,
                project_id: Some(project.id.clone()),
                workspace_id: Some(workspace.id.clone()),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: workspace.mode,
                provider_kind: Some(vibex_core::ProviderKind::Codex),
                provider_profile_id: None,
                trigger: vibex_core::AutomationGraphTrigger::Manual,
                nodes: vec![vibex_core::AutomationNodeCreateRequest {
                    id: None,
                    kind: vibex_core::AutomationNodeKind::FileCheck,
                    title: "Check marker".to_string(),
                    config: vibex_core::AutomationNodeConfig::FileCheck(
                        vibex_core::AutomationFileCheckConfig {
                            path_pattern: "marker.txt".to_string(),
                            condition: "exists".to_string(),
                        },
                    ),
                    position: None,
                }],
                edges: Vec::new(),
            })
            .expect("create check graph");

        let gate_id = vibex_core::AutomationNodeId::new();
        let file_id = vibex_core::AutomationNodeId::new();
        let approval_graph = handle
            .create(AutomationGraphCreateRequest {
                title: "Off-Tokio approval workflow".to_string(),
                description: None,
                project_id: Some(project.id.clone()),
                workspace_id: Some(workspace.id.clone()),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: workspace.mode,
                provider_kind: Some(vibex_core::ProviderKind::Codex),
                provider_profile_id: None,
                trigger: vibex_core::AutomationGraphTrigger::Manual,
                nodes: vec![
                    vibex_core::AutomationNodeCreateRequest {
                        id: Some(gate_id.clone()),
                        kind: vibex_core::AutomationNodeKind::ApprovalGate,
                        title: "Approve".to_string(),
                        config: vibex_core::AutomationNodeConfig::ApprovalGate(
                            vibex_core::AutomationApprovalGateConfig {
                                title: "Approve step".to_string(),
                                details: "Continue after approval".to_string(),
                                risk_category: vibex_core::PermissionRiskCategory::Command,
                                allowed_responses: vec![
                                    vibex_core::PermissionResponseKind::Approve,
                                    vibex_core::PermissionResponseKind::Deny,
                                ],
                            },
                        ),
                        position: None,
                    },
                    vibex_core::AutomationNodeCreateRequest {
                        id: Some(file_id.clone()),
                        kind: vibex_core::AutomationNodeKind::FileCheck,
                        title: "Check marker".to_string(),
                        config: vibex_core::AutomationNodeConfig::FileCheck(
                            vibex_core::AutomationFileCheckConfig {
                                path_pattern: "marker.txt".to_string(),
                                condition: "exists".to_string(),
                            },
                        ),
                        position: None,
                    },
                ],
                edges: vec![vibex_core::AutomationEdgeCreateRequest {
                    source_node_id: gate_id.clone(),
                    target_node_id: file_id,
                    condition: vibex_core::AutomationEdgeCondition {
                        kind: vibex_core::AutomationEdgeConditionKind::OnApproval,
                        expression: None,
                        max_retries: None,
                    },
                }],
            })
            .expect("create approval graph");

        let seed_waiting_run = |approved: bool, now_ms: i64| {
            let conn = migrated(&db_path).expect("open db");
            let perm_id = vibex_core::RequestId::new();
            vibex_db::PermissionRepository::insert_request(
                &conn,
                &vibex_core::PermissionRequest {
                    id: perm_id.clone(),
                    session_id: session_id.clone(),
                    project_id: Some(project.id.clone()),
                    workspace_id: Some(workspace.id.clone()),
                    provider_request_id: Some(format!("automation:{now_ms}")),
                    risk_category: vibex_core::PermissionRiskCategory::Command,
                    title: "Approve step".to_string(),
                    details: Vec::new(),
                    allowed_responses: vec![
                        vibex_core::PermissionResponseKind::Approve,
                        vibex_core::PermissionResponseKind::Deny,
                    ],
                    response_options: Vec::new(),
                    status: vibex_core::PermissionRequestStatus::Pending,
                    requested_at_ms: now_ms,
                    expires_at_ms: None,
                },
            )
            .expect("insert permission request");
            if approved {
                vibex_db::PermissionRepository::resolve(
                    &conn,
                    &vibex_core::PermissionResolution {
                        request_id: perm_id.clone(),
                        session_id: session_id.clone(),
                        response: vibex_core::PermissionResponseKind::Approve,
                        responder_device_id: None,
                        provider_resolution_id: None,
                        note: None,
                        resolved_at_ms: now_ms + 10,
                        responder: Some(vibex_core::ApprovalResponder::Human),
                    },
                )
                .expect("resolve permission request");
            }
            let run = AutomationGraphRepository::create_run(
                &conn,
                vibex_core::AutomationRunCreateRequest {
                    graph_id: approval_graph.id.clone(),
                    status: vibex_core::AutomationRunStatus::WaitingForApproval,
                    trigger: vibex_core::AutomationRunTrigger::Manual,
                    scheduled_task_id: None,
                    session_id: Some(session_id.clone()),
                    input: None,
                    started_at_ms: Some(now_ms),
                    ended_at_ms: None,
                    error_code: None,
                    error_message: None,
                    redacted_diagnostics: Vec::new(),
                },
            )
            .expect("create waiting run");
            AutomationGraphRepository::create_run_step(
                &conn,
                vibex_core::AutomationRunStepCreateRequest {
                    run_id: run.id.clone(),
                    node_id: gate_id.clone(),
                    status: vibex_core::AutomationRunStepStatus::WaitingForApproval,
                    session_id: Some(session_id.clone()),
                    permission_request_id: Some(perm_id.clone()),
                    attempt: 1,
                    output_summary: None,
                    started_at_ms: Some(now_ms),
                    ended_at_ms: None,
                    error_code: None,
                    error_message: None,
                    redacted_diagnostics: Vec::new(),
                },
            )
            .expect("create waiting step");
            (run.id, perm_id)
        };

        let (resume_run_id, _) = seed_waiting_run(true, 2_000);
        let (auto_resume_run_id, auto_resume_perm_id) = seed_waiting_run(true, 3_000);
        let (cancel_run_id, _) = seed_waiting_run(false, 4_000);

        // Run start_run, resume_run, auto_resume_for_permission, and cancel_run
        // from a plain thread with no ambient Tokio runtime context.
        let handle_for_thread = handle.clone();
        let check_graph_id = check_graph.id.clone();
        let approval_graph_id = approval_graph.id.clone();
        std::thread::spawn(move || {
            assert!(
                tokio::runtime::Handle::try_current().is_err(),
                "test thread must have no ambient Tokio runtime"
            );

            // 1. start_run off-Tokio executes background task to completion.
            let started = poll_immediate(handle_for_thread.start_run(AutomationRunStartRequest {
                graph_id: check_graph_id.clone(),
                trigger: vibex_core::AutomationRunTrigger::Manual,
                scheduled_task_id: None,
                input: None,
                retry_from_run_id: None,
                from_node_id: None,
                now_ms: Some(1_000),
            }))
            .expect("start_run should not require an ambient Tokio reactor");
            wait_for_run_status(
                &handle_for_thread,
                &check_graph_id,
                &started.id,
                vibex_core::AutomationRunStatus::Succeeded,
            );

            // 2. resume_run off-Tokio executes remaining graph to completion.
            poll_immediate(handle_for_thread.resume_run(AutomationRunResumeRequest {
                run_id: resume_run_id.clone(),
                note: None,
                now_ms: Some(2_200),
            }))
            .expect("resume_run should not require an ambient Tokio reactor");
            wait_for_run_status(
                &handle_for_thread,
                &approval_graph_id,
                &resume_run_id,
                vibex_core::AutomationRunStatus::Succeeded,
            );

            // 3. auto_resume_for_permission off-Tokio resumes via runtime handle.
            handle_for_thread
                .auto_resume_for_permission(&auto_resume_perm_id, Some("auto resume".to_string()));
            wait_for_run_status(
                &handle_for_thread,
                &approval_graph_id,
                &auto_resume_run_id,
                vibex_core::AutomationRunStatus::Succeeded,
            );

            // 4. cancel_run off-Tokio marks run canceled and schedules interrupt.
            let canceled = handle_for_thread
                .cancel_run(AutomationRunCancelRequest {
                    run_id: cancel_run_id,
                    now_ms: Some(4_100),
                    reason: Some("canceled off-tokio".to_string()),
                })
                .expect("cancel_run off-tokio");
            assert_eq!(canceled.status, vibex_core::AutomationRunStatus::Canceled);
        })
        .join()
        .expect("off-tokio workflow test thread should not panic");

        runtime.shutdown_timeout(Duration::from_secs(2));
    }
}
