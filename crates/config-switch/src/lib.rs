use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::Component;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use semver::Version;
use vibex_core::{
    AcpAgentCatalogEntry, AcpProcessStrategy, AcpProviderCatalogListResponse,
    AcpProviderCatalogPreset, AcpProviderConfig, AcpProviderEnvReference, AcpProviderEnvSource,
    AcpProviderProfileCreateRequest, AcpProviderProfileUpdateRequest,
    AgentAuthEnvironmentUpdateRequest, AgentCatalogListResponse, AgentCommandConfig, AgentConfig,
    AgentConfigStatus, AgentDefinition, AgentDiscoveryRecord, AgentId, AgentInstallStatus,
    AgentListRequest, AgentListResponse, AgentManagedInstallProgress, AgentManagedInstallStatus,
    AgentModelProviderDefaultRequest, AgentModelProviderDefaultSelection,
    AgentModelProviderDisplayOrderEntry, AgentModelProviderDisplayOrderSetRequest,
    AgentModelProviderDisplayOrderSetResponse, AgentModelProviderDraftFetchModelsRequest,
    AgentModelProviderDraftFetchModelsResponse, AgentModelProviderFailoverEntry,
    AgentModelProviderFailoverListRequest, AgentModelProviderFailoverListResponse,
    AgentModelProviderFailoverSetRequest, AgentModelProviderProfile,
    AgentModelProviderProfileCreateRequest, AgentModelProviderProfileDeleteRequest,
    AgentModelProviderProfileFetchModelsRequest, AgentModelProviderProfileFetchModelsResponse,
    AgentModelProviderProfileListRequest, AgentModelProviderProfileListResponse,
    AgentModelProviderProfileSecretValueRequest, AgentModelProviderProfileSecretValueResponse,
    AgentModelProviderProfileSecretValueUpdateRequest, AgentModelProviderProfileTestRequest,
    AgentModelProviderProfileTestResult, AgentModelProviderProfileUpdateRequest,
    AgentModelProviderSetDefaultRequest, AgentModelProviderTestStatus, AgentProgramPreference,
    AgentRefreshSnapshotRequest, AgentRefreshSnapshotResponse, AgentRuntimeKind,
    AgentRuntimeStatus, AgentSnapshotEntry, AgentUpdateConfigRequest, CustomAgentCreateRequest,
    CustomAgentDeleteRequest, Hook, HookCreateRequest, HookDeleteRequest, HookInstallPreview,
    HookInstallPreviewRequest, HookInstallState, HookUpdateRequest, McpSecretTarget, McpServer,
    McpServerAgentMatrix, McpServerAgentMatrixListRequest, McpServerCreateRequest,
    McpServerDeleteRequest, McpServerDiscoverRequest, McpServerDiscovery,
    McpServerDiscoveryResponse, McpServerEnvEntry, McpServerForAgentListRequest,
    McpServerHeaderEntry, McpServerImportRequest, McpServerImportResult, McpServerProviderMatrix,
    McpServerSecretReferenceCreateRequest, McpServerSetAgentMatrixRequest,
    McpServerSetProviderMatrixRequest, McpServerTransportKind, McpServerUpdateRequest,
    McpServerValidateRequest, McpServerValidationResult, McpServerValidationStatus, Prompt,
    PromptCreateRequest, PromptDeleteRequest, PromptUpdateRequest, PromptUsage,
    PromptUsageRecordRequest, PromptValidateRequest, PromptValidationResult,
    PromptValidationStatus, ProviderBindingMetadata, ProviderCapabilities,
    ProviderCapabilityProbeResult, ProviderCapabilityProbeStatus, ProviderCapabilitySummary,
    ProviderConfiguredModel, ProviderDefaultScopeKind, ProviderFailoverRecommendation,
    ProviderFailoverRecommendationReason, ProviderFailoverRecommendationRequest,
    ProviderFailoverRecommendationStatus, ProviderHealthProbeKind, ProviderHealthProbeResult,
    ProviderHealthStatus, ProviderHealthSummary, ProviderInjectionField,
    ProviderInjectionOverlayFile, ProviderInjectionPreview, ProviderInjectionPreviewRequest,
    ProviderInjectionStrategy, ProviderKind, ProviderOptions, ProviderProfile,
    ProviderProfileCreateRequest, ProviderProfileDefaultScope, ProviderProfileDefaultSelection,
    ProviderProfileDeleteRequest, ProviderProfileDuplicateRequest, ProviderProfileId,
    ProviderProfileSetDefaultRequest, ProviderProfileStatus, ProviderProfileUpdateRequest,
    ProviderRunCapabilityProbesRequest, ProviderRunCapabilityProbesResult,
    ProviderRunHealthProbesRequest, ProviderRunHealthProbesResult, ProviderSecretBackend,
    ProviderSecretKind, ProviderSecretReference, ProviderSecretReferenceCreateRequest,
    ProviderSecretSetupState, ProviderUsageBalance, ProviderUsageListRequest, ProviderUsageRecord,
    ProviderUsageSummary, RequestId, ResolvedAgentProgramOrigin, ResourceAgentMatrixSourceKind,
    ResourceDiscoveryStatus, Skill, SkillAgentMatrix, SkillAgentMatrixListRequest,
    SkillCreateRequest, SkillDeleteRequest, SkillDiscoverRequest, SkillDiscovery,
    SkillDiscoveryResponse, SkillForAgentListRequest, SkillImportRequest, SkillImportResult,
    SkillProviderMatrix, SkillSetAgentMatrixRequest, SkillSetProviderMatrixRequest,
    SkillSourceKind, SkillUpdateRequest, SkillValidateRequest, SkillValidationResult,
    SkillValidationStatus, VibexError, VibexResult, acp_agent_catalog_entries,
    builtin_agent_definitions, custom_agent_definition, unix_timestamp_ms,
};
use vibex_db::{
    AgentAuthCatalogSnapshotRepository, AgentConfigRepository,
    AgentDefaultModelProviderProfileRepository, AgentDiscoveryRepository,
    AgentManagedInstallationRecord, AgentManagedInstallationRepository,
    AgentModelProviderDisplayOrderRepository, AgentModelProviderFailoverRepository,
    AgentRuntimeOptionSnapshotRepository, CustomAgentDefinitionRepository, HookRepository,
    McpServerRepository, PromptRepository, PromptUsageRepository, ProviderCapabilityRepository,
    ProviderDefaultProfileRepository, ProviderHealthRepository, ProviderInjectionPreviewRepository,
    ProviderModelRuntimeOptionSnapshotRepository, ProviderProfileRepository,
    ProviderSecretReferenceRepository, ProviderUsageRepository, SkillRepository, apply_migrations,
    database_is_current, open_database,
};

pub mod computer_skill;
mod market;
pub mod mcp_delivery;
mod model_gateway;
mod model_route;
mod model_source;
mod native_export;
mod native_import;
mod native_surface;
pub mod plugin;
pub mod plugin_authoring;
pub mod plugin_bytecode_cache;
mod plugin_market;
pub mod plugin_mcp_pool;
pub mod plugin_publish;
pub mod plugin_sourcemap;
pub mod program_resolution;
mod provider_projection;
pub use model_gateway::*;
pub use plugin::{
    ActivePluginGatewayWasmFilter, EnabledPluginThemeSource,
    OFFICIAL_PLUGIN_CATALOG_PUBLIC_KEY_B64, PluginConfigService,
};
pub use plugin_authoring::{
    BUILTIN_PLUGIN_DEV_SKILL_ID, BUILTIN_PLUGIN_DEV_SKILL_MARKDOWN, ExposedPluginAgentTool,
    PluginPublishDraftPreview, PluginScaffoldRequest, PluginScaffoldResult, PluginStarterTemplate,
    VIBEX_PLUGIN_API_DTS, VIBEX_PLUGIN_UI_DTS, canonical_plugin_tool_name,
    is_mutating_plugin_authoring_tool, is_plugin_authoring_tool, plugin_authoring_tool_definitions,
    validate_agent_tool_arguments,
};
pub use plugin_bytecode_cache::{CompiledPluginBytecode, PluginBytecodeCache};
pub use plugin_market::{PluginAdvisoryPollResult, PluginAutoUpdatePollResult};
pub use plugin_mcp_pool::{
    PluginMcpSessionPool, StdioSandboxBackend, build_hardened_stdio_command,
    detect_stdio_sandbox_backend,
};
pub use plugin_publish::{
    DEFAULT_GITHUB_OAUTH_CLIENT_ID, DeterministicPluginArchive, PLUGIN_PUBLISHER_SECRET_KEY,
    build_deterministic_vbxpkg,
};
pub use plugin_sourcemap::{
    MAX_PLUGIN_SOURCEMAP_BYTES, PluginSourceMap, ResolvedSourceLocation,
    remap_plugin_error_with_sourcemap,
};
pub use program_resolution::{
    ResolvedAgentProgram, apply_user_cli_compatibility_policy,
    check_user_cli_version_compatibility, classify_cli_install_method, host_shell_env_var,
    host_shell_env_vars, host_shell_search_paths, is_macos_gui_app_binary, resolve_agent_program,
    resolve_codex_native_binary, resolve_user_native_cli_path, set_host_shell_env_vars,
    set_host_shell_search_paths,
};
pub use provider_projection::*;
pub mod secrets;
mod skill_bundle;
pub mod skills;
pub mod terminal_mcp;

pub const CODEX_MODEL_PROVIDER_ID_OPTION_KEY: &str = "codexModelProviderId";
pub const CODEX_MODEL_PROVIDER_CONFIG_TOML_OPTION_KEY: &str = "codexModelProviderConfigToml";
pub const CODEX_API_KEY_ENV_OPTION_KEY: &str = "codexApiKeyEnvKey";
pub const CODEX_NATIVE_MODEL_PROVIDER_OPTION_KEY: &str = "nativeModelProvider";

#[derive(Clone)]
pub struct CodexProviderRuntimeConfig {
    pub model: Option<String>,
    pub model_provider_id: String,
    pub provider_config_toml: Option<String>,
    pub provider_config_toml_keys: Vec<String>,
    pub base_url: Option<String>,
    pub wire_api: Option<String>,
    pub api_key_env_key: String,
    pub api_key: Option<String>,
}

/// Runtime listener invoked after a Provider Profile create/update readback or
/// delete commit succeeds. Implementations must be non-blocking and must not
/// attempt to participate in the completed persistence operation.
pub trait ProviderProfileChangeListener: Send + Sync {
    fn on_provider_profile_saved(
        &self,
        provider_profile_id: &ProviderProfileId,
        profile_updated_at_ms: i64,
    );

    fn on_provider_profile_deleted(&self, _provider_profile_id: &ProviderProfileId) {}

    fn on_agent_config_updated(&self, _agent_id: &AgentId) {}
}

/// A built-in Agent whose user-installed CLI or ACP binary was discovered on
/// the local host during decoupled candidate scanning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBuiltinAgentCandidate {
    pub agent_id: AgentId,
    pub binary_path: String,
    pub install_method: vibex_core::CliInstallMethod,
    pub already_added: bool,
    pub eligible_for_auto_add: bool,
}

#[derive(Clone)]
pub struct ProviderConfigService {
    db_path: PathBuf,
    profile_change_listeners: Vec<Arc<dyn ProviderProfileChangeListener>>,
    managed_install_progress: Arc<Mutex<BTreeMap<AgentId, AgentManagedInstallProgress>>>,
}

impl std::fmt::Debug for ProviderConfigService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProviderConfigService")
            .field("db_path", &self.db_path)
            .field(
                "profile_change_listener_count",
                &self.profile_change_listeners.len(),
            )
            .finish()
    }
}

impl ProviderConfigService {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: db_path.into(),
            profile_change_listeners: Vec::new(),
            managed_install_progress: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn set_managed_install_progress(
        &self,
        agent_id: &AgentId,
        progress: AgentManagedInstallProgress,
    ) {
        let mut guard = self
            .managed_install_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(agent_id.clone(), progress);
    }

    pub fn clear_managed_install_progress(&self, agent_id: &AgentId) {
        let mut guard = self
            .managed_install_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(agent_id);
    }

    pub fn managed_install_progress(
        &self,
        agent_id: &AgentId,
    ) -> Option<AgentManagedInstallProgress> {
        self.managed_install_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(agent_id)
            .cloned()
    }

    fn all_managed_install_progress(&self) -> BTreeMap<AgentId, AgentManagedInstallProgress> {
        self.managed_install_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn with_profile_change_listener(
        mut self,
        listener: Arc<dyn ProviderProfileChangeListener>,
    ) -> Self {
        self.profile_change_listeners.push(listener);
        self
    }

    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    fn notify_profile_saved(&self, profile: &ProviderProfile) {
        for listener in &self.profile_change_listeners {
            listener.on_provider_profile_saved(&profile.id, profile.updated_at_ms);
        }
    }

    fn notify_profile_deleted(&self, provider_profile_id: &ProviderProfileId) {
        for listener in &self.profile_change_listeners {
            listener.on_provider_profile_deleted(provider_profile_id);
        }
    }

    fn notify_agent_config_updated(&self, agent_id: &AgentId) {
        for listener in &self.profile_change_listeners {
            listener.on_agent_config_updated(agent_id);
        }
    }

    pub fn list_agents(&self, request: AgentListRequest) -> VibexResult<AgentListResponse> {
        self.list_agents_with_discovery(request, true)
    }

    /// Lists Agents from the discoveries already stored on disk.
    ///
    /// The Config Center bundle is assembled on every mutation. Discovery is
    /// refreshed when the page opens and when an Agent mutation asks for it;
    /// a read-only snapshot can use the rows that wrote instead of re-probing
    /// every CLI and rewriting discovery on each read.
    pub fn list_agents_cached(&self, request: AgentListRequest) -> VibexResult<AgentListResponse> {
        self.list_agents_with_discovery(request, false)
    }

    fn list_agents_with_discovery(
        &self,
        request: AgentListRequest,
        refresh_discovery: bool,
    ) -> VibexResult<AgentListResponse> {
        let conn = self.open_connection()?;
        let definitions = agent_definitions(&conn)?;
        let configs = AgentConfigRepository::list(&conn)?;
        let managed_installations = AgentManagedInstallationRepository::list(&conn)?
            .into_iter()
            .map(|record| (record.agent_id.clone(), record))
            .collect::<HashMap<_, _>>();
        let mut discoveries =
            AgentDiscoveryRepository::latest_by_agent(&conn, DEFAULT_AGENT_CWD_SCOPE)?;
        if refresh_discovery {
            let snapshots = build_agent_snapshots(
                definitions.clone(),
                configs.clone(),
                discoveries.clone(),
                &managed_installations,
            );
            refresh_changed_agent_discoveries(&conn, &snapshots, &mut discoveries)?;
        }
        let mut snapshots =
            build_agent_snapshots(definitions, configs, discoveries, &managed_installations);
        let active_progress = self.all_managed_install_progress();
        if !active_progress.is_empty() {
            for snapshot in &mut snapshots {
                if let Some(progress) = active_progress.get(&snapshot.id) {
                    apply_live_managed_install_progress(snapshot, progress.clone());
                }
            }
        }
        let agents = if request.include_disabled {
            snapshots
        } else {
            snapshots
                .into_iter()
                .filter(|agent| agent.added && agent.enabled && agent.installed)
                .collect()
        };
        Ok(AgentListResponse { agents })
    }

    pub fn agent_program_preference(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<AgentProgramPreference> {
        let conn = self.open_connection()?;
        if let Some(config) = AgentConfigRepository::get(&conn, agent_id)? {
            return Ok(config.program_preference);
        }
        if let Some(definition) = agent_definition(&conn, agent_id)?
            && definition.source_kind == vibex_core::AgentSourceKind::Custom
        {
            return Ok(AgentProgramPreference::CustomCommand);
        }
        Ok(AgentProgramPreference::PreferUser)
    }

    pub fn resolve_agent_program_for_agent(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<ResolvedAgentProgram> {
        let conn = self.open_connection()?;
        let definition = agent_definition(&conn, agent_id)?.ok_or_else(|| {
            VibexError::validation("agent_not_found", "Agent was not found")
                .with_diagnostic("agentId", agent_id.as_str())
        })?;
        let config = AgentConfigRepository::get(&conn, agent_id)?;
        let managed = AgentManagedInstallationRepository::get(&conn, agent_id)?;
        let discovery =
            AgentDiscoveryRepository::latest_for_agent(&conn, agent_id, DEFAULT_AGENT_CWD_SCOPE)?;
        Ok(resolve_agent_program_with_discovery(
            &definition,
            config.as_ref(),
            managed.as_ref(),
            discovery.as_ref(),
        )
        .resolved)
    }

    pub fn managed_install_root_for_agent(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<Option<PathBuf>> {
        let conn = self.open_connection()?;
        Ok(AgentManagedInstallationRepository::get(&conn, agent_id)?
            .and_then(|record| record.install_root)
            .filter(|root| !root.trim().is_empty())
            .map(PathBuf::from))
    }

    /// Scans all user-visible built-in Agents to discover locally installed
    /// user CLIs without spawning child processes or mutating database state.
    ///
    /// Unlike `low_cost_agent_discovery`, this scan inspects unadded built-in
    /// candidates so first-start zero-config onboarding can register them, while
    /// strictly skipping any Agent the user has explicitly removed
    /// (`deleted_at_ms.is_some()`) or disabled (`enabled == false`).
    pub fn scan_local_builtin_agent_candidates(
        &self,
    ) -> VibexResult<Vec<LocalBuiltinAgentCandidate>> {
        self.scan_local_builtin_agent_candidates_with_resolver(resolve_binary_path)
    }

    /// Testable variant of [`Self::scan_local_builtin_agent_candidates`] that
    /// accepts a custom binary resolver.
    pub fn scan_local_builtin_agent_candidates_with_resolver<F>(
        &self,
        resolve_bin: F,
    ) -> VibexResult<Vec<LocalBuiltinAgentCandidate>>
    where
        F: Fn(&str) -> Option<String>,
    {
        let conn = self.open_connection()?;
        let configs: HashMap<AgentId, AgentConfig> = AgentConfigRepository::list(&conn)?
            .into_iter()
            .map(|config| (config.agent_id.clone(), config))
            .collect();
        let managed: HashMap<AgentId, AgentManagedInstallationRecord> =
            AgentManagedInstallationRepository::list(&conn)?
                .into_iter()
                .map(|record| (record.agent_id.clone(), record))
                .collect();

        let mut candidates = Vec::new();
        for definition in builtin_agent_definitions()
            .into_iter()
            .filter(|definition| vibex_core::is_user_visible_agent(&definition.id))
        {
            let existing = configs.get(&definition.id);
            if let Some(config) = existing
                && (config.deleted_at_ms.is_some() || !config.enabled)
            {
                continue;
            }
            let managed_record = managed.get(&definition.id);
            let managed_root = managed_record
                .and_then(|record| record.install_root.as_deref())
                .filter(|root| !root.trim().is_empty())
                .map(PathBuf::from);
            let resolved = program_resolution::resolve_agent_program_with_resolver(
                &definition,
                existing,
                managed_record,
                &resolve_bin,
            );
            let detected_user_binary = match &resolved.origin {
                ResolvedAgentProgramOrigin::UserCli {
                    binary_path,
                    install_method,
                    ..
                } => Some((binary_path.clone(), *install_method)),
                ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                    cli_path,
                    cli_install_method,
                    ..
                } => Some((cli_path.clone(), *cli_install_method)),
                _ => {
                    // For agents that require a managed ACP bridge (like Claude
                    // or Codex), the native CLI may already be installed on the
                    // user's machine even before the managed ACP bridge is
                    // downloaded. Detect the user's native CLI directly!
                    let native_names =
                        vibex_core::builtin_agent_user_native_cli_names(&definition.id);
                    native_names.iter().find_map(|name| {
                        let path = resolve_bin(name)?;
                        let candidate_path = Path::new(&path);
                        if is_macos_gui_app_binary(candidate_path) {
                            return None;
                        }
                        let method =
                            classify_cli_install_method(candidate_path, managed_root.as_deref());
                        if method == vibex_core::CliInstallMethod::VibexManaged {
                            return None;
                        }
                        Some((path, method))
                    })
                }
            };

            if let Some((binary_path, install_method)) = detected_user_binary {
                let already_added = existing.is_some_and(|config| config.deleted_at_ms.is_none());
                candidates.push(LocalBuiltinAgentCandidate {
                    agent_id: definition.id,
                    binary_path,
                    install_method,
                    already_added,
                    eligible_for_auto_add: existing.is_none(),
                });
            }
        }
        Ok(candidates)
    }

    /// Auto-registers a discovered built-in Agent during first-start zero-config
    /// onboarding.
    ///
    /// Never resurrects an Agent that already has a durable `agent_configs` row
    /// (whether soft-deleted, disabled, or already configured).
    pub fn auto_register_discovered_builtin_agent(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<Option<AgentSnapshotEntry>> {
        let conn = self.open_connection()?;
        if AgentConfigRepository::get(&conn, agent_id)?.is_some() {
            return Ok(None);
        }
        drop(conn);
        let entry = self.update_agent_config(AgentUpdateConfigRequest {
            agent_id: agent_id.clone(),
            added: Some(true),
            enabled: Some(true),
            label_override: None,
            description_override: None,
            order_index: None,
            command: None,
            env: None,
            params: None,
            program_preference: Some(AgentProgramPreference::PreferUser),
        })?;
        Ok(Some(entry))
    }

    /// Refreshes binary identities needed by descriptor-driven provider forms.
    ///
    /// This is deliberately separate from `list_agents`: ordinary Agent
    /// catalog reads remain process-free, while an explicit Config Center
    /// snapshot may verify installed versioned runtimes before resolving their
    /// provider capabilities.
    pub fn refresh_detected_agent_versions(&self) -> VibexResult<usize> {
        let agents = self.list_agents(AgentListRequest {
            include_disabled: true,
        })?;
        let conn = self.open_connection()?;
        let versioned_agent_ids = vibex_core::agent_provider_rollout_manifest()?
            .into_iter()
            .filter(|entry| {
                entry.capability_mode
                    == vibex_core::AgentProviderCapabilityMode::ReplaceableProvider
                    && entry.evidence_state == vibex_core::ProjectionEvidenceState::Documented
            })
            .map(|entry| entry.agent_id)
            .collect::<HashSet<_>>();
        let mut refreshed = 0;
        for agent in agents.agents {
            if !agent.added || !agent.installed || !versioned_agent_ids.contains(&agent.id) {
                continue;
            }
            if AgentDiscoveryRepository::latest_for_agent(
                &conn,
                &agent.id,
                DEFAULT_AGENT_CWD_SCOPE,
            )?
            .is_some_and(|discovery| agent_version_cache_is_fresh(&discovery, unix_timestamp_ms()))
            {
                continue;
            }
            self.refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: agent.id,
                cwd_scope: None,
            })?;
            refreshed += 1;
        }
        Ok(refreshed)
    }

    pub fn list_agent_catalog(&self) -> VibexResult<AgentCatalogListResponse> {
        let conn = self.open_connection()?;
        Ok(AgentCatalogListResponse {
            agents: agent_definitions(&conn)?,
        })
    }

    pub fn create_custom_agent(
        &self,
        request: CustomAgentCreateRequest,
    ) -> VibexResult<AgentSnapshotEntry> {
        validate_agent_label(&request.label)?;
        if request.command.command.trim().is_empty() {
            return Err(VibexError::validation(
                "custom_agent_command_empty",
                "custom ACP Agent command must not be empty",
            ));
        }
        if request
            .env
            .keys()
            .any(|key| key.trim().is_empty() || key.contains('='))
        {
            return Err(VibexError::validation(
                "custom_agent_env_key_invalid",
                "custom ACP Agent environment keys must be non-empty names without '='",
            ));
        }
        let conn = self.open_connection()?;
        if builtin_agent_definitions()
            .iter()
            .any(|definition| definition.id == request.agent_id)
            || CustomAgentDefinitionRepository::get(&conn, &request.agent_id)?.is_some()
        {
            return Err(VibexError::conflict(
                "custom_agent_id_conflict",
                "an Agent with this id already exists",
            )
            .with_diagnostic("agentId", request.agent_id.as_str()));
        }
        let now = unix_timestamp_ms();
        let order_index = agent_definitions(&conn)?
            .iter()
            .map(|definition| definition.order_index)
            .max()
            .unwrap_or(0)
            + 10;
        let config = AgentConfig {
            agent_id: request.agent_id,
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: vibex_core::AgentSourceKind::Custom,
            label_override: Some(request.label),
            description_override: request.description,
            enabled: true,
            order_index,
            command: Some(request.command),
            env: request.env,
            params: serde_json::json!({"connection": "acp", "custom": true}),
            program_preference: AgentProgramPreference::CustomCommand,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        CustomAgentDefinitionRepository::upsert(&conn, &config)?;
        AgentConfigRepository::upsert(&conn, &config)?;
        let definition = custom_agent_definition(&config).expect("new custom Agent is active");
        self.ensure_default_acp_profile_for_agent(&conn, &definition, &config)?;
        let mut snapshot = AgentSnapshotEntry::from_definition(&definition, Some(&config), None);
        apply_resolved_program_to_snapshot(&mut snapshot, &definition, Some(&config), None, None);
        Ok(snapshot)
    }

    pub fn delete_custom_agent(&self, request: CustomAgentDeleteRequest) -> VibexResult<()> {
        let mut conn = self.open_connection()?;
        let definition = CustomAgentDefinitionRepository::get(&conn, &request.agent_id)?
            .ok_or_else(|| {
                VibexError::validation("custom_agent_not_found", "custom Agent was not found")
            })?;
        CustomAgentDefinitionRepository::delete(&conn, &request.agent_id)?;
        let now = unix_timestamp_ms();
        let mut config =
            AgentConfigRepository::get(&conn, &request.agent_id)?.unwrap_or(definition);
        config.enabled = false;
        config.deleted_at_ms = Some(now);
        config.updated_at_ms = now;
        AgentConfigRepository::upsert(&conn, &config)?;
        AgentRuntimeOptionSnapshotRepository::delete(&conn, &request.agent_id)?;
        AgentAuthCatalogSnapshotRepository::delete_agent(&conn, &request.agent_id)?;
        let internal_profiles =
            ProviderProfileRepository::list_by_agent(&conn, &request.agent_id, true)?
                .into_iter()
                .filter(|profile| {
                    !is_local_default_profile(&profile.id)
                        && provider_option_value(
                            &profile.provider_options,
                            INTERNAL_PROFILE_ROLE_OPTION_KEY,
                        )
                        .as_deref()
                            == Some(INTERNAL_AGENT_RUNTIME_PROFILE_ROLE)
                })
                .map(|profile| profile.id)
                .collect::<Vec<_>>();
        for profile_id in &internal_profiles {
            ProviderProfileRepository::soft_delete(&mut conn, profile_id)?;
            self.mark_legacy_projection_deleted(&conn, profile_id, now)?;
        }
        drop(conn);
        for profile_id in &internal_profiles {
            self.notify_profile_deleted(profile_id);
        }
        Ok(())
    }

    pub fn update_agent_config(
        &self,
        request: AgentUpdateConfigRequest,
    ) -> VibexResult<AgentSnapshotEntry> {
        self.update_agent_config_inner(request, true)
    }

    fn update_agent_config_inner(
        &self,
        request: AgentUpdateConfigRequest,
        reconcile_profiles: bool,
    ) -> VibexResult<AgentSnapshotEntry> {
        if let Some(label) = request.label_override.as_deref() {
            validate_agent_label(label)?;
        }
        let conn = self.open_connection()?;
        let definition = agent_definition(&conn, &request.agent_id)?.ok_or_else(|| {
            VibexError::validation("agent_not_found", "Agent was not found")
                .with_diagnostic("agentId", request.agent_id.as_str())
        })?;
        let now = unix_timestamp_ms();
        let existing = AgentConfigRepository::get(&conn, &request.agent_id)?;
        let managed_record = AgentManagedInstallationRepository::get(&conn, &definition.id)?;
        let created_at_ms = existing
            .as_ref()
            .map(|config| config.created_at_ms)
            .unwrap_or(now);
        let added = request.added.unwrap_or_else(|| {
            existing
                .as_ref()
                .is_none_or(|config| config.deleted_at_ms.is_none())
        });
        let was_active = existing
            .as_ref()
            .is_some_and(|config| config.deleted_at_ms.is_none() && config.enabled);
        let previous_command = existing.as_ref().and_then(|config| config.command.clone());
        let previous_preference = existing
            .as_ref()
            .map(|config| config.program_preference)
            .unwrap_or_else(|| {
                if definition.source_kind == vibex_core::AgentSourceKind::Custom {
                    AgentProgramPreference::CustomCommand
                } else {
                    AgentProgramPreference::PreferUser
                }
            });
        let program_preference = if definition.source_kind == vibex_core::AgentSourceKind::Custom {
            AgentProgramPreference::CustomCommand
        } else if let Some(preference) = request.program_preference {
            preference
        } else if let Some(command) = request.command.as_ref() {
            let matches_builtin = definition.command.as_ref() == Some(command);
            let matches_managed = managed_record
                .as_ref()
                .and_then(|record| record.command.as_ref())
                == Some(command);
            if !matches_builtin && !matches_managed {
                AgentProgramPreference::CustomCommand
            } else {
                previous_preference
            }
        } else {
            previous_preference
        };
        let command = if let Some(command) = request.command {
            Some(command)
        } else if request
            .program_preference
            .is_some_and(|pref| pref != AgentProgramPreference::CustomCommand)
        {
            None
        } else {
            existing
                .as_ref()
                .and_then(|config| config.command.clone())
                .or_else(|| {
                    (definition.source_kind == vibex_core::AgentSourceKind::Custom)
                        .then(|| definition.command.clone())
                        .flatten()
                })
        };
        let config = AgentConfig {
            agent_id: definition.id.clone(),
            runtime_kind: definition.runtime_kind,
            source_kind: definition.source_kind,
            label_override: request.label_override.or_else(|| {
                existing
                    .as_ref()
                    .and_then(|config| config.label_override.clone())
            }),
            description_override: request.description_override.or_else(|| {
                existing
                    .as_ref()
                    .and_then(|config| config.description_override.clone())
            }),
            enabled: request
                .enabled
                .or_else(|| existing.as_ref().map(|config| config.enabled))
                .unwrap_or(definition.default_enabled),
            order_index: request
                .order_index
                .or_else(|| existing.as_ref().map(|config| config.order_index))
                .unwrap_or(definition.order_index),
            command,
            env: request
                .env
                .or_else(|| existing.as_ref().map(|config| config.env.clone()))
                .unwrap_or_else(|| definition.env.clone()),
            params: request
                .params
                .or_else(|| existing.as_ref().map(|config| config.params.clone()))
                .unwrap_or_else(|| definition.params.clone()),
            program_preference,
            created_at_ms,
            updated_at_ms: now,
            deleted_at_ms: if added { None } else { Some(now) },
        };
        AgentConfigRepository::upsert(&conn, &config)?;
        if !added {
            AgentRuntimeOptionSnapshotRepository::delete(&conn, &config.agent_id)?;
            AgentAuthCatalogSnapshotRepository::delete_agent(&conn, &config.agent_id)?;
        }
        if added && config.enabled && definition.runtime_kind == AgentRuntimeKind::Acp {
            self.ensure_default_acp_profile_for_agent(&conn, &definition, &config)?;
        }
        let discovery = AgentDiscoveryRepository::latest_for_agent(
            &conn,
            &config.agent_id,
            DEFAULT_AGENT_CWD_SCOPE,
        )?;
        let mut reconciled_profiles = Vec::new();
        if reconcile_profiles
            && added
            && definition.runtime_kind == AgentRuntimeKind::Acp
            && (request.program_preference.is_some() || program_preference != previous_preference)
        {
            let effective = resolve_agent_program_with_discovery(
                &definition,
                Some(&config),
                managed_record.as_ref(),
                discovery.as_ref(),
            );
            if !effective.rejected_by_version_policy
                && let Some(effective_command) = effective.resolved.command.as_ref()
            {
                reconciled_profiles = self.reconcile_profiles_to_command(
                    &conn,
                    &config.agent_id,
                    effective_command,
                    &effective.resolved.extra_env,
                )?;
            }
        }
        let mut snapshot =
            AgentSnapshotEntry::from_definition(&definition, Some(&config), discovery.as_ref());
        apply_resolved_program_to_snapshot(
            &mut snapshot,
            &definition,
            Some(&config),
            managed_record.as_ref(),
            discovery.as_ref(),
        );
        drop(conn);
        for profile in &reconciled_profiles {
            self.notify_profile_saved(profile);
        }
        let runtime_config_changed = reconcile_profiles
            && added
            && config.enabled
            && definition.runtime_kind == AgentRuntimeKind::Acp
            && (!was_active
                || request.program_preference.is_some()
                || program_preference != previous_preference
                || config.command != previous_command);
        if runtime_config_changed {
            self.notify_agent_config_updated(&config.agent_id);
        }
        Ok(snapshot)
    }

    /// Returns the version of a Vibex-managed Agent only when the persisted
    /// installation is the exact command selected by this runtime config.
    pub fn managed_agent_runtime_version(
        &self,
        agent_id: &AgentId,
        command: &AgentCommandConfig,
    ) -> VibexResult<Option<String>> {
        let conn = self.open_connection()?;
        Ok(AgentManagedInstallationRepository::get(&conn, agent_id)?
            .filter(|record| record.command.as_ref() == Some(command))
            .and_then(|record| record.state.installed_version))
    }

    /// Converges one built-in online Agent onto its effective ACP command
    /// (respecting `AgentProgramPreference`) while keeping the user's
    /// model-provider profile ids, defaults, models and secrets.
    pub fn reconcile_agent_acp_runtime(
        &self,
        agent_id: AgentId,
        command: AgentCommandConfig,
    ) -> VibexResult<usize> {
        if command.command.trim().is_empty() {
            return Err(VibexError::validation(
                "agent_acp_runtime_command_empty",
                "managed ACP runtime command must not be empty",
            )
            .with_diagnostic("agentId", agent_id.as_str()));
        }
        let conn = self.open_connection()?;
        let definition = require_agent_definition(&conn, &agent_id)?;
        let existing = AgentConfigRepository::get(&conn, &agent_id)?;
        if existing.as_ref().is_some_and(|config| {
            config.program_preference == AgentProgramPreference::CustomCommand
        }) {
            return Ok(0);
        }
        let managed_record = AgentManagedInstallationRepository::get(&conn, &agent_id)?;
        let discovery =
            AgentDiscoveryRepository::latest_for_agent(&conn, &agent_id, DEFAULT_AGENT_CWD_SCOPE)?;
        let (effective_command, extra_env) = if let Some(record) = managed_record.as_ref() {
            let resolved = resolve_agent_program_with_discovery(
                &definition,
                existing.as_ref(),
                Some(record),
                discovery.as_ref(),
            )
            .resolved;
            match resolved.command {
                Some(resolved_command)
                    if !matches!(
                        resolved.origin,
                        ResolvedAgentProgramOrigin::Unavailable { .. }
                    ) =>
                {
                    (resolved_command, resolved.extra_env)
                }
                _ => (command.clone(), resolved.extra_env),
            }
        } else {
            (command.clone(), std::collections::BTreeMap::new())
        };
        let preference = existing
            .as_ref()
            .map(|config| config.program_preference)
            .unwrap_or(AgentProgramPreference::PreferUser);
        let should_persist_command =
            managed_record.is_none() || preference == AgentProgramPreference::PreferManaged;
        drop(conn);

        if should_persist_command {
            self.update_agent_config_inner(
                AgentUpdateConfigRequest {
                    agent_id: agent_id.clone(),
                    added: None,
                    enabled: None,
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: Some(effective_command.clone()),
                    env: None,
                    params: None,
                    program_preference: Some(preference),
                },
                false,
            )?;
        }

        let conn = self.open_connection()?;
        let reconciled =
            self.reconcile_profiles_to_command(&conn, &agent_id, &effective_command, &extra_env)?;
        drop(conn);
        for profile in &reconciled {
            self.notify_profile_saved(profile);
        }
        Ok(reconciled.len())
    }

    fn reconcile_profiles_to_command(
        &self,
        conn: &vibex_db::DbConnection,
        agent_id: &AgentId,
        command: &AgentCommandConfig,
        extra_env: &std::collections::BTreeMap<String, String>,
    ) -> VibexResult<Vec<ProviderProfile>> {
        let profiles = ProviderProfileRepository::list_by_agent(conn, agent_id, true)?;
        let configuration_kind = agent_model_provider_kind(agent_id);
        let default_runtime_config = default_acp_runtime_config_for_agent(conn, agent_id)?;
        let mut reconciled = Vec::new();
        for mut profile in profiles {
            if is_local_default_profile(&profile.id)
                || (profile.kind != ProviderKind::Acp && profile.kind != configuration_kind)
            {
                continue;
            }
            let mut runtime_config = acp_config_from_options(&profile.provider_options)?
                .unwrap_or_else(|| default_runtime_config.clone());
            runtime_config.command = command.command.clone();
            runtime_config.args = command.args.clone();
            apply_bridge_env_to_acp_config(&mut runtime_config, extra_env);
            if runtime_config.modes.is_empty() {
                runtime_config.modes = default_runtime_config.modes.clone();
            }
            if runtime_config.features.is_empty() {
                runtime_config.features = default_runtime_config.features.clone();
            }
            if matches!(agent_id.as_str(), "antigravity" | "kimi") {
                runtime_config.terminal_tools = true;
                runtime_config.terminal_auth = true;
            }
            runtime_config.models = configured_acp_model_ids(
                &profile.configured_models,
                profile.default_model.as_deref(),
            );
            let provider_options =
                merge_acp_runtime_options(profile.provider_options.clone(), runtime_config)?;
            if profile.kind == ProviderKind::Acp && profile.provider_options == provider_options {
                continue;
            }
            profile.kind = ProviderKind::Acp;
            profile.provider_options = provider_options;
            profile.updated_at_ms = unix_timestamp_ms();
            ProviderProfileRepository::update(conn, &profile)?;
            let updated = ProviderProfileRepository::get(conn, &profile.id)?.ok_or_else(|| {
                VibexError::storage(
                    "agent_acp_profile_reconcile_readback_failed",
                    "failed to read ACP provider profile after runtime reconciliation",
                )
            })?;
            self.sync_legacy_projection(conn, &updated)?;
            reconciled.push(updated);
        }
        Ok(reconciled)
    }

    /// Enabling an ACP agent without any provider profile would leave sessions
    /// unable to start (the runtime needs a typed command). Seed one enabled
    /// profile from the agent's bundled preset or command config so that
    /// "enable agent, start chatting" works out of the box.
    fn ensure_default_acp_profile_for_agent(
        &self,
        conn: &vibex_db::DbConnection,
        definition: &AgentDefinition,
        config: &AgentConfig,
    ) -> VibexResult<()> {
        // Local-default placeholder profiles carry no ACP command and must not
        // suppress seeding a real profile.
        let existing = ProviderProfileRepository::list_by_agent(conn, &definition.id, true)?
            .into_iter()
            .filter(|profile| profile.id.as_str() != profile.kind.local_default_profile_id())
            .count();
        if existing > 0 {
            return Ok(());
        }

        let preset_config = config
            .params
            .get("preset")
            .and_then(serde_json::Value::as_str)
            .and_then(|preset_id| {
                bundled_acp_catalog_presets()
                    .into_iter()
                    .find(|preset| preset.preset_id == preset_id)
            })
            .map(|preset| preset.default_config);
        let mut acp_config = preset_config.unwrap_or_else(|| AcpProviderConfig {
            command: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: default_acp_preset_features(),
            disabled_tools: Vec::new(),
        });
        if let Some(command) = config.command.as_ref().or(definition.command.as_ref()) {
            acp_config.command = command.command.clone();
            acp_config.args = command.args.clone();
        }
        let agent_env = if !config.env.is_empty() {
            &config.env
        } else {
            &definition.env
        };
        for (key, value) in agent_env {
            acp_config
                .env
                .retain(|reference| reference.key.trim() != key.as_str());
            acp_config.env.push(AcpProviderEnvReference {
                key: key.clone(),
                source: AcpProviderEnvSource::Literal,
                value: Some(value.clone()),
                secret_lookup_key: None,
                redacted_hint: "Agent configuration value".to_string(),
            });
        }
        if acp_config.command.trim().is_empty() {
            return Ok(());
        }

        self.create_acp_profile_from_config(
            Some(definition.id.clone()),
            format!("{} ACP", definition.label),
            None,
            acp_config,
            true,
        )?;
        Ok(())
    }

    pub fn refresh_agent_snapshot(
        &self,
        request: AgentRefreshSnapshotRequest,
    ) -> VibexResult<AgentRefreshSnapshotResponse> {
        let conn = self.open_connection()?;
        let definition = agent_definition(&conn, &request.agent_id)?.ok_or_else(|| {
            VibexError::validation("agent_not_found", "Agent was not found")
                .with_diagnostic("agentId", request.agent_id.as_str())
        })?;
        let config = AgentConfigRepository::get(&conn, &definition.id)?;
        let managed_record = AgentManagedInstallationRepository::get(&conn, &definition.id)?;
        let mut snapshot = AgentSnapshotEntry::from_definition(&definition, config.as_ref(), None);
        apply_resolved_program_to_snapshot(
            &mut snapshot,
            &definition,
            config.as_ref(),
            managed_record.as_ref(),
            None,
        );
        let cwd_scope = request
            .cwd_scope
            .filter(|scope| !scope.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_AGENT_CWD_SCOPE.to_string());
        let mut discovery = low_cost_agent_discovery(&snapshot, &cwd_scope);
        probe_explicit_agent_version(&snapshot, &mut discovery);
        AgentDiscoveryRepository::insert(&conn, &discovery)?;

        // A detected version changes the runtime identity used by the legacy
        // ACP compatibility rows. Reconcile those rows in the same refresh so
        // Config Center immediately exposes the typed projector and computes
        // the new launch fingerprint. Collect first to avoid holding a DB
        // iterator while each sync opens its own transaction.
        let legacy_profiles =
            ProviderProfileRepository::list_by_agent(&conn, &definition.id, true)?
                .into_iter()
                .filter(|profile| {
                    profile.kind == ProviderKind::Acp && !is_local_default_profile(&profile.id)
                })
                .collect::<Vec<_>>();
        let mut projection_changed = false;
        for profile in &legacy_profiles {
            match self.sync_legacy_projection(&conn, profile) {
                Ok(changed) => projection_changed |= changed,
                // One row's projection failed, but the detected version is
                // still the fact the caller asked to record: the returned
                // snapshot uses it, and the binding keeps its previous
                // projection state until a later edit or launch retries it.
                // Propagating here made a single unprojectable binding fail the
                // whole Config Center snapshot, which the desktop reports as an
                // error for every unrelated action that refreshes it.
                Err(_) => continue,
            }
        }
        let mut agent =
            AgentSnapshotEntry::from_definition(&definition, config.as_ref(), Some(&discovery));
        apply_resolved_program_to_snapshot(
            &mut agent,
            &definition,
            config.as_ref(),
            managed_record.as_ref(),
            Some(&discovery),
        );
        if let Some(progress) = self.managed_install_progress(&agent.id) {
            apply_live_managed_install_progress(&mut agent, progress);
        }
        // Version discovery is normally idempotent. Only publish a profile
        // event when reconciling the detected identity actually changed the
        // effective projection; otherwise Config Center refresh would call
        // this method again and create a probe/event feedback loop.
        if projection_changed {
            for profile in &legacy_profiles {
                self.notify_profile_saved(profile);
            }
        }
        Ok(AgentRefreshSnapshotResponse { agent })
    }

    pub fn list_profiles(&self) -> VibexResult<Vec<ProviderProfile>> {
        let conn = self.open_connection()?;
        visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)
    }

    /// Returns all ACP-compatible profiles needed by runtime option catalog
    /// construction, including Agent-owned profiles that are intentionally
    /// hidden from the model-provider Config Center surface.
    pub fn list_runtime_profiles(&self) -> VibexResult<Vec<ProviderProfile>> {
        let conn = self.open_connection()?;
        ProviderProfileRepository::list_all(&conn)
    }

    pub fn get_profile(
        &self,
        provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<Option<ProviderProfile>> {
        let conn = self.open_connection()?;
        ProviderProfileRepository::get(&conn, provider_profile_id)
    }

    pub fn list_agent_model_provider_profiles(
        &self,
        request: AgentModelProviderProfileListRequest,
    ) -> VibexResult<AgentModelProviderProfileListResponse> {
        let conn = self.open_connection()?;
        let definition = require_agent_definition(&conn, &request.agent_id)?;
        let profiles = visible_model_provider_profiles(
            &conn,
            ProviderProfileRepository::list_by_agent(
                &conn,
                &request.agent_id,
                request.include_disabled,
            )?,
        )?;
        let default = AgentDefaultModelProviderProfileRepository::get(
            &conn,
            global_default_scope(),
            request.agent_id.clone(),
        )?;
        let failover = AgentModelProviderFailoverRepository::list(&conn, &request.agent_id)?;
        let display_order =
            AgentModelProviderDisplayOrderRepository::list(&conn, &request.agent_id)?;
        Ok(AgentModelProviderProfileListResponse {
            profiles: build_agent_model_provider_profiles(
                definition.id,
                profiles,
                default.provider_profile_id.as_ref(),
                &failover,
                &display_order,
            ),
        })
    }

    pub fn set_agent_model_provider_display_order(
        &self,
        request: AgentModelProviderDisplayOrderSetRequest,
    ) -> VibexResult<AgentModelProviderDisplayOrderSetResponse> {
        let mut conn = self.open_connection()?;
        require_agent_definition(&conn, &request.agent_id)?;
        let mut seen = HashSet::new();
        let profiles = visible_model_provider_profiles(
            &conn,
            ProviderProfileRepository::list_by_agent(&conn, &request.agent_id, true)?,
        )?;
        let profile_ids = profiles
            .iter()
            .map(|profile| profile.id.clone())
            .collect::<HashSet<_>>();
        let mut entries = Vec::with_capacity(request.entries.len());
        for (order_index, entry) in request.entries.into_iter().enumerate() {
            if !seen.insert(entry.provider_profile_id.clone()) {
                return Err(VibexError::validation(
                    "provider_display_order_duplicate",
                    "provider display order contains a duplicate profile",
                ));
            }
            if !profile_ids.contains(&entry.provider_profile_id) {
                return Err(VibexError::validation(
                    "provider_display_order_profile_not_found",
                    "provider display order contains a profile outside the Agent",
                )
                .with_diagnostic("agentId", request.agent_id.as_str())
                .with_diagnostic("providerProfileId", entry.provider_profile_id.as_str()));
            }
            entries.push(AgentModelProviderDisplayOrderEntry {
                agent_id: request.agent_id.clone(),
                provider_profile_id: entry.provider_profile_id,
                order_index: order_index as i64,
                updated_at_ms: unix_timestamp_ms(),
            });
        }
        if seen != profile_ids {
            return Err(VibexError::validation(
                "provider_display_order_incomplete",
                "provider display order must include every profile belonging to the Agent",
            )
            .with_diagnostic("agentId", request.agent_id.as_str()));
        }
        Ok(AgentModelProviderDisplayOrderSetResponse {
            entries: AgentModelProviderDisplayOrderRepository::replace(
                &mut conn,
                &request.agent_id,
                &entries,
            )?,
        })
    }

    pub fn get_agent_model_provider_display_order(
        &self,
        request: vibex_core::AgentModelProviderDisplayOrderListRequest,
    ) -> VibexResult<vibex_core::AgentModelProviderDisplayOrderListResponse> {
        let conn = self.open_connection()?;
        require_agent_definition(&conn, &request.agent_id)?;
        Ok(vibex_core::AgentModelProviderDisplayOrderListResponse {
            entries: AgentModelProviderDisplayOrderRepository::list(&conn, &request.agent_id)?,
        })
    }

    pub fn create_agent_model_provider_profile(
        &self,
        request: AgentModelProviderProfileCreateRequest,
    ) -> VibexResult<ProviderProfile> {
        validate_display_name(&request.display_name)?;
        let conn = self.open_connection()?;
        require_agent_definition(&conn, &request.agent_id)?;
        validate_agent_model_interfaces(
            &request.agent_id,
            &request.configured_models,
            request.provider_options.as_ref(),
        )?;
        let provider_kind = agent_configuration_provider_kind(&request.agent_id);
        let configured_acp_models =
            configured_acp_model_ids(&request.configured_models, request.default_model.as_deref());
        let requested_provider_options =
            request.provider_options.map(without_internal_profile_role);
        let provider_options = if provider_kind == ProviderKind::Acp {
            let options = inherit_agent_acp_runtime_options(
                &conn,
                &request.agent_id,
                requested_provider_options,
            )?;
            Some(with_acp_configured_models(options, configured_acp_models)?)
        } else {
            requested_provider_options
        };
        let profile =
            ProviderProfileRepository::from_create_request(ProviderProfileCreateRequest {
                agent_id: Some(request.agent_id),
                kind: provider_kind,
                display_name: request.display_name,
                account_alias: request.account_alias,
                base_url: request.base_url,
                default_model: request.default_model,
                small_model: request.small_model,
                large_model: request.large_model,
                configured_models: request.configured_models,
                reasoning_effort: request.reasoning_effort,
                sandbox_defaults: request.sandbox_defaults,
                network_defaults: request.network_defaults,
                permission_defaults: request.permission_defaults,
                provider_options,
                secret_references: request.secret_references,
            });
        ProviderProfileRepository::insert(&conn, &profile)?;
        let created = ProviderProfileRepository::get(&conn, &profile.id)?.ok_or_else(|| {
            VibexError::storage(
                "agent_model_provider_profile_create_readback_failed",
                "failed to read agent model provider profile after create",
            )
        })?;
        self.sync_legacy_projection(&conn, &created)?;
        self.notify_profile_saved(&created);
        Ok(created)
    }

    pub fn update_agent_model_provider_profile(
        &self,
        request: AgentModelProviderProfileUpdateRequest,
    ) -> VibexResult<ProviderProfile> {
        let conn = self.open_connection()?;
        let profile =
            require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        let models_changed = request.configured_models.is_some() || request.default_model.is_some();
        let configured_acp_models = configured_acp_model_ids(
            request
                .configured_models
                .as_deref()
                .unwrap_or(&profile.configured_models),
            request
                .default_model
                .as_deref()
                .or(profile.default_model.as_deref()),
        );
        let requested_provider_options =
            request.provider_options.map(without_internal_profile_role);
        let provider_options = match (profile.kind, requested_provider_options) {
            (ProviderKind::Acp, options) if options.is_some() || models_changed => {
                let options = options.unwrap_or_else(|| {
                    without_internal_profile_role(profile.provider_options.clone())
                });
                let mut runtime_config = acp_config_from_options(&profile.provider_options)?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "acp_config_missing",
                            "ACP model provider profile is missing its inherited runtime configuration",
                        )
                        .with_diagnostic("providerProfileId", profile.id.as_str())
                    })?;
                runtime_config.models = configured_acp_models;
                Some(merge_acp_runtime_options(options, runtime_config)?)
            }
            (_, options) => options,
        };
        validate_agent_model_interfaces(
            &request.agent_id,
            request
                .configured_models
                .as_deref()
                .unwrap_or(&profile.configured_models),
            provider_options
                .as_ref()
                .or(Some(&profile.provider_options)),
        )?;
        drop(conn);
        self.update_profile(ProviderProfileUpdateRequest {
            provider_profile_id: profile.id,
            display_name: request.display_name,
            status: request.status,
            account_alias: request.account_alias,
            base_url: request.base_url,
            default_model: request.default_model,
            small_model: request.small_model,
            large_model: request.large_model,
            configured_models: request.configured_models,
            reasoning_effort: request.reasoning_effort,
            sandbox_defaults: request.sandbox_defaults,
            network_defaults: request.network_defaults,
            permission_defaults: request.permission_defaults,
            provider_options,
        })
    }

    pub fn delete_agent_model_provider_profile(
        &self,
        request: AgentModelProviderProfileDeleteRequest,
    ) -> VibexResult<()> {
        let conn = self.open_connection()?;
        require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        drop(conn);
        self.delete_profile(ProviderProfileDeleteRequest {
            provider_profile_id: request.provider_profile_id,
        })
    }

    pub fn fetch_agent_model_provider_profile_models(
        &self,
        request: AgentModelProviderProfileFetchModelsRequest,
    ) -> VibexResult<AgentModelProviderProfileFetchModelsResponse> {
        let conn = self.open_connection()?;
        let profile =
            require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        let (models, diagnostics) = fetch_provider_profile_models(&profile)?;
        Ok(AgentModelProviderProfileFetchModelsResponse {
            agent_id: request.agent_id,
            provider_profile_id: request.provider_profile_id,
            models: models
                .into_iter()
                .map(|model| ProviderConfiguredModel {
                    id: model,
                    display_name: None,
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                })
                .collect(),
            diagnostics,
        })
    }

    /// Lists the Models an endpoint the editor is still drafting advertises.
    ///
    /// The Provider has no row yet, so the address and the credential come from
    /// the request instead of storage, and the typed key is used for exactly
    /// this call. A blank key is not an error: a service on this machine may
    /// authenticate nothing, so the request leaves without a credential and
    /// the endpoint answers for itself. The draft is otherwise treated like a
    /// saved Profile: the Models it already configures decide the wire
    /// protocol, and its Provider options carry any per-protocol address
    /// override.
    pub fn fetch_agent_model_provider_draft_models(
        &self,
        request: AgentModelProviderDraftFetchModelsRequest,
    ) -> VibexResult<AgentModelProviderDraftFetchModelsResponse> {
        let api_key = request.api_key.trim();
        let api_key = (!api_key.is_empty()).then_some(api_key);
        let profile = draft_provider_profile(&request);
        // A draft resolves its protocol the same way a shared Provider's does:
        // a declaration wins, and one that neither the draft nor its Agent
        // declares asks the endpoint until one answers.
        let (models, diagnostics) = fetch_models_resolving_protocol(&profile, api_key)?;
        Ok(AgentModelProviderDraftFetchModelsResponse {
            agent_id: request.agent_id,
            models: models
                .into_iter()
                .map(|model| ProviderConfiguredModel {
                    id: model,
                    display_name: None,
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                })
                .collect(),
            diagnostics,
        })
    }

    /// Fetches the model list a saved shared Provider's endpoint serves.
    ///
    /// The v2 record owns the address and the credential reference. A transient
    /// v1 Profile is built only to reuse the existing protocol-specific fetch
    /// path; it is never persisted.
    pub fn fetch_model_provider_profile_models(
        &self,
        request: vibex_core::ModelProviderFetchModelsRequest,
    ) -> VibexResult<vibex_core::ModelProviderFetchModelsResponse> {
        let conn = self.open_connection()?;
        let profile = vibex_db::ModelProviderProfileRepository::get(
            &conn,
            &request.model_provider_profile_id,
        )?
        .ok_or_else(|| {
            VibexError::validation(
                "model_provider_profile_not_found",
                "the shared Provider was not found",
            )
            .with_diagnostic(
                "modelProviderProfileId",
                request.model_provider_profile_id.as_str(),
            )
        })?;
        let secret = shared_provider_api_key(&profile)?;
        let (models, mut diagnostics) = fetch_models_resolving_protocol(
            &shared_provider_probe_profile(&profile)?,
            secret.as_deref(),
        )?;
        let existing = profile
            .configured_models
            .iter()
            .map(|model| (model.id.clone(), model.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let models = models
            .into_iter()
            .map(|id| {
                existing
                    .get(&id)
                    .cloned()
                    .unwrap_or(vibex_core::ModelProviderCatalogEntry {
                        id,
                        display_name: None,
                        enabled: true,
                        metadata: Vec::new(),
                        capabilities: Default::default(),
                    })
            })
            .collect::<Vec<_>>();
        diagnostics.push(vibex_core::ProviderBindingMetadata {
            key: "modelCount".to_string(),
            value: models.len().to_string(),
        });
        Ok(vibex_core::ModelProviderFetchModelsResponse {
            model_provider_profile_id: profile.id,
            models,
            diagnostics,
        })
    }

    /// Probes a shared Provider's saved address and credential.
    ///
    /// The probe is a model-list request. It proves the endpoint, the protocol,
    /// and the Secret without sending a prompt or spending completion tokens.
    pub fn test_model_provider_profile(
        &self,
        request: vibex_core::ModelProviderTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        let checked_at_ms = unix_timestamp_ms();
        match self.fetch_model_provider_profile_models(
            vibex_core::ModelProviderFetchModelsRequest {
                model_provider_profile_id: request.model_provider_profile_id.clone(),
            },
        ) {
            Ok(response) => Ok(vibex_core::ModelProviderTestResult {
                model_provider_profile_id: response.model_provider_profile_id,
                status: AgentModelProviderTestStatus::Pass,
                code: "model_provider_profile_test_passed".to_string(),
                message: "Model list request succeeded".to_string(),
                diagnostics: response.diagnostics,
                checked_at_ms,
            }),
            Err(error) => Ok(vibex_core::ModelProviderTestResult {
                model_provider_profile_id: request.model_provider_profile_id,
                status: AgentModelProviderTestStatus::Fail,
                code: error.code.clone(),
                message: error.message.clone(),
                diagnostics: error
                    .diagnostics
                    .iter()
                    .map(|diagnostic| vibex_core::ProviderBindingMetadata {
                        key: diagnostic.key.clone(),
                        value: diagnostic.value.clone(),
                    })
                    .collect(),
                checked_at_ms,
            }),
        }
    }

    pub fn test_model_provider_credential(
        &self,
        request: vibex_core::ModelProviderKeyTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        let conn = self.open_connection()?;
        let profile = vibex_db::ModelProviderProfileRepository::get(
            &conn,
            &request.model_provider_profile_id,
        )?
        .ok_or_else(|| {
            VibexError::validation(
                "model_provider_profile_not_found",
                "the shared Provider was not found",
            )
        })?;
        let credential = profile
            .credentials
            .iter()
            .find(|credential| credential.id == request.credential_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "model_provider_key_not_found",
                    "the shared Provider does not have this Key",
                )
                .with_diagnostic("credentialId", request.credential_id.as_str())
            })?;
        let checked_at_ms = unix_timestamp_ms();
        let secret = shared_provider_credential_secret(credential)?;
        match fetch_models_resolving_protocol(
            &shared_provider_probe_profile(&profile)?,
            secret.as_deref(),
        ) {
            Ok((models, mut diagnostics)) => {
                diagnostics.push(vibex_core::ProviderBindingMetadata {
                    key: "modelCount".to_string(),
                    value: models.len().to_string(),
                });
                Ok(vibex_core::ModelProviderTestResult {
                    model_provider_profile_id: profile.id,
                    status: AgentModelProviderTestStatus::Pass,
                    code: "model_provider_key_test_passed".to_string(),
                    message: "Key model-list request succeeded".to_string(),
                    diagnostics,
                    checked_at_ms,
                })
            }
            Err(error) => Ok(vibex_core::ModelProviderTestResult {
                model_provider_profile_id: profile.id,
                status: AgentModelProviderTestStatus::Fail,
                code: error.code.clone(),
                message: error.message.clone(),
                diagnostics: error
                    .diagnostics
                    .iter()
                    .map(|diagnostic| vibex_core::ProviderBindingMetadata {
                        key: diagnostic.key.clone(),
                        value: diagnostic.value.clone(),
                    })
                    .collect(),
                checked_at_ms,
            }),
        }
    }

    pub fn test_model_provider_proxy(
        &self,
        request: vibex_core::ModelProviderProxyTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        let conn = self.open_connection()?;
        let profile = vibex_db::ModelProviderProfileRepository::get(
            &conn,
            &request.model_provider_profile_id,
        )?
        .ok_or_else(|| {
            VibexError::validation(
                "model_provider_profile_not_found",
                "the shared Provider was not found",
            )
        })?;
        let credential = profile
            .credentials
            .iter()
            .find(|credential| credential.id == request.credential_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "model_provider_key_not_found",
                    "the shared Provider does not have this Key",
                )
            })?;
        let Some(endpoint) = profile.primary_api_endpoint() else {
            return Ok(vibex_core::ModelProviderTestResult {
                model_provider_profile_id: profile.id,
                status: AgentModelProviderTestStatus::Fail,
                code: "model_provider_endpoint_missing".to_string(),
                message: "Provider has no API endpoint to probe".to_string(),
                diagnostics: Vec::new(),
                checked_at_ms: unix_timestamp_ms(),
            });
        };
        let Some(proxy_url) = credential
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(vibex_core::ModelProviderTestResult {
                model_provider_profile_id: profile.id,
                status: AgentModelProviderTestStatus::Warn,
                code: "model_provider_proxy_not_configured".to_string(),
                message: "This Key has no proxy to test".to_string(),
                diagnostics: Vec::new(),
                checked_at_ms: unix_timestamp_ms(),
            });
        };
        let mut builder = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(20))
            .redirect(provider_endpoint_probe_redirect_policy());
        match reqwest::Proxy::all(proxy_url) {
            Ok(proxy) => builder = builder.proxy(proxy),
            Err(_) => {
                return Ok(vibex_core::ModelProviderTestResult {
                    model_provider_profile_id: profile.id,
                    status: AgentModelProviderTestStatus::Fail,
                    code: "model_provider_proxy_invalid".to_string(),
                    message: "The per-Key proxy URL is not usable".to_string(),
                    diagnostics: vec![vibex_core::ProviderBindingMetadata {
                        key: "proxy".to_string(),
                        value: proxy_url.to_string(),
                    }],
                    checked_at_ms: unix_timestamp_ms(),
                });
            }
        }
        let started = std::time::Instant::now();
        let result = builder
            .build()
            .and_then(|client| client.get(&endpoint.url).send());
        let latency_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
        let mut diagnostics = vec![
            vibex_core::ProviderBindingMetadata {
                key: "proxy".to_string(),
                value: proxy_url.to_string(),
            },
            vibex_core::ProviderBindingMetadata {
                key: "latencyMs".to_string(),
                value: latency_ms.to_string(),
            },
            vibex_core::ProviderBindingMetadata {
                key: "endpoint".to_string(),
                value: endpoint.url.clone(),
            },
        ];
        match result {
            Ok(response) => {
                let status_code = response.status().as_u16();
                drop(response);
                diagnostics.push(vibex_core::ProviderBindingMetadata {
                    key: "httpStatus".to_string(),
                    value: status_code.to_string(),
                });
                Ok(vibex_core::ModelProviderTestResult {
                    model_provider_profile_id: profile.id,
                    status: AgentModelProviderTestStatus::Pass,
                    code: "model_provider_proxy_test_passed".to_string(),
                    message: "The proxy reached the Provider endpoint".to_string(),
                    diagnostics,
                    checked_at_ms: unix_timestamp_ms(),
                })
            }
            Err(error) => {
                diagnostics.push(vibex_core::ProviderBindingMetadata {
                    key: "error".to_string(),
                    value: error.to_string(),
                });
                Ok(vibex_core::ModelProviderTestResult {
                    model_provider_profile_id: profile.id,
                    status: AgentModelProviderTestStatus::Fail,
                    code: "model_provider_proxy_test_failed".to_string(),
                    message: "The proxy could not reach the Provider endpoint".to_string(),
                    diagnostics,
                    checked_at_ms: unix_timestamp_ms(),
                })
            }
        }
    }

    pub fn probe_model_provider_endpoints(
        &self,
        request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> VibexResult<vibex_core::ModelProviderEndpointProbeResponse> {
        let conn = self.open_connection()?;
        let profile = vibex_db::ModelProviderProfileRepository::get(
            &conn,
            &request.model_provider_profile_id,
        )?
        .ok_or_else(|| {
            VibexError::validation(
                "model_provider_profile_not_found",
                "the shared Provider was not found",
            )
        })?;
        let credential = profile
            .credentials
            .iter()
            .find(|credential| credential.id == request.credential_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "model_provider_key_not_found",
                    "the shared Provider does not have this Key",
                )
            })?;
        let proxy = credential
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if profile.endpoints.is_empty() {
            return Ok(vibex_core::ModelProviderEndpointProbeResponse { probes: Vec::new() });
        }
        let client_or_failure: Result<reqwest::blocking::Client, (Option<i64>, String)> =
            match proxy {
                Some(proxy_url) => match reqwest::Proxy::all(proxy_url) {
                    Ok(parsed_proxy) => reqwest::blocking::Client::builder()
                        .connect_timeout(Duration::from_secs(8))
                        .timeout(Duration::from_secs(12))
                        .redirect(provider_endpoint_probe_redirect_policy())
                        .proxy(parsed_proxy)
                        .build()
                        .map_err(|error| (Some(0), error.to_string())),
                    Err(_) => Err((None, "the per-Key proxy URL is not usable".to_string())),
                },
                None => shared_endpoint_probe_http_client()
                    .map_err(|error| (Some(0), error.to_string())),
            };
        let mut probes = Vec::with_capacity(profile.endpoints.len());
        match client_or_failure {
            Ok(client) => {
                for endpoint in &profile.endpoints {
                    let started = Instant::now();
                    let result = client.get(&endpoint.url).send();
                    let latency_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
                    let (status, message) = match result {
                        Ok(response) => {
                            let code = response.status().as_u16();
                            drop(response);
                            (AgentModelProviderTestStatus::Pass, format!("HTTP {code}"))
                        }
                        Err(error) => (AgentModelProviderTestStatus::Fail, error.to_string()),
                    };
                    probes.push(vibex_core::ModelProviderEndpointProbe {
                        endpoint_id: endpoint.id.clone(),
                        url: endpoint.url.clone(),
                        kind: endpoint.kind,
                        status,
                        latency_ms: Some(latency_ms),
                        message,
                    });
                }
            }
            Err((latency_ms, message)) => {
                for endpoint in &profile.endpoints {
                    probes.push(vibex_core::ModelProviderEndpointProbe {
                        endpoint_id: endpoint.id.clone(),
                        url: endpoint.url.clone(),
                        kind: endpoint.kind,
                        status: AgentModelProviderTestStatus::Fail,
                        latency_ms,
                        message: message.clone(),
                    });
                }
            }
        }
        probes.sort_by_key(|probe| {
            (
                probe.status != AgentModelProviderTestStatus::Pass,
                probe.latency_ms.unwrap_or(i64::MAX),
            )
        });
        Ok(vibex_core::ModelProviderEndpointProbeResponse { probes })
    }

    pub fn test_agent_model_provider_profile(
        &self,
        request: AgentModelProviderProfileTestRequest,
    ) -> VibexResult<AgentModelProviderProfileTestResult> {
        let conn = self.open_connection()?;
        let profile =
            require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        let mut diagnostics = vec![
            ProviderBindingMetadata {
                key: "providerKind".to_string(),
                value: profile.kind.to_string(),
            },
            ProviderBindingMetadata {
                key: "secretSetupState".to_string(),
                value: format!("{:?}", profile.summary().secret_setup_state).to_lowercase(),
            },
        ];
        if let Some(base_url) = profile.base_url.as_deref() {
            diagnostics.push(ProviderBindingMetadata {
                key: "baseUrl".to_string(),
                value: diagnostic_url(base_url),
            });
        }
        let (status, code, message, latency_ms, probe_diagnostics) =
            if profile.status == ProviderProfileStatus::Disabled {
                (
                    AgentModelProviderTestStatus::Warn,
                    "agent_model_provider_profile_disabled".to_string(),
                    "Provider profile is disabled; live API probe was not executed".to_string(),
                    None,
                    Vec::new(),
                )
            } else {
                let outcome = run_provider_api_probe(&profile, ProviderApiProbeKind::SimplePrompt)?;
                (
                    if outcome.passed {
                        AgentModelProviderTestStatus::Pass
                    } else {
                        AgentModelProviderTestStatus::Fail
                    },
                    outcome.code,
                    outcome.message,
                    outcome.latency_ms,
                    outcome.diagnostics,
                )
            };
        diagnostics.extend(probe_diagnostics);
        if let Some(latency_ms) = latency_ms {
            diagnostics.push(ProviderBindingMetadata {
                key: "latencyMs".to_string(),
                value: latency_ms.to_string(),
            });
        }
        Ok(AgentModelProviderProfileTestResult {
            agent_id: request.agent_id,
            provider_profile_id: request.provider_profile_id,
            status,
            code,
            message,
            diagnostics,
            checked_at_ms: unix_timestamp_ms(),
        })
    }

    pub fn get_agent_model_provider_profile_secret_value(
        &self,
        request: AgentModelProviderProfileSecretValueRequest,
    ) -> VibexResult<AgentModelProviderProfileSecretValueResponse> {
        let conn = self.open_connection()?;
        let profile =
            require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        build_agent_model_provider_secret_value_response(request.agent_id, &profile)
    }

    pub fn update_agent_model_provider_profile_secret_value(
        &self,
        request: AgentModelProviderProfileSecretValueUpdateRequest,
    ) -> VibexResult<AgentModelProviderProfileSecretValueResponse> {
        let conn = self.open_connection()?;
        let mut profile =
            require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        let secret_kind = editable_profile_secret_kind(&profile);
        let display_label = editable_profile_secret_display_label(&profile, secret_kind);
        let next_value = request
            .value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);

        // Empty controls are the normal representation of an untouched
        // Secret field. Clearing is a separate, explicit operation.
        if !request.clear && next_value.is_none() {
            return build_agent_model_provider_secret_value_response(request.agent_id, &profile);
        }

        let matching_secrets: Vec<_> = profile
            .secrets
            .iter()
            .filter(|secret| secret.secret_kind == secret_kind)
            .cloned()
            .collect();
        let now = unix_timestamp_ms().max(
            matching_secrets
                .iter()
                .map(|secret| secret.updated_at_ms.saturating_add(1))
                .max()
                .unwrap_or_default(),
        );
        let reusable_lookup_key = matching_secrets
            .iter()
            .find(|secret| secrets::is_local_secret_backend(secret.backend))
            .map(|secret| secret.lookup_key.clone())
            .filter(|lookup_key| !lookup_key.trim().is_empty());

        let replacement = if request.clear {
            None
        } else {
            let lookup_key = reusable_lookup_key
                .clone()
                .unwrap_or_else(|| format!("vibex-provider-secret-{}", RequestId::new().as_str()));
            let value = next_value.as_deref().expect("value checked above");
            secrets::store_provider_secret(&lookup_key, value)?;
            let backend = secrets::provider_secret_write_backend();
            Some(ProviderSecretReference {
                id: matching_secrets
                    .first()
                    .map(|secret| secret.id.clone())
                    .unwrap_or_else(RequestId::new),
                provider_profile_id: profile.id.clone(),
                secret_kind,
                backend,
                setup_state: ProviderSecretSetupState::Available,
                lookup_key,
                display_label: display_label.clone(),
                redacted_hint: secrets::provider_secret_storage_hint(backend).to_string(),
                created_at_ms: matching_secrets
                    .first()
                    .map(|secret| secret.created_at_ms)
                    .unwrap_or(now),
                updated_at_ms: now,
            })
        };

        for secret in &matching_secrets {
            let replacement_reuses_lookup = replacement
                .as_ref()
                .is_some_and(|next| next.lookup_key == secret.lookup_key);
            if secrets::is_local_secret_backend(secret.backend) && !replacement_reuses_lookup {
                secrets::delete_provider_secret(&secret.lookup_key)?;
            }
        }

        profile
            .secrets
            .retain(|secret| secret.secret_kind != secret_kind);
        if let Some(secret) = replacement {
            profile.secrets.push(secret);
        }
        profile.updated_at_ms = now;

        ProviderProfileRepository::update(&conn, &profile)?;
        ProviderSecretReferenceRepository::replace_for_profile(
            &conn,
            &profile.id,
            &profile.secrets,
        )?;
        let updated = ProviderProfileRepository::get(&conn, &profile.id)?.ok_or_else(|| {
            VibexError::storage(
                "agent_model_provider_secret_update_readback_failed",
                "failed to read provider profile after secret update",
            )
        })?;
        self.sync_legacy_projection(&conn, &updated)?;
        self.notify_profile_saved(&updated);
        build_agent_model_provider_secret_value_response(request.agent_id, &updated)
    }

    /// Reads the legacy Provider-default view of the unified source.
    ///
    /// Kept for older clients. The unified record is authoritative: a route
    /// default has no Provider id to report, so this view answers `None` rather
    /// than reviving the retired table as a second source of truth.
    pub fn get_agent_model_provider_default(
        &self,
        request: AgentModelProviderDefaultRequest,
    ) -> VibexResult<AgentModelProviderDefaultSelection> {
        let default =
            self.get_agent_model_source_default(vibex_core::AgentModelSourceDefaultRequest {
                scope: request.scope.clone(),
                agent_id: request.agent_id.clone(),
            })?;
        let provider_profile_id = default
            .source
            .as_ref()
            .and_then(|source| source.provider_profile_id().cloned());
        Ok(AgentModelProviderDefaultSelection {
            scope: default.scope,
            agent_id: default.agent_id,
            provider_profile_id,
            updated_at_ms: (default.updated_at_ms > 0).then_some(default.updated_at_ms),
        })
    }

    /// Writes the unified default from the retired Provider-default request.
    ///
    /// The old API stays a compatibility shim: a user-facing Provider goes
    /// through the same transactional write as
    /// [`Self::set_agent_model_source_default`], so a caller using the old entry
    /// point cannot create a second default. The hidden gateway Profile and the
    /// per-kind local fallback are machinery, not a user default source; the
    /// unified record refuses them, and the launch path still reads their
    /// legacy row, so those keep the old write.
    pub fn set_agent_model_provider_default(
        &self,
        request: AgentModelProviderSetDefaultRequest,
    ) -> VibexResult<AgentModelProviderDefaultSelection> {
        validate_default_scope(&request.scope)?;
        let conn = self.open_connection()?;
        let profile =
            require_agent_profile(&conn, &request.agent_id, &request.provider_profile_id)?;
        let internal = request
            .provider_profile_id
            .as_str()
            .starts_with("provider_local_default_")
            || provider_option_value(&profile.provider_options, INTERNAL_PROFILE_ROLE_OPTION_KEY)
                .is_some();
        if internal {
            return AgentDefaultModelProviderProfileRepository::set(
                &conn,
                request.scope,
                request.agent_id,
                request.provider_profile_id,
            );
        }
        let default =
            self.set_agent_model_source_default(vibex_core::SetAgentModelSourceDefaultRequest {
                scope: request.scope.clone(),
                agent_id: request.agent_id.clone(),
                source: vibex_core::AgentModelSourceRef::Provider(
                    request.provider_profile_id.clone(),
                ),
            })?;
        Ok(AgentModelProviderDefaultSelection {
            scope: default.scope,
            agent_id: default.agent_id,
            provider_profile_id: default
                .source
                .as_ref()
                .and_then(|source| source.provider_profile_id().cloned()),
            updated_at_ms: Some(default.updated_at_ms),
        })
    }

    pub fn get_agent_model_provider_failover(
        &self,
        request: AgentModelProviderFailoverListRequest,
    ) -> VibexResult<AgentModelProviderFailoverListResponse> {
        let conn = self.open_connection()?;
        require_agent_definition(&conn, &request.agent_id)?;
        Ok(AgentModelProviderFailoverListResponse {
            entries: AgentModelProviderFailoverRepository::list(&conn, &request.agent_id)?,
        })
    }

    pub fn set_agent_model_provider_failover(
        &self,
        request: AgentModelProviderFailoverSetRequest,
    ) -> VibexResult<AgentModelProviderFailoverListResponse> {
        let mut conn = self.open_connection()?;
        require_agent_definition(&conn, &request.agent_id)?;
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        for (order_index, entry) in request.entries.into_iter().enumerate() {
            if !seen.insert(entry.provider_profile_id.clone()) {
                return Err(VibexError::validation(
                    "failover_profile_duplicate",
                    "failover queue contains a duplicate provider profile",
                )
                .with_diagnostic("providerProfileId", entry.provider_profile_id.as_str()));
            }
            let profile = require_failover_agent_profile(
                &conn,
                &request.agent_id,
                &entry.provider_profile_id,
            )?;
            if profile.status != ProviderProfileStatus::Enabled {
                return Err(VibexError::validation(
                    "failover_profile_disabled",
                    "failover candidate must be enabled",
                )
                .with_diagnostic("agentId", request.agent_id.as_str())
                .with_diagnostic("providerProfileId", entry.provider_profile_id.as_str()));
            }
            entries.push(AgentModelProviderFailoverEntry {
                agent_id: request.agent_id.clone(),
                provider_profile_id: profile.id,
                display_name: profile.display_name,
                status: profile.status,
                order_index: order_index as i64,
                enabled: entry.enabled,
                updated_at_ms: unix_timestamp_ms(),
            });
        }
        Ok(AgentModelProviderFailoverListResponse {
            entries: AgentModelProviderFailoverRepository::replace(
                &mut conn,
                &request.agent_id,
                &entries,
            )?,
        })
    }

    pub fn create_profile(
        &self,
        request: ProviderProfileCreateRequest,
    ) -> VibexResult<ProviderProfile> {
        validate_display_name(&request.display_name)?;
        let conn = self.open_connection()?;
        validate_profile_agent_kind(&conn, request.agent_id.as_ref(), request.kind)?;
        if let Some(agent_id) = request.agent_id.as_ref() {
            validate_agent_model_interfaces(
                agent_id,
                &request.configured_models,
                request.provider_options.as_ref(),
            )?;
        }
        if request.kind == ProviderKind::Acp {
            validate_acp_profile_options(request.provider_options.as_ref())?;
        }
        // The legacy row is now built from the shared record rather than the other
        // way round. The shape is still constructed first, because the shared record
        // needs a stable id to derive its own from and the request carries fields —
        // the protocol pin, the sandbox policy — that only the legacy shape has. What
        // changed is the order of the writes: the shared record is what exists before
        // anything is projected, so an interrupted create cannot leave a launch row
        // whose Provider was never made.
        let profile = ProviderProfileRepository::from_create_request(request);
        let projected =
            vibex_db::ProviderProjectionCompatibilityRepository::create_model_provider_from_legacy(
                &conn, &profile,
            )?;
        ProviderProfileRepository::insert(&conn, &profile)?;
        let created = ProviderProfileRepository::get(&conn, &profile.id)?.ok_or_else(|| {
            VibexError::storage(
                "provider_profile_create_readback_failed",
                "failed to read provider profile after create",
            )
        })?;
        // The runtime and the binding hang off the shared record, so they are
        // written after it exists and after the launch row it names.
        self.sync_legacy_projection(&conn, &created)?;
        let _ = projected;
        self.notify_profile_saved(&created);
        Ok(created)
    }

    pub fn update_profile(
        &self,
        request: ProviderProfileUpdateRequest,
    ) -> VibexResult<ProviderProfile> {
        let conn = self.open_connection()?;
        let mut profile = ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "provider profile was not found",
                )
                .with_diagnostic("providerProfileId", request.provider_profile_id.as_str())
            })?;
        let previous_models = profile.configured_models.clone();

        if let Some(display_name) = request.display_name {
            validate_display_name(&display_name)?;
            profile.display_name = display_name;
        }
        if let Some(status) = request.status {
            profile.status = status;
        }
        if request.account_alias.is_some() {
            profile.account_alias = request.account_alias;
        }
        if request.base_url.is_some() {
            profile.base_url = request.base_url;
        }
        if request.default_model.is_some() {
            profile.default_model = request.default_model;
        }
        if request.small_model.is_some() {
            profile.small_model = request.small_model;
        }
        if request.large_model.is_some() {
            profile.large_model = request.large_model;
        }
        if let Some(configured_models) = request.configured_models {
            profile.configured_models = configured_models;
        }
        if request.reasoning_effort.is_some() {
            profile.reasoning_effort = request.reasoning_effort;
        }
        if let Some(sandbox_defaults) = request.sandbox_defaults {
            profile.sandbox_defaults = sandbox_defaults;
        }
        if let Some(network_defaults) = request.network_defaults {
            profile.network_defaults = network_defaults;
        }
        if let Some(permission_defaults) = request.permission_defaults {
            profile.permission_defaults = permission_defaults;
        }
        if let Some(provider_options) = request.provider_options {
            if profile.kind == ProviderKind::Acp {
                validate_acp_profile_options(Some(&provider_options))?;
            }
            profile.provider_options = provider_options;
        }
        validate_agent_model_interfaces(
            &profile.agent_id,
            &profile.configured_models,
            Some(&profile.provider_options),
        )?;
        profile.updated_at_ms = unix_timestamp_ms();

        // The shared record is written before the launch row, the same order
        // creation uses. `profile` is fully built in memory at this point, so the
        // edit reaches the authoritative record first; the launch row and the
        // runtime projection follow. Reversing only this call would leave a window
        // where the legacy row says one thing and the Provider another.
        self.sync_legacy_projection(&conn, &profile)?;
        ProviderProfileRepository::update(&conn, &profile)?;
        invalidate_changed_model_runtime_option_snapshots(
            &conn,
            &profile.id,
            &previous_models,
            &profile.configured_models,
        )?;
        let updated = ProviderProfileRepository::get(&conn, &profile.id)?.ok_or_else(|| {
            VibexError::storage(
                "provider_profile_update_readback_failed",
                "failed to read provider profile after update",
            )
        })?;
        self.notify_profile_saved(&updated);
        Ok(updated)
    }

    pub fn list_acp_catalog_presets(&self) -> VibexResult<AcpProviderCatalogListResponse> {
        Ok(AcpProviderCatalogListResponse {
            presets: bundled_acp_catalog_presets(),
        })
    }

    pub fn create_acp_profile(
        &self,
        request: AcpProviderProfileCreateRequest,
    ) -> VibexResult<ProviderProfile> {
        validate_display_name(&request.display_name)?;
        let config = resolve_acp_create_config(request.preset_id.as_deref(), request.config)?;
        self.create_acp_profile_from_config(
            request.agent_id,
            request.display_name,
            request.account_alias,
            config,
            false,
        )
    }

    fn create_acp_profile_from_config(
        &self,
        agent_id: Option<AgentId>,
        display_name: String,
        account_alias: Option<String>,
        config: AcpProviderConfig,
        internal_runtime: bool,
    ) -> VibexResult<ProviderProfile> {
        let mut provider_options = acp_config_to_options(&config)?;
        if internal_runtime {
            provider_options.entries.push(option_entry(
                INTERNAL_PROFILE_ROLE_OPTION_KEY,
                INTERNAL_AGENT_RUNTIME_PROFILE_ROLE,
            ));
        }
        self.create_profile(ProviderProfileCreateRequest {
            agent_id,
            kind: ProviderKind::Acp,
            display_name,
            account_alias,
            base_url: None,
            default_model: config.models.first().cloned(),
            small_model: None,
            large_model: None,
            configured_models: config
                .models
                .iter()
                .map(|model| vibex_core::ProviderConfiguredModel {
                    id: model.clone(),
                    display_name: None,
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                })
                .collect(),
            reasoning_effort: None,
            sandbox_defaults: None,
            network_defaults: None,
            permission_defaults: None,
            provider_options: Some(provider_options),
            secret_references: Vec::new(),
        })
    }

    /// The ACP config a launch should use, read from the v2 runtime Profile when
    /// there is one.
    ///
    /// This is the step that lets the launch path stop depending on the legacy row.
    /// The v2 runtime Profile now carries the whole `AcpProviderConfig`, including
    /// the catalogue, so a session can be described from it alone. The legacy row
    /// stays as the fallback for a Profile written before this existed, and for the
    /// per-kind local defaults, which never had a runtime Profile of their own.
    pub fn get_acp_profile_config_for_launch(
        &self,
        provider_profile_id: ProviderProfileId,
    ) -> VibexResult<AcpProviderConfig> {
        let conn = self.open_connection()?;
        if let Some(runtime) = vibex_db::AgentRuntimeProfileRepository::get_by_legacy_profile(
            &conn,
            &provider_profile_id,
        )? {
            let mut config = AcpProviderConfig {
                command: runtime.command,
                args: runtime.args,
                env: runtime.safe_env_references,
                cwd_template: runtime.cwd_template,
                process_strategy: runtime.process_strategy,
                terminal_tools: runtime.host_capabilities.terminal,
                terminal_auth: runtime.host_capabilities.terminal_auth,
                models: runtime.models,
                modes: runtime.modes,
                features: runtime.features,
                disabled_tools: runtime.disabled_tools,
            };
            apply_dynamic_agent_program_to_profile_config(
                &conn,
                &runtime.version_identity.route.agent_id,
                &mut config,
            )?;
            return Ok(config);
        }
        drop(conn);
        let mut config = self.get_acp_profile_config(provider_profile_id.clone())?;
        let conn = self.open_connection()?;
        if let Some(profile) = ProviderProfileRepository::get(&conn, &provider_profile_id)? {
            apply_dynamic_agent_program_to_profile_config(&conn, &profile.agent_id, &mut config)?;
        }
        Ok(config)
    }

    pub fn get_acp_profile_config(
        &self,
        provider_profile_id: ProviderProfileId,
    ) -> VibexResult<AcpProviderConfig> {
        let conn = self.open_connection()?;
        let mut profile =
            ProviderProfileRepository::get(&conn, &provider_profile_id)?.ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "provider profile was not found",
                )
                .with_diagnostic("providerProfileId", provider_profile_id.as_str())
            })?;
        if profile.kind != ProviderKind::Acp {
            return Err(VibexError::validation(
                "acp_profile_kind_mismatch",
                "ACP config is only available for ACP provider profiles",
            )
            .with_diagnostic("providerProfileId", profile.id.as_str())
            .with_diagnostic("providerKind", profile.kind.to_string()));
        }
        let mut config = acp_config_from_options(&profile.provider_options)?.ok_or_else(|| {
            VibexError::validation(
                "acp_config_missing",
                "ACP provider profile is missing typed ACP configuration",
            )
            .with_diagnostic("providerProfileId", profile.id.as_str())
        })?;
        if native_import::hydrate_cc_switch_claude_profile_config(&mut profile, &mut config)? {
            profile.updated_at_ms =
                unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
            ProviderProfileRepository::update(&conn, &profile)?;
            self.sync_legacy_projection(&conn, &profile)?;
            self.notify_profile_saved(&profile);
        }
        Ok(config)
    }

    /// Persists the exact environment variables advertised by one ACP auth
    /// method. Secret values live only in the OS keychain; the profile stores
    /// opaque references so multiple profiles can switch independently.
    pub fn update_agent_auth_environment(
        &self,
        request: AgentAuthEnvironmentUpdateRequest,
    ) -> VibexResult<ProviderProfile> {
        let conn = self.open_connection()?;
        let mut profile = ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "Provider Profile was not found for Agent authentication",
                )
            })?;
        if profile.agent_id != request.agent_id {
            return Err(VibexError::validation(
                "agent_auth_profile_mismatch",
                "Provider Profile belongs to another Agent",
            ));
        }
        if profile.kind != ProviderKind::Acp {
            return Err(VibexError::validation(
                "agent_auth_profile_kind_invalid",
                "Agent environment authentication requires an ACP Provider Profile",
            ));
        }
        let method_id = request.method_id.as_str();
        if method_id.is_empty()
            || method_id.trim().is_empty()
            || method_id.chars().count() > 512
            || method_id.chars().any(char::is_control)
        {
            return Err(VibexError::validation(
                "agent_auth_method_id_invalid",
                "Agent authentication method id is invalid",
            ));
        }
        let mut config = acp_config_from_options(&profile.provider_options)?.ok_or_else(|| {
            VibexError::validation(
                "acp_config_missing",
                "ACP Provider Profile is missing its typed runtime configuration",
            )
        })?;
        let projected_secrets = self
            .plan_legacy_agent_provider_projection(&profile.id, "agent-auth")
            .ok()
            .into_iter()
            .flat_map(|plan| plan.secret_env)
            .filter_map(|entry| {
                entry
                    .secret_reference
                    .legacy_secret_reference_id
                    .map(|secret_id| {
                        (
                            entry.key,
                            (
                                secret_id,
                                entry.secret_reference.lookup_key,
                                entry.secret_reference.backend,
                            ),
                        )
                    })
            })
            .collect::<HashMap<_, _>>();
        let mut seen = HashSet::new();
        let mut secrets_to_delete = HashSet::new();
        let mut secret_writes = Vec::new();

        for input in request.values {
            let name = input.name.trim();
            if !is_valid_env_key(name) || !seen.insert(name.to_string()) {
                return Err(VibexError::validation(
                    "agent_auth_env_key_invalid",
                    "Agent authentication environment variable is invalid or duplicated",
                )
                .with_diagnostic("envKey", name));
            }
            let value = input
                .value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            if input.clear && value.is_some() {
                return Err(VibexError::validation(
                    "agent_auth_env_clear_value_conflict",
                    "Agent authentication value cannot be set and cleared together",
                )
                .with_diagnostic("envKey", name));
            }

            let existing_reference = config
                .env
                .iter()
                .find(|reference| reference.key == name)
                .cloned();
            let projected_secret = projected_secrets.get(name).cloned();
            let projected_secret_is_existing =
                projected_secret.as_ref().is_some_and(|(_, lookup_key, _)| {
                    existing_reference
                        .as_ref()
                        .and_then(|reference| reference.secret_lookup_key.as_deref())
                        == Some(lookup_key.as_str())
                });
            // A blank masked input means "keep the configured value". Only an
            // explicit clear intent removes a reference from the Profile.
            if value.is_none()
                && !input.clear
                && (existing_reference.is_some() || projected_secret.is_some())
            {
                continue;
            }
            if value.is_none() && !input.optional && !input.clear {
                return Err(VibexError::validation(
                    "agent_auth_env_value_required",
                    "A required Agent authentication value is missing",
                )
                .with_diagnostic("envKey", name));
            }

            config.env.retain(|reference| reference.key != name);
            if let Some(old_lookup) = existing_reference
                .as_ref()
                .and_then(|reference| reference.secret_lookup_key.as_ref())
                .filter(|_| !input.secret || value.is_none() || input.clear)
            {
                secrets_to_delete.insert(old_lookup.clone());
                profile
                    .secrets
                    .retain(|secret| secret.lookup_key != *old_lookup);
            }
            if let Some((secret_id, lookup_key, backend)) = projected_secret
                && (input.clear || value.is_some())
                && !projected_secret_is_existing
            {
                profile.secrets.retain(|secret| secret.id != secret_id);
                if secrets::is_local_secret_backend(backend) {
                    secrets_to_delete.insert(lookup_key);
                }
            }

            let Some(value) = value else {
                continue;
            };
            if input.secret {
                let write_backend = secrets::provider_secret_write_backend();
                let storage_hint = secrets::provider_secret_storage_hint(write_backend);
                let lookup_key = existing_reference
                    .as_ref()
                    .and_then(|reference| reference.secret_lookup_key.clone())
                    .filter(|lookup| !lookup.trim().is_empty())
                    .unwrap_or_else(|| {
                        format!("vibex-agent-auth-{}-{}", profile.id.as_str(), name)
                    });
                secret_writes.push((lookup_key.clone(), value.to_string()));
                let now = unix_timestamp_ms();
                if let Some(secret) = profile
                    .secrets
                    .iter_mut()
                    .find(|secret| secret.lookup_key == lookup_key)
                {
                    secret.backend = write_backend;
                    secret.setup_state = ProviderSecretSetupState::Available;
                    secret.display_label = name.to_string();
                    secret.redacted_hint = storage_hint.to_string();
                    secret.updated_at_ms = now.max(secret.updated_at_ms.saturating_add(1));
                } else {
                    profile.secrets.push(ProviderSecretReference {
                        id: RequestId::new(),
                        provider_profile_id: profile.id.clone(),
                        secret_kind: ProviderSecretKind::Environment,
                        backend: write_backend,
                        setup_state: ProviderSecretSetupState::Available,
                        lookup_key: lookup_key.clone(),
                        display_label: name.to_string(),
                        redacted_hint: storage_hint.to_string(),
                        created_at_ms: now,
                        updated_at_ms: now,
                    });
                }
                config.env.push(AcpProviderEnvReference {
                    key: name.to_string(),
                    source: AcpProviderEnvSource::SecretReference,
                    value: None,
                    secret_lookup_key: Some(lookup_key),
                    redacted_hint: storage_hint.to_string(),
                });
            } else {
                config.env.push(AcpProviderEnvReference {
                    key: name.to_string(),
                    source: AcpProviderEnvSource::Literal,
                    value: Some(value.to_string()),
                    secret_lookup_key: None,
                    redacted_hint: "configured".to_string(),
                });
            }
        }

        config.env.sort_by(|left, right| left.key.cmp(&right.key));
        validate_acp_config(&config)?;
        profile.provider_options = acp_config_to_options(&config)?;
        profile.updated_at_ms = unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
        let applied_secret_writes = apply_agent_auth_secret_writes(&secret_writes)?;
        let persisted = (|| -> VibexResult<ProviderProfile> {
            let transaction = conn.unchecked_transaction().map_err(|error| {
                VibexError::storage(
                    "agent_auth_environment_transaction_failed",
                    "failed to start Agent authentication environment update",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            ProviderProfileRepository::update(&transaction, &profile)?;
            ProviderSecretReferenceRepository::replace_for_profile(
                &transaction,
                &profile.id,
                &profile.secrets,
            )?;
            let updated =
                ProviderProfileRepository::get(&transaction, &profile.id)?.ok_or_else(|| {
                    VibexError::storage(
                        "agent_auth_environment_readback_failed",
                        "failed to read Provider Profile after Agent authentication update",
                    )
                })?;
            transaction.commit().map_err(|error| {
                VibexError::storage(
                    "agent_auth_environment_commit_failed",
                    "failed to commit Agent authentication environment update",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            Ok(updated)
        })();
        let updated = match persisted {
            Ok(updated) => updated,
            Err(error) => {
                let rollback_failures = rollback_agent_auth_secret_writes(&applied_secret_writes);
                return Err(if rollback_failures == 0 {
                    error
                } else {
                    error.with_diagnostic("keychainRollbackFailures", rollback_failures.to_string())
                });
            }
        };
        let projection_result = self.sync_legacy_projection(&conn, &updated);
        self.notify_profile_saved(&updated);
        let retained_secret_lookups = updated
            .secrets
            .iter()
            .map(|secret| secret.lookup_key.as_str())
            .collect::<HashSet<_>>();
        for lookup_key in secrets_to_delete {
            if !retained_secret_lookups.contains(lookup_key.as_str()) {
                let _ = secrets::delete_provider_secret(&lookup_key);
            }
        }
        projection_result?;
        Ok(updated)
    }

    /// Returns the typed ACP command configuration owned by an Agent. This
    /// deliberately does not inspect or require a model Provider Profile and
    /// is used for Agent-level runtime capability discovery.
    pub fn get_agent_acp_runtime_config(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<AcpProviderConfig> {
        let conn = self.open_connection()?;
        default_acp_runtime_config_for_agent(&conn, agent_id)
    }

    pub fn get_codex_runtime_config(
        &self,
        provider_profile_id: ProviderProfileId,
        model_override: Option<String>,
    ) -> VibexResult<CodexProviderRuntimeConfig> {
        let conn = self.open_connection()?;
        let profile =
            ProviderProfileRepository::get(&conn, &provider_profile_id)?.ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "provider profile was not found",
                )
                .with_diagnostic("providerProfileId", provider_profile_id.as_str())
            })?;
        if agent_model_provider_kind(&profile.agent_id) != ProviderKind::Codex {
            return Err(VibexError::validation(
                "codex_profile_kind_mismatch",
                "Codex runtime config requires a Codex Agent provider profile",
            )
            .with_diagnostic("providerProfileId", profile.id.as_str())
            .with_diagnostic("providerKind", profile.kind.to_string()));
        }
        codex_runtime_config_from_profile(&profile, model_override)
    }

    pub fn update_acp_profile_config(
        &self,
        request: AcpProviderProfileUpdateRequest,
    ) -> VibexResult<ProviderProfile> {
        let provider_options = acp_config_to_options(&request.config)?;
        let conn = self.open_connection()?;
        let profile = ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "provider profile was not found",
                )
                .with_diagnostic("providerProfileId", request.provider_profile_id.as_str())
            })?;
        if profile.kind != ProviderKind::Acp {
            return Err(VibexError::validation(
                "acp_profile_kind_mismatch",
                "ACP config updates require an ACP provider profile",
            )
            .with_diagnostic("providerProfileId", profile.id.as_str())
            .with_diagnostic("providerKind", profile.kind.to_string()));
        }
        drop(conn);

        self.update_profile(ProviderProfileUpdateRequest {
            provider_profile_id: request.provider_profile_id,
            display_name: None,
            status: None,
            account_alias: None,
            base_url: None,
            default_model: request.config.models.first().cloned(),
            small_model: None,
            large_model: None,
            configured_models: Some(
                request
                    .config
                    .models
                    .iter()
                    .map(|model| vibex_core::ProviderConfiguredModel {
                        id: model.clone(),
                        display_name: None,
                        enabled: true,
                        wire_api: None,
                        capabilities: Default::default(),
                    })
                    .collect(),
            ),
            reasoning_effort: None,
            sandbox_defaults: None,
            network_defaults: None,
            permission_defaults: None,
            provider_options: Some(provider_options),
        })
    }

    pub fn duplicate_profile(
        &self,
        request: ProviderProfileDuplicateRequest,
    ) -> VibexResult<ProviderProfile> {
        validate_display_name(&request.display_name)?;
        let conn = self.open_connection()?;
        let source = ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "provider profile was not found",
                )
                .with_diagnostic("providerProfileId", request.provider_profile_id.as_str())
            })?;
        let now = unix_timestamp_ms();
        let id = ProviderProfileId::new();
        let mut duplicate = ProviderProfile {
            id: id.clone(),
            display_name: request.display_name,
            status: ProviderProfileStatus::Enabled,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
            secrets: Vec::new(),
            ..source
        };
        duplicate.secrets = source
            .secrets
            .into_iter()
            .map(|secret| vibex_core::ProviderSecretReference {
                id: RequestId::new(),
                provider_profile_id: id.clone(),
                created_at_ms: now,
                updated_at_ms: now,
                ..secret
            })
            .collect();
        ProviderProfileRepository::insert(&conn, &duplicate)?;
        let created = ProviderProfileRepository::get(&conn, &duplicate.id)?.ok_or_else(|| {
            VibexError::storage(
                "provider_profile_duplicate_readback_failed",
                "failed to read provider profile after duplicate",
            )
        })?;
        self.sync_legacy_projection(&conn, &created)?;
        self.notify_profile_saved(&created);
        Ok(created)
    }

    /// Materialises a shared Provider into a legacy Profile for one Agent.
    ///
    /// A shared record is Agent-neutral: it carries addresses and a model list,
    /// and its protocol lives on each endpoint. The launch path needs the other
    /// shape — one `ProviderProfile` owned by the Agent, with a single `base_url`,
    /// a `wireApi` pin and an ACP config — so this is where the two meet.
    ///
    /// The protocol is taken from the endpoint the record publishes: a
    /// protocol-specific address decides it, and a record with only a
    /// provider-wide address leaves the pin unset, which the projection then
    /// resolves from the Agent's own first supported interface.
    /// The same, on a connection the caller already holds.
    ///
    /// The connection matters: opening one runs the migrations, and their backfill
    /// projects every unbound launch row into a shared record. Materialising on a
    /// private connection therefore created a second shared record before the
    /// caller could link the new row to the Provider it belongs to.
    fn materialize_legacy_profile_for_agent(
        &self,
        conn: &vibex_db::DbConnection,
        shared: &vibex_core::ModelProviderProfile,
        agent_id: &AgentId,
    ) -> VibexResult<ProviderProfile> {
        // Always `Acp`, never the Agent's own kind.
        //
        // `ProviderKind::Claude` and `Codex` name the config file an Agent owns —
        // `~/.claude/settings.json`, `~/.codex/config.toml` — which is what the
        // native importer needs. They are not a launch contract: the ACP runtime
        // refuses any Profile whose kind is not `Acp`
        // (`provider_profile_route_unavailable`), so a bound Provider materialised
        // with one of those kinds could not be started at all, and would not appear
        // in the composer's selector either.
        //
        // This also makes binding agree with adding a Provider on the Agent page,
        // which has always produced `Acp`. Two entry points writing the same
        // Provider with different kinds is what made the same Provider selectable
        // from one and invisible from the other.
        let kind = ProviderKind::Acp;
        // A shared record may publish one address per protocol, and different
        // Agents speak different ones. Picking the record's first protocol
        // blindly pinned every binding to it: an OpenCode Go record starts on
        // Chat, so a Claude binding was written with an interface Claude does
        // not implement and only failed later, inside the projection, after the
        // Provider had already been saved. Choose a protocol this Agent
        // declares instead.
        let supported_protocols = agent_supported_wire_protocols(agent_id).unwrap_or_default();
        let protocol_endpoints = shared
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.wire_protocol_id.is_some());
        let chosen_endpoint = if supported_protocols.is_empty() {
            // No descriptor: the Agent's interfaces are unknown, so the record's
            // own order is the only answer available.
            protocol_endpoints.clone().next()
        } else {
            protocol_endpoints.clone().find(|endpoint| {
                endpoint
                    .wire_protocol_id
                    .as_deref()
                    .is_some_and(|protocol| {
                        supported_protocols
                            .iter()
                            .any(|supported| supported == protocol)
                    })
            })
        };
        if chosen_endpoint.is_none()
            && !supported_protocols.is_empty()
            && let Some(endpoint) = protocol_endpoints.clone().next()
        {
            // The record publishes protocols, but none of them is one this
            // Agent can speak. Refusing here names the moment the mismatch
            // happens instead of storing a binding the projection will reject.
            return Err(unsupported_model_interface(
                agent_id,
                endpoint.wire_protocol_id.as_deref().unwrap_or_default(),
            ));
        }
        let wire_api = chosen_endpoint
            .and_then(|endpoint| endpoint.wire_protocol_id.as_deref())
            .and_then(vibex_core::ProviderModelWireApi::from_wire_protocol_id);
        let base_url = chosen_endpoint
            .map(|endpoint| endpoint.url.clone())
            .or_else(|| {
                shared
                    .endpoints
                    .iter()
                    .find(|endpoint| endpoint.wire_protocol_id.is_none())
                    .or_else(|| shared.endpoints.first())
                    .map(|endpoint| endpoint.url.clone())
            });
        let mut provider_options = vibex_core::ProviderOptions::empty();
        if let Some(wire_api) = wire_api {
            provider_options
                .entries
                .push(vibex_core::ProviderBindingMetadata {
                    key: "wireApi".to_string(),
                    value: wire_api.wire_protocol_id().to_string(),
                });
        }
        for endpoint in &shared.endpoints {
            let Some(protocol) = endpoint.wire_protocol_id.as_deref() else {
                continue;
            };
            let Some(wire_api) = vibex_core::ProviderModelWireApi::from_wire_protocol_id(protocol)
            else {
                continue;
            };
            provider_options
                .entries
                .push(vibex_core::ProviderBindingMetadata {
                    key: wire_api.protocol_base_url_option_key(),
                    value: endpoint.url.clone(),
                });
        }
        // The shared record owns the note and the website; the launch row has
        // the two shapes the launch path and the import markers still read.
        if let Some(website) = shared.metadata.website_url.as_deref() {
            provider_options
                .entries
                .push(vibex_core::ProviderBindingMetadata {
                    key: "ccSwitchWebsiteUrl".to_string(),
                    value: website.to_string(),
                });
        }
        let models = shared
            .configured_models
            .iter()
            .map(|model| {
                let model_wire_api = shared_model_wire_api(model)
                    .filter(|declared| {
                        supported_protocols.is_empty()
                            || supported_protocols
                                .iter()
                                .any(|supported| supported == declared.wire_protocol_id())
                    })
                    .or(wire_api);
                ProviderConfiguredModel {
                    id: model.id.clone(),
                    display_name: model.display_name.clone(),
                    enabled: model.enabled,
                    wire_api: model_wire_api,
                    capabilities: model.capabilities.clone(),
                }
            })
            .collect::<Vec<_>>();
        // The ACP runtime config this Agent launches with, exactly as the Agent
        // page's own create path inherits it. Without it the row has no ACP
        // configuration at all, and launching fails at `acp_config_missing` — the
        // Provider shows up, is selectable, and cannot start a session.
        let configured_acp_models =
            configured_acp_model_ids(&models, shared.default_model_id.as_deref());
        let provider_options =
            inherit_agent_acp_runtime_options(conn, agent_id, Some(provider_options))?;
        let provider_options = with_acp_configured_models(provider_options, configured_acp_models)?;
        let now = unix_timestamp_ms().max(1);
        let id = ProviderProfileId::new();
        let secrets = shared
            .credentials
            .iter()
            .filter_map(|credential| {
                let reference = credential.credential.secret_reference()?;
                Some(vibex_core::ProviderSecretReference {
                    id: RequestId::new(),
                    provider_profile_id: id.clone(),
                    secret_kind: vibex_core::ProviderSecretKind::ApiKey,
                    backend: reference.backend,
                    setup_state: reference.setup_state,
                    lookup_key: reference.lookup_key.clone(),
                    display_label: credential.display_label(),
                    redacted_hint: reference.redacted_hint.clone(),
                    created_at_ms: now,
                    updated_at_ms: now,
                })
            })
            .collect::<Vec<_>>();
        let profile = ProviderProfile {
            id: id.clone(),
            agent_id: agent_id.clone(),
            kind,
            display_name: shared.display_name.clone(),
            status: match shared.status {
                vibex_core::ModelProviderProfileStatus::Enabled => ProviderProfileStatus::Enabled,
                vibex_core::ModelProviderProfileStatus::Disabled => ProviderProfileStatus::Disabled,
            },
            account_alias: shared.metadata.note.clone(),
            base_url,
            default_model: shared.default_model_id.clone(),
            small_model: None,
            large_model: None,
            configured_models: models,
            reasoning_effort: None,
            sandbox_defaults: vibex_core::ProviderSandboxDefaults::workspace_write_ask_on_risk(),
            network_defaults: vibex_core::ProviderNetworkDefaults::local_default(),
            permission_defaults: vibex_core::ProviderPermissionDefaults::ask_on_risk(),
            provider_options,
            secrets,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        // Inserted on the caller's connection. Opening one here ran the
        // migrations, whose backfill projected this brand-new launch row into a
        // second shared record before the caller could link it to the Provider it
        // belongs to — one Provider, one row per Agent.
        ProviderProfileRepository::insert(conn, &profile)?;
        Ok(profile)
    }

    /// Gives one Agent its own Profile for a Provider another Agent already has.
    ///
    /// This is what the global Providers page offers as "use this Provider for
    /// another Agent". It copies rather than shares, because an Agent's provider
    /// is projected through its own legacy Profile: the protocol pin, the ACP
    /// config and the launch revision all belong to that row. Sharing the *v2*
    /// record is what makes the Keys and endpoints common; the legacy rows stay
    /// per-Agent so each Agent can launch with its own protocol.
    ///
    /// The copy keeps the source's Keys by reference, so rotating a Key on the
    /// shared Provider still reaches every Agent that uses it.
    pub fn bind_provider_to_agent(
        &self,
        request: vibex_core::AgentModelProviderBindRequest,
    ) -> VibexResult<ProviderProfile> {
        let conn = self.open_connection()?;
        require_agent_definition(&conn, &request.agent_id)?;
        // A Provider created on the global page has no legacy row to copy, so the
        // source is materialised from its shared record first. From here on the
        // two entry points behave the same: one legacy Profile per Agent.
        let source = match request.model_provider_profile_id.as_ref() {
            Some(shared_id) => {
                let shared = vibex_db::ModelProviderProfileRepository::get(&conn, shared_id)?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "model_provider_profile_not_found",
                            "shared Provider was not found",
                        )
                        .with_diagnostic("modelProviderProfileId", shared_id.as_str())
                    })?;
                // The materialised row already belongs to the target Agent, so
                // there is nothing left to copy: it is the answer itself.
                let created =
                    self.materialize_legacy_profile_for_agent(&conn, &shared, &request.agent_id)?;

                // Bind before anything can re-open the database: a connection
                // runs the migrations, and their backfill projects every launch
                // row whose binding does not name a Provider yet. Linking first is
                // what makes this row read as "already belongs to a Provider" — and
                // it is the binding, not the row, that says which one, because only
                // the first Agent's row is the record's own legacy identity.
                vibex_db::ProviderProjectionCompatibilityRepository::sync_legacy_profile_into_shared(
                    &conn, &created, &shared.id,
                )?;
                if request.make_default {
                    self.set_agent_model_provider_default(
                        vibex_core::AgentModelProviderSetDefaultRequest {
                            scope: vibex_core::ProviderProfileDefaultScope {
                                kind: vibex_core::ProviderDefaultScopeKind::Global,
                                project_id: None,
                                workspace_id: None,
                            },
                            agent_id: request.agent_id.clone(),
                            provider_profile_id: created.id.clone(),
                        },
                    )?;
                }

                self.notify_profile_saved(&created);
                return Ok(created);
            }
            None => ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
                .ok_or_else(|| {
                    VibexError::validation(
                        "provider_profile_not_found",
                        "provider profile was not found",
                    )
                    .with_diagnostic("providerProfileId", request.provider_profile_id.as_str())
                })?,
        };
        if source.agent_id == request.agent_id {
            return Err(VibexError::validation(
                "agent_model_provider_binding_same_agent",
                "the Provider already belongs to this Agent",
            )
            .with_diagnostic("agentId", request.agent_id.as_str()));
        }
        // The copy has to be launchable by the target Agent. Its protocol comes
        // from the source, and an interface the target cannot speak would fail
        // deep inside the projection instead of here.
        validate_agent_model_interfaces(
            &request.agent_id,
            &source.configured_models,
            Some(&source.provider_options),
        )?;
        let now = unix_timestamp_ms();
        let id = ProviderProfileId::new();
        let mut bound = ProviderProfile {
            id: id.clone(),
            agent_id: request.agent_id.clone(),
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
            secrets: Vec::new(),
            ..source.clone()
        };
        // The copy owns its own secret rows: two Profiles must never share a
        // secret id, or deleting one Key would remove it from both.
        bound.secrets = source
            .secrets
            .iter()
            .map(|secret| vibex_core::ProviderSecretReference {
                id: RequestId::new(),
                provider_profile_id: id.clone(),
                created_at_ms: now,
                updated_at_ms: now,
                ..secret.clone()
            })
            .collect();
        ProviderProfileRepository::insert(&conn, &bound)?;
        let created = ProviderProfileRepository::get(&conn, &bound.id)?.ok_or_else(|| {
            VibexError::storage(
                "agent_model_provider_bind_readback_failed",
                "failed to read the Provider after binding it to the Agent",
            )
        })?;
        self.sync_legacy_projection(&conn, &created)?;
        // The new Profile becomes the Agent's default only when the caller asked
        // for it; binding a second Provider to an Agent should not silently take
        // over from the one already in use.
        if request.make_default {
            self.set_agent_model_provider_default(
                vibex_core::AgentModelProviderSetDefaultRequest {
                    scope: vibex_core::ProviderProfileDefaultScope {
                        kind: vibex_core::ProviderDefaultScopeKind::Global,
                        project_id: None,
                        workspace_id: None,
                    },
                    agent_id: request.agent_id.clone(),
                    provider_profile_id: created.id.clone(),
                },
            )?;
        }
        self.notify_profile_saved(&created);
        Ok(created)
    }

    pub fn delete_profile(&self, request: ProviderProfileDeleteRequest) -> VibexResult<()> {
        if is_local_default_profile(&request.provider_profile_id) {
            return Err(VibexError::validation(
                "provider_profile_default_delete_rejected",
                "local default provider profiles cannot be deleted",
            )
            .with_diagnostic("providerProfileId", request.provider_profile_id.as_str()));
        }
        let mut conn = self.open_connection()?;
        ProviderProfileRepository::soft_delete(&mut conn, &request.provider_profile_id)?;
        self.mark_legacy_projection_deleted(
            &conn,
            &request.provider_profile_id,
            unix_timestamp_ms(),
        )?;
        drop(conn);
        self.notify_profile_deleted(&request.provider_profile_id);
        Ok(())
    }

    pub fn get_default(
        &self,
        scope: ProviderProfileDefaultScope,
        provider_kind: ProviderKind,
    ) -> VibexResult<ProviderProfileDefaultSelection> {
        validate_default_scope(&scope)?;
        let conn = self.open_connection()?;
        ProviderDefaultProfileRepository::get(&conn, scope, provider_kind)
    }

    pub fn set_default(
        &self,
        request: ProviderProfileSetDefaultRequest,
    ) -> VibexResult<ProviderProfileDefaultSelection> {
        validate_default_scope(&request.scope)?;
        let conn = self.open_connection()?;
        ProviderDefaultProfileRepository::set(&conn, request)
    }

    pub fn preview_injection(
        &self,
        request: ProviderInjectionPreviewRequest,
    ) -> VibexResult<ProviderInjectionPreview> {
        let conn = self.open_connection()?;
        let profile = ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "provider profile was not found",
                )
                .with_diagnostic("providerProfileId", request.provider_profile_id.as_str())
            })?;
        let mcp_servers =
            McpServerRepository::list_enabled_for_agent(&conn, &profile.agent_id, profile.kind)?;
        let skills =
            SkillRepository::list_enabled_for_agent(&conn, &profile.agent_id, profile.kind)?;
        let prompts = PromptRepository::list_enabled(&conn)?;
        let preview = build_preview(&profile, &mcp_servers, &skills, &prompts);
        if request.persist {
            ProviderInjectionPreviewRepository::insert(&conn, &request, &preview)?;
        }
        Ok(preview)
    }

    pub fn list_mcp_servers(&self) -> VibexResult<Vec<McpServer>> {
        let conn = self.open_connection()?;
        McpServerRepository::list(&conn)
    }

    pub fn create_mcp_server(&self, request: McpServerCreateRequest) -> VibexResult<McpServer> {
        validate_mcp_create_request(&request)?;
        let conn = self.open_connection()?;
        let server =
            McpServerRepository::from_create_request(normalize_mcp_create_request(request));
        McpServerRepository::insert(&conn, &server)?;
        McpServerRepository::get(&conn, &server.id)?.ok_or_else(|| {
            VibexError::storage(
                "mcp_server_create_readback_failed",
                "failed to read MCP server after create",
            )
        })
    }

    pub fn update_mcp_server(&self, request: McpServerUpdateRequest) -> VibexResult<McpServer> {
        let conn = self.open_connection()?;
        let mut server =
            McpServerRepository::get(&conn, &request.mcp_server_id)?.ok_or_else(|| {
                VibexError::validation("mcp_server_not_found", "MCP server was not found")
                    .with_diagnostic("mcpServerId", request.mcp_server_id.as_str())
            })?;

        if let Some(display_name) = request.display_name {
            validate_mcp_display_name(&display_name)?;
            server.display_name = display_name;
        }
        if let Some(transport_kind) = request.transport_kind {
            server.transport_kind = transport_kind;
        }
        if let Some(status) = request.status {
            server.status = status;
        }
        if let Some(scope_kind) = request.scope_kind {
            server.scope_kind = scope_kind;
        }
        if request.project_id.is_some() {
            server.project_id = request.project_id;
        }
        if request.workspace_id.is_some() {
            server.workspace_id = request.workspace_id;
        }
        if request.command.is_some() {
            server.command = request.command;
        }
        if let Some(args) = request.args {
            server.args = args;
        }
        if let Some(env) = request.env {
            server.env = env;
        }
        if request.url.is_some() {
            server.url = request.url;
        }
        if let Some(headers) = request.headers {
            server.headers = headers;
        }
        if request.description.is_some() {
            server.description = request.description;
        }
        if let Some(tags) = request.tags {
            server.tags = tags;
        }
        validate_mcp_server_record(&server)?;
        server.updated_at_ms = unix_timestamp_ms();
        McpServerRepository::update(&conn, &server)?;
        let server_id = server.id;
        // An Agent that reads its own MCP file has to receive updated headers,
        // URLs, and launcher settings immediately rather than waiting for a
        // matrix toggle or explicit native export.
        self.refresh_agent_native_mcp(
            &conn,
            server.agent_matrix.into_iter().map(|entry| entry.agent_id),
        );
        McpServerRepository::get(&conn, &server_id)?.ok_or_else(|| {
            VibexError::storage(
                "mcp_server_update_readback_failed",
                "failed to read MCP server after update",
            )
        })
    }

    pub fn delete_mcp_server(&self, request: McpServerDeleteRequest) -> VibexResult<()> {
        let conn = self.open_connection()?;
        let server = McpServerRepository::get(&conn, &request.mcp_server_id)?.ok_or_else(|| {
            VibexError::validation("mcp_server_not_found", "MCP server was not found")
                .with_diagnostic("mcpServerId", request.mcp_server_id.as_str())
        })?;
        McpServerRepository::soft_delete(&conn, &request.mcp_server_id)?;
        // A deleted server must disappear from every Agent that reads its own
        // MCP file, not just from the database.
        self.refresh_agent_native_mcp(
            &conn,
            server.agent_matrix.into_iter().map(|entry| entry.agent_id),
        );
        Ok(())
    }

    pub fn set_mcp_server_provider_matrix(
        &self,
        request: McpServerSetProviderMatrixRequest,
    ) -> VibexResult<McpServer> {
        let conn = self.open_connection()?;
        if McpServerRepository::get(&conn, &request.mcp_server_id)?.is_none() {
            return Err(
                VibexError::validation("mcp_server_not_found", "MCP server was not found")
                    .with_diagnostic("mcpServerId", request.mcp_server_id.as_str()),
            );
        }
        let now = unix_timestamp_ms();
        let matrix: Vec<_> = request
            .provider_matrix
            .into_iter()
            .map(|entry| McpServerProviderMatrix {
                provider_kind: entry.provider_kind,
                enabled: entry.enabled,
                updated_at_ms: now,
            })
            .collect();
        McpServerRepository::replace_provider_matrix(&conn, &request.mcp_server_id, &matrix)?;
        McpServerRepository::get(&conn, &request.mcp_server_id)?.ok_or_else(|| {
            VibexError::storage(
                "mcp_server_matrix_readback_failed",
                "failed to read MCP server after matrix update",
            )
        })
    }

    pub fn set_mcp_server_agent_matrix(
        &self,
        request: McpServerSetAgentMatrixRequest,
    ) -> VibexResult<McpServer> {
        let conn = self.open_connection()?;
        if McpServerRepository::get(&conn, &request.mcp_server_id)?.is_none() {
            return Err(
                VibexError::validation("mcp_server_not_found", "MCP server was not found")
                    .with_diagnostic("mcpServerId", request.mcp_server_id.as_str()),
            );
        }
        let previous = McpServerRepository::list_agent_matrix(&conn, &request.mcp_server_id)?;
        let now = unix_timestamp_ms();
        let matrix = request
            .agent_matrix
            .into_iter()
            .map(|entry| McpServerAgentMatrix {
                agent_id: entry.agent_id,
                enabled: entry.enabled,
                source_kind: entry.source_kind,
                updated_at_ms: now,
            })
            .collect::<Vec<_>>();
        McpServerRepository::replace_agent_matrix(&conn, &request.mcp_server_id, &matrix)?;
        // An Agent that reads its own MCP file has to see the new state now,
        // including the Agents this matrix dropped entirely.
        self.refresh_agent_native_mcp(
            &conn,
            previous
                .into_iter()
                .map(|entry| entry.agent_id)
                .chain(matrix.iter().map(|entry| entry.agent_id.clone())),
        );
        McpServerRepository::get(&conn, &request.mcp_server_id)?.ok_or_else(|| {
            VibexError::storage(
                "mcp_server_agent_matrix_readback_failed",
                "failed to read MCP server after agent matrix update",
            )
        })
    }

    pub fn list_mcp_server_agent_matrix(
        &self,
        request: McpServerAgentMatrixListRequest,
    ) -> VibexResult<Vec<McpServerAgentMatrix>> {
        let conn = self.open_connection()?;
        if McpServerRepository::get(&conn, &request.mcp_server_id)?.is_none() {
            return Err(
                VibexError::validation("mcp_server_not_found", "MCP server was not found")
                    .with_diagnostic("mcpServerId", request.mcp_server_id.as_str()),
            );
        }
        McpServerRepository::list_agent_matrix(&conn, &request.mcp_server_id)
    }

    pub fn list_mcp_servers_for_agent(
        &self,
        request: McpServerForAgentListRequest,
    ) -> VibexResult<Vec<McpServer>> {
        let conn = self.open_connection()?;
        McpServerRepository::list_enabled_for_agent(&conn, &request.agent_id, request.provider_kind)
    }

    pub fn discover_mcp_sources(
        &self,
        request: McpServerDiscoverRequest,
    ) -> VibexResult<McpServerDiscoveryResponse> {
        let conn = self.open_connection()?;
        let existing = McpServerRepository::list(&conn)?;
        let mut discoveries = Vec::new();
        let mut diagnostics = Vec::new();
        for agent in self.import_scan_agents(request.source_agent_id)? {
            let response = discover_mcp_sources_for_agent(&agent, &existing);
            discoveries.extend(response.discoveries);
            diagnostics.extend(response.diagnostics);
        }
        Ok(McpServerDiscoveryResponse {
            discoveries,
            diagnostics,
        })
    }

    pub fn import_mcp_servers(
        &self,
        request: McpServerImportRequest,
    ) -> VibexResult<McpServerImportResult> {
        let conn = self.open_connection()?;
        let now = unix_timestamp_ms();
        let mut imported = Vec::new();
        let mut created_count = 0;
        let mut updated_count = 0;
        let mut diagnostics = Vec::new();

        for selection in request.selections {
            validate_mcp_create_request(&selection.candidate)?;
            let existing = find_existing_mcp_server(&conn, &selection.candidate)?;
            let mut server = if let Some(existing) = existing {
                updated_count += 1;
                merge_mcp_secret_references(existing, &selection.candidate)
            } else {
                created_count += 1;
                McpServerRepository::from_create_request(normalize_mcp_create_request(
                    selection.candidate.clone(),
                ))
            };
            merge_mcp_agent_matrix(
                &mut server.agent_matrix,
                import_enabled_agents(selection.source_agent_id, selection.enable_agent_ids),
                now,
            );
            if McpServerRepository::get(&conn, &server.id)?.is_some() {
                McpServerRepository::update(&conn, &server)?;
                McpServerRepository::replace_agent_matrix(&conn, &server.id, &server.agent_matrix)?;
            } else {
                McpServerRepository::insert(&conn, &server)?;
            }
            if let Some(readback) = McpServerRepository::get(&conn, &server.id)? {
                imported.push(readback);
            } else {
                diagnostics.push(diagnostic("mcpImportReadbackMissing", server.id.as_str()));
            }
        }

        Ok(McpServerImportResult {
            imported,
            created_count,
            updated_count,
            diagnostics,
        })
    }

    pub fn validate_mcp_server(
        &self,
        request: McpServerValidateRequest,
    ) -> VibexResult<McpServerValidationResult> {
        let conn = self.open_connection()?;
        let server = match (request.mcp_server_id, request.candidate) {
            (Some(id), _) => McpServerRepository::get(&conn, &id)?.ok_or_else(|| {
                VibexError::validation("mcp_server_not_found", "MCP server was not found")
                    .with_diagnostic("mcpServerId", id.as_str())
            })?,
            (None, Some(candidate)) => {
                McpServerRepository::from_create_request(normalize_mcp_create_request(candidate))
            }
            (None, None) => {
                return Err(VibexError::validation(
                    "mcp_server_validation_target_missing",
                    "MCP validation requires a server id or candidate",
                ));
            }
        };
        Ok(validate_mcp_server_result(&server))
    }

    pub fn list_skills(&self) -> VibexResult<Vec<Skill>> {
        let conn = self.open_connection()?;
        SkillRepository::list(&conn)
    }

    pub fn create_skill(&self, request: SkillCreateRequest) -> VibexResult<Skill> {
        validate_skill_create_request(&request)?;
        let conn = self.open_connection()?;
        let skill = SkillRepository::from_create_request(normalize_skill_create_request(request));
        SkillRepository::insert(&conn, &skill)?;
        SkillRepository::get(&conn, &skill.id)?.ok_or_else(|| {
            VibexError::storage(
                "skill_create_readback_failed",
                "failed to read Skill after create",
            )
        })
    }

    pub fn update_skill(&self, request: SkillUpdateRequest) -> VibexResult<Skill> {
        let conn = self.open_connection()?;
        let mut skill = SkillRepository::get(&conn, &request.skill_id)?.ok_or_else(|| {
            VibexError::validation("skill_not_found", "Skill was not found")
                .with_diagnostic("skillId", request.skill_id.as_str())
        })?;

        if let Some(display_name) = request.display_name {
            validate_skill_display_name(&display_name)?;
            skill.display_name = display_name;
        }
        if let Some(source_kind) = request.source_kind {
            skill.source_kind = source_kind;
        }
        if let Some(status) = request.status {
            skill.status = status;
        }
        if let Some(scope_kind) = request.scope_kind {
            skill.scope_kind = scope_kind;
        }
        if request.project_id.is_some() {
            skill.project_id = request.project_id;
        }
        if request.workspace_id.is_some() {
            skill.workspace_id = request.workspace_id;
        }
        if request.source_uri.is_some() {
            skill.source_uri = request.source_uri;
        }
        if request.description.is_some() {
            skill.description = request.description;
        }
        if let Some(tags) = request.tags {
            skill.tags = tags;
        }
        if request.content_preview.is_some() {
            skill.content_preview = request.content_preview;
        }
        if request.body.is_some() {
            skill.body = request.body;
        }
        validate_skill_record(&skill)?;
        skill.updated_at_ms = unix_timestamp_ms();
        SkillRepository::update(&conn, &skill)?;
        SkillRepository::get(&conn, &skill.id)?.ok_or_else(|| {
            VibexError::storage(
                "skill_update_readback_failed",
                "failed to read Skill after update",
            )
        })
    }

    pub fn delete_skill(&self, request: SkillDeleteRequest) -> VibexResult<()> {
        let conn = self.open_connection()?;
        if SkillRepository::get(&conn, &request.skill_id)?.is_none() {
            return Err(
                VibexError::validation("skill_not_found", "Skill was not found")
                    .with_diagnostic("skillId", request.skill_id.as_str()),
            );
        }
        SkillRepository::soft_delete(&conn, &request.skill_id)
    }

    pub fn set_skill_provider_matrix(
        &self,
        request: SkillSetProviderMatrixRequest,
    ) -> VibexResult<Skill> {
        let conn = self.open_connection()?;
        if SkillRepository::get(&conn, &request.skill_id)?.is_none() {
            return Err(
                VibexError::validation("skill_not_found", "Skill was not found")
                    .with_diagnostic("skillId", request.skill_id.as_str()),
            );
        }
        let now = unix_timestamp_ms();
        let matrix = request
            .provider_matrix
            .into_iter()
            .map(|entry| SkillProviderMatrix {
                provider_kind: entry.provider_kind,
                enabled: entry.enabled,
                updated_at_ms: now,
            })
            .collect::<Vec<_>>();
        SkillRepository::replace_provider_matrix(&conn, &request.skill_id, &matrix)?;
        SkillRepository::get(&conn, &request.skill_id)?.ok_or_else(|| {
            VibexError::storage(
                "skill_matrix_readback_failed",
                "failed to read Skill after matrix update",
            )
        })
    }

    pub fn set_skill_agent_matrix(
        &self,
        request: SkillSetAgentMatrixRequest,
    ) -> VibexResult<Skill> {
        let conn = self.open_connection()?;
        if SkillRepository::get(&conn, &request.skill_id)?.is_none() {
            return Err(
                VibexError::validation("skill_not_found", "Skill was not found")
                    .with_diagnostic("skillId", request.skill_id.as_str()),
            );
        }
        let now = unix_timestamp_ms();
        let matrix = request
            .agent_matrix
            .into_iter()
            .map(|entry| SkillAgentMatrix {
                agent_id: entry.agent_id,
                enabled: entry.enabled,
                source_kind: entry.source_kind,
                updated_at_ms: now,
            })
            .collect::<Vec<_>>();
        SkillRepository::replace_agent_matrix(&conn, &request.skill_id, &matrix)?;
        SkillRepository::get(&conn, &request.skill_id)?.ok_or_else(|| {
            VibexError::storage(
                "skill_agent_matrix_readback_failed",
                "failed to read Skill after agent matrix update",
            )
        })
    }

    pub fn list_skill_agent_matrix(
        &self,
        request: SkillAgentMatrixListRequest,
    ) -> VibexResult<Vec<SkillAgentMatrix>> {
        let conn = self.open_connection()?;
        if SkillRepository::get(&conn, &request.skill_id)?.is_none() {
            return Err(
                VibexError::validation("skill_not_found", "Skill was not found")
                    .with_diagnostic("skillId", request.skill_id.as_str()),
            );
        }
        SkillRepository::list_agent_matrix(&conn, &request.skill_id)
    }

    pub fn list_skills_for_agent(
        &self,
        request: SkillForAgentListRequest,
    ) -> VibexResult<Vec<Skill>> {
        let conn = self.open_connection()?;
        SkillRepository::list_enabled_for_agent(&conn, &request.agent_id, request.provider_kind)
    }

    pub fn discover_skill_sources(
        &self,
        request: SkillDiscoverRequest,
    ) -> VibexResult<SkillDiscoveryResponse> {
        let conn = self.open_connection()?;
        let existing = SkillRepository::list(&conn)?;
        let entries = self.scan_local_skills(skills::LocalSkillScanRequest {
            source_agent_id: request.source_agent_id,
            workspace_id: request.workspace_id,
        })?;
        let discoveries = entries
            .into_iter()
            .map(|entry| {
                let source_path = entry.manifest_path.display().to_string();
                let existing_skill_id = existing
                    .iter()
                    .find(|skill| skill.source_uri.as_deref() == Some(source_path.as_str()))
                    .map(|skill| skill.id.clone());
                SkillDiscovery {
                    discovery_id: format!(
                        "skill:local:{}:{}",
                        entry.root_source, entry.source_hash
                    ),
                    source_agent_id: entry.source_agent_id,
                    source_path: source_path.clone(),
                    import_key: source_path,
                    status: if existing_skill_id.is_some() {
                        ResourceDiscoveryStatus::AlreadyImported
                    } else {
                        ResourceDiscoveryStatus::Importable
                    },
                    display_name: entry
                        .name
                        .clone()
                        .unwrap_or_else(|| entry.command_name.clone()),
                    command_name: entry.command_name,
                    description: entry.description,
                    content_preview: entry.content_preview,
                    body: entry.body,
                    existing_skill_id,
                    diagnostics: Vec::new(),
                }
            })
            .collect();
        Ok(SkillDiscoveryResponse {
            discoveries,
            diagnostics: Vec::new(),
        })
    }

    pub fn import_skills(&self, request: SkillImportRequest) -> VibexResult<SkillImportResult> {
        let conn = self.open_connection()?;
        let now = unix_timestamp_ms();
        let mut imported = Vec::new();
        let mut created_count = 0;
        let mut updated_count = 0;

        for selection in request.selections {
            let mut skill = find_existing_skill_by_source_uri(&conn, &selection.source_path)?
                .unwrap_or_else(|| {
                    created_count += 1;
                    SkillRepository::from_create_request(normalize_skill_create_request(
                        SkillCreateRequest {
                            display_name: selection.display_name.clone(),
                            source_kind: SkillSourceKind::LocalFolder,
                            status: vibex_core::SkillStatus::Enabled,
                            scope_kind: vibex_core::SkillScopeKind::User,
                            project_id: None,
                            workspace_id: None,
                            source_uri: Some(selection.source_path.clone()),
                            description: selection.description.clone(),
                            tags: vec!["imported".to_string(), "local".to_string()],
                            content_preview: selection.content_preview.clone(),
                            body: selection.body.clone(),
                            provider_matrix: Vec::new(),
                        },
                    ))
                });
            if let Some(existing) = SkillRepository::get(&conn, &skill.id)? {
                updated_count += 1;
                // Re-import refreshes the stored manifest: the folder on disk is
                // the authority for a LocalFolder Skill, so a stale body would
                // make native export write yesterday's instructions.
                skill.body = selection.body.clone().or(existing.body);
                skill.content_preview = selection
                    .content_preview
                    .clone()
                    .or(existing.content_preview);
                SkillRepository::update(&conn, &skill)?;
            } else {
                SkillRepository::insert(&conn, &skill)?;
            }
            merge_skill_agent_matrix(
                &mut skill.agent_matrix,
                import_enabled_agents(selection.source_agent_id, selection.enable_agent_ids),
                now,
            );
            SkillRepository::replace_agent_matrix(&conn, &skill.id, &skill.agent_matrix)?;
            if let Some(readback) = SkillRepository::get(&conn, &skill.id)? {
                imported.push(readback);
            }
        }

        Ok(SkillImportResult {
            imported,
            created_count,
            updated_count,
            diagnostics: Vec::new(),
        })
    }

    pub fn validate_skill(
        &self,
        request: SkillValidateRequest,
    ) -> VibexResult<SkillValidationResult> {
        let conn = self.open_connection()?;
        let skill = match (request.skill_id, request.candidate) {
            (Some(id), _) => SkillRepository::get(&conn, &id)?.ok_or_else(|| {
                VibexError::validation("skill_not_found", "Skill was not found")
                    .with_diagnostic("skillId", id.as_str())
            })?,
            (None, Some(candidate)) => {
                SkillRepository::from_create_request(normalize_skill_create_request(candidate))
            }
            (None, None) => {
                return Err(VibexError::validation(
                    "skill_validation_target_missing",
                    "Skill validation requires a skill id or candidate",
                ));
            }
        };
        Ok(validate_skill_result(&skill))
    }

    pub fn list_prompts(&self) -> VibexResult<Vec<Prompt>> {
        let conn = self.open_connection()?;
        PromptRepository::list(&conn)
    }

    pub fn create_prompt(&self, request: PromptCreateRequest) -> VibexResult<Prompt> {
        validate_prompt_create_request(&request)?;
        let conn = self.open_connection()?;
        let prompt = PromptRepository::from_create_request(request);
        PromptRepository::insert(&conn, &prompt)?;
        PromptRepository::get(&conn, &prompt.id)?.ok_or_else(|| {
            VibexError::storage(
                "prompt_create_readback_failed",
                "failed to read Prompt after create",
            )
        })
    }

    pub fn update_prompt(&self, request: PromptUpdateRequest) -> VibexResult<Prompt> {
        let conn = self.open_connection()?;
        let mut prompt = PromptRepository::get(&conn, &request.prompt_id)?.ok_or_else(|| {
            VibexError::validation("prompt_not_found", "Prompt was not found")
                .with_diagnostic("promptId", request.prompt_id.as_str())
        })?;

        if let Some(display_name) = request.display_name {
            validate_prompt_display_name(&display_name)?;
            prompt.display_name = display_name;
        }
        if let Some(kind) = request.kind {
            prompt.kind = kind;
        }
        if let Some(status) = request.status {
            prompt.status = status;
        }
        if let Some(scope_kind) = request.scope_kind {
            prompt.scope_kind = scope_kind;
        }
        if request.project_id.is_some() {
            prompt.project_id = request.project_id;
        }
        if request.workspace_id.is_some() {
            prompt.workspace_id = request.workspace_id;
        }
        if let Some(body) = request.body {
            validate_prompt_body(&body)?;
            prompt.body = body;
        }
        if request.description.is_some() {
            prompt.description = request.description;
        }
        if let Some(tags) = request.tags {
            prompt.tags = tags;
        }
        validate_prompt_record(&prompt)?;
        prompt.updated_at_ms = unix_timestamp_ms();
        PromptRepository::update(&conn, &prompt)?;
        PromptRepository::get(&conn, &prompt.id)?.ok_or_else(|| {
            VibexError::storage(
                "prompt_update_readback_failed",
                "failed to read Prompt after update",
            )
        })
    }

    pub fn delete_prompt(&self, request: PromptDeleteRequest) -> VibexResult<()> {
        let conn = self.open_connection()?;
        if PromptRepository::get(&conn, &request.prompt_id)?.is_none() {
            return Err(
                VibexError::validation("prompt_not_found", "Prompt was not found")
                    .with_diagnostic("promptId", request.prompt_id.as_str()),
            );
        }
        PromptRepository::soft_delete(&conn, &request.prompt_id)
    }

    /// Records that the user inserted one Prompt into a composer.
    ///
    /// The composer orders quick phrases by this counter, so it is written on
    /// the authority instead of in the client that renders the popup.
    pub fn record_prompt_usage(
        &self,
        request: PromptUsageRecordRequest,
    ) -> VibexResult<PromptUsage> {
        let conn = self.open_connection()?;
        if PromptRepository::get(&conn, &request.prompt_id)?.is_none() {
            return Err(
                VibexError::validation("prompt_not_found", "Prompt was not found")
                    .with_diagnostic("promptId", request.prompt_id.as_str()),
            );
        }
        PromptUsageRepository::record_use(&conn, &request.prompt_id)
    }

    pub fn validate_prompt(
        &self,
        request: PromptValidateRequest,
    ) -> VibexResult<PromptValidationResult> {
        let conn = self.open_connection()?;
        let prompt = match (request.prompt_id, request.candidate) {
            (Some(id), _) => PromptRepository::get(&conn, &id)?.ok_or_else(|| {
                VibexError::validation("prompt_not_found", "Prompt was not found")
                    .with_diagnostic("promptId", id.as_str())
            })?,
            (None, Some(candidate)) => PromptRepository::from_create_request(candidate),
            (None, None) => {
                return Err(VibexError::validation(
                    "prompt_validation_target_missing",
                    "Prompt validation requires a prompt id or candidate",
                ));
            }
        };
        Ok(validate_prompt_result(&prompt))
    }

    pub fn list_hooks(&self) -> VibexResult<Vec<Hook>> {
        let conn = self.open_connection()?;
        HookRepository::list(&conn)
    }

    pub fn create_hook(&self, request: HookCreateRequest) -> VibexResult<Hook> {
        validate_hook_display_name(&request.display_name)?;
        let conn = self.open_connection()?;
        let hook = HookRepository::from_create_request(request);
        HookRepository::insert(&conn, &hook)?;
        HookRepository::get(&conn, &hook.id)?.ok_or_else(|| {
            VibexError::storage(
                "hook_create_readback_failed",
                "failed to read Hook after create",
            )
        })
    }

    pub fn update_hook(&self, request: HookUpdateRequest) -> VibexResult<Hook> {
        let conn = self.open_connection()?;
        let mut hook = HookRepository::get(&conn, &request.hook_id)?.ok_or_else(|| {
            VibexError::validation("hook_not_found", "Hook was not found")
                .with_diagnostic("hookId", request.hook_id.as_str())
        })?;

        if let Some(display_name) = request.display_name {
            validate_hook_display_name(&display_name)?;
            hook.display_name = display_name;
        }
        if let Some(provider_kind) = request.provider_kind {
            hook.provider_kind = provider_kind;
        }
        if let Some(event_kind) = request.event_kind {
            hook.event_kind = event_kind;
        }
        if let Some(status) = request.status {
            hook.status = status;
        }
        if let Some(install_state) = request.install_state {
            hook.install_state = install_state;
        }
        if request.command_preview.is_some() {
            hook.command_preview = request.command_preview;
        }
        if let Some(managed_marker) = request.managed_marker {
            hook.managed_marker = managed_marker;
        }
        if request.description.is_some() {
            hook.description = request.description;
        }
        hook.updated_at_ms = unix_timestamp_ms();
        HookRepository::update(&conn, &hook)?;
        HookRepository::get(&conn, &hook.id)?.ok_or_else(|| {
            VibexError::storage(
                "hook_update_readback_failed",
                "failed to read Hook after update",
            )
        })
    }

    pub fn delete_hook(&self, request: HookDeleteRequest) -> VibexResult<()> {
        let conn = self.open_connection()?;
        if HookRepository::get(&conn, &request.hook_id)?.is_none() {
            return Err(
                VibexError::validation("hook_not_found", "Hook was not found")
                    .with_diagnostic("hookId", request.hook_id.as_str()),
            );
        }
        HookRepository::soft_delete(&conn, &request.hook_id)
    }

    pub fn preview_hook_install(
        &self,
        request: HookInstallPreviewRequest,
    ) -> VibexResult<HookInstallPreview> {
        let conn = self.open_connection()?;
        let mut hook = HookRepository::get(&conn, &request.hook_id)?.ok_or_else(|| {
            VibexError::validation("hook_not_found", "Hook was not found")
                .with_diagnostic("hookId", request.hook_id.as_str())
        })?;
        let preview = build_hook_install_preview(&hook, request.target_path);
        HookRepository::insert_install_preview(&conn, &preview)?;
        hook.install_state = HookInstallState::PreviewOnly;
        hook.updated_at_ms = unix_timestamp_ms();
        HookRepository::update(&conn, &hook)?;
        Ok(preview)
    }

    pub fn list_health_summaries(&self) -> VibexResult<Vec<ProviderHealthSummary>> {
        let conn = self.open_connection()?;
        let profiles =
            visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)?;
        let records = ProviderHealthRepository::list_latest(&conn)?;
        Ok(build_health_summaries(&profiles, &records))
    }

    pub fn run_health_probes(
        &self,
        request: ProviderRunHealthProbesRequest,
    ) -> VibexResult<ProviderRunHealthProbesResult> {
        let conn = self.open_connection()?;
        let profiles =
            visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)?;
        let selected_profiles = filter_profiles(&profiles, request.provider_profile_ids.as_ref());
        let probe_kinds = request
            .probe_kinds
            .unwrap_or_else(|| ProviderHealthProbeKind::all().to_vec());
        let now = unix_timestamp_ms();
        let mut results = Vec::new();

        for profile in selected_profiles {
            for probe_kind in &probe_kinds {
                let result = provider_health_probe_result(profile, *probe_kind, now)?;
                ProviderHealthRepository::insert(&conn, &result)?;
                results.push(result);
            }
        }

        let latest = ProviderHealthRepository::list_latest(&conn)?;
        let summaries = build_health_summaries(&profiles, &latest);
        Ok(ProviderRunHealthProbesResult {
            results,
            summaries,
            created_at_ms: now,
        })
    }

    pub fn list_capability_summaries(&self) -> VibexResult<Vec<ProviderCapabilitySummary>> {
        let conn = self.open_connection()?;
        let profiles =
            visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)?;
        let records = ProviderCapabilityRepository::list_latest(&conn)?;
        Ok(build_capability_summaries(
            &profiles,
            &records,
            unix_timestamp_ms(),
        ))
    }

    pub fn run_capability_probes(
        &self,
        request: ProviderRunCapabilityProbesRequest,
    ) -> VibexResult<ProviderRunCapabilityProbesResult> {
        let conn = self.open_connection()?;
        let profiles =
            visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)?;
        let selected_profiles = filter_profiles(&profiles, request.provider_profile_ids.as_ref());
        let now = unix_timestamp_ms();
        let mut results = Vec::new();

        for profile in selected_profiles {
            let result = deterministic_capability_probe_result(profile, now);
            ProviderCapabilityRepository::insert(&conn, &result)?;
            results.push(result);
        }

        let latest = ProviderCapabilityRepository::list_latest(&conn)?;
        let summaries = build_capability_summaries(&profiles, &latest, now);
        Ok(ProviderRunCapabilityProbesResult {
            results,
            summaries,
            created_at_ms: now,
        })
    }

    pub fn list_usage_summaries(
        &self,
        request: ProviderUsageListRequest,
    ) -> VibexResult<Vec<ProviderUsageSummary>> {
        let conn = self.open_connection()?;
        let profiles =
            visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)?;
        let selected_profiles = filter_profiles(&profiles, request.provider_profile_ids.as_ref());
        let records = ProviderUsageRepository::list_latest(&conn)?;
        Ok(build_usage_summaries(
            &selected_profiles,
            &records,
            request.include_empty,
        ))
    }

    pub fn list_failover_recommendations(
        &self,
        request: ProviderFailoverRecommendationRequest,
    ) -> VibexResult<Vec<ProviderFailoverRecommendation>> {
        let conn = self.open_connection()?;
        let profiles =
            visible_model_provider_profiles(&conn, ProviderProfileRepository::list(&conn)?)?;
        let selected_profiles = filter_profiles(&profiles, request.provider_profile_ids.as_ref());
        let health_records = ProviderHealthRepository::list_latest(&conn)?;
        let usage_records = ProviderUsageRepository::list_latest(&conn)?;
        let health = build_health_summaries(&profiles, &health_records);
        let all_profile_refs: Vec<_> = profiles.iter().collect();
        let usage = build_usage_summaries(&all_profile_refs, &usage_records, true);
        Ok(build_failover_recommendations(
            &selected_profiles,
            &profiles,
            &health,
            &usage,
        ))
    }

    fn open_connection(&self) -> VibexResult<vibex_db::DbConnection> {
        let mut conn = open_database(&self.db_path)?;
        // Every repository method opens its own connection, and the Config
        // Center snapshot calls dozens of them. Migrations are process-wide
        // and already applied at startup, so repeating the whole migration
        // chain for each read was turning a snapshot into seconds of work.
        // The recorded schema version is the cache: it lives in the database
        // itself, so a restored or replaced file reports the version it really
        // carries and runs the chain again without a filesystem probe.
        if !database_is_current(&conn)? {
            apply_migrations(&mut conn)?;
        }
        Ok(conn)
    }
}

const ACP_CONFIG_OPTION_KEY: &str = "acp.config.v1";
const INTERNAL_PROFILE_ROLE_OPTION_KEY: &str = "vibex.internal.profileRole";
const INTERNAL_AGENT_RUNTIME_PROFILE_ROLE: &str = "agent_runtime";
const OPENCODE_PRESET_ID: &str = "opencode";
const DEFAULT_AGENT_CWD_SCOPE: &str = "home";

fn import_enabled_agents(
    source_agent_id: AgentId,
    explicit_agent_ids: Vec<AgentId>,
) -> Vec<AgentId> {
    if explicit_agent_ids.is_empty() {
        vec![source_agent_id]
    } else {
        let mut seen = HashSet::new();
        explicit_agent_ids
            .into_iter()
            .filter(|agent_id| seen.insert(agent_id.clone()))
            .collect()
    }
}

fn merge_mcp_agent_matrix(
    matrix: &mut Vec<McpServerAgentMatrix>,
    enabled_agent_ids: Vec<AgentId>,
    now: i64,
) {
    for agent_id in enabled_agent_ids {
        if let Some(entry) = matrix.iter_mut().find(|entry| entry.agent_id == agent_id) {
            entry.enabled = true;
            entry.updated_at_ms = now;
        } else {
            matrix.push(McpServerAgentMatrix {
                agent_id,
                enabled: true,
                source_kind: ResourceAgentMatrixSourceKind::NativeImport,
                updated_at_ms: now,
            });
        }
    }
}

fn merge_skill_agent_matrix(
    matrix: &mut Vec<SkillAgentMatrix>,
    enabled_agent_ids: Vec<AgentId>,
    now: i64,
) {
    for agent_id in enabled_agent_ids {
        if let Some(entry) = matrix.iter_mut().find(|entry| entry.agent_id == agent_id) {
            entry.enabled = true;
            entry.updated_at_ms = now;
        } else {
            matrix.push(SkillAgentMatrix {
                agent_id,
                enabled: true,
                source_kind: ResourceAgentMatrixSourceKind::NativeImport,
                updated_at_ms: now,
            });
        }
    }
}

impl ProviderConfigService {
    fn import_scan_agents(
        &self,
        source_agent_id: Option<AgentId>,
    ) -> VibexResult<Vec<AgentSnapshotEntry>> {
        let conn = self.open_connection()?;
        let definitions = builtin_agent_definitions();
        let configs = AgentConfigRepository::list(&conn)?;
        let discoveries =
            AgentDiscoveryRepository::latest_by_agent(&conn, DEFAULT_AGENT_CWD_SCOPE)?;
        let managed_installations = AgentManagedInstallationRepository::list(&conn)?
            .into_iter()
            .map(|record| (record.agent_id.clone(), record))
            .collect::<HashMap<_, _>>();
        let snapshots =
            build_agent_snapshots(definitions, configs, discoveries, &managed_installations);
        if let Some(source_agent_id) = source_agent_id {
            let agent = snapshots
                .into_iter()
                .find(|agent| agent.id == source_agent_id)
                .ok_or_else(|| {
                    VibexError::validation("agent_not_found", "Agent was not found")
                        .with_diagnostic("agentId", source_agent_id.as_str())
                })?;
            return Ok(vec![agent]);
        }
        Ok(snapshots.into_iter().filter(|agent| agent.added).collect())
    }
}

const MAX_MCP_DISCOVERY_CONFIG_BYTES: usize = 4 * 1024 * 1024;

fn read_bounded_mcp_config_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read as _;

    let file = fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > max_bytes as u64 {
        return None;
    }
    let capacity = usize::try_from(metadata.len().min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn discover_mcp_sources_for_agent(
    agent: &AgentSnapshotEntry,
    existing: &[McpServer],
) -> McpServerDiscoveryResponse {
    let mut discoveries = Vec::new();
    let mut diagnostics = Vec::new();
    for path in mcp_existing_config_paths_for_agent(agent) {
        let source_path = path.to_string_lossy().to_string();
        let Some(content) = read_bounded_mcp_config_utf8(&path, MAX_MCP_DISCOVERY_CONFIG_BYTES)
        else {
            diagnostics.push(diagnostic("mcpSourceUnreadable", source_path));
            continue;
        };
        let candidates = parse_mcp_candidates_for_path(
            &agent.id,
            &source_path,
            &path,
            &content,
            &mut diagnostics,
        );
        for candidate in candidates {
            let existing_mcp_server_id = existing
                .iter()
                .find(|server| mcp_candidate_matches_existing(server, &candidate))
                .map(|server| server.id.clone());
            discoveries.push(McpServerDiscovery {
                discovery_id: format!(
                    "mcp:{}:{}",
                    agent.id.as_str(),
                    skills::stable_hash_hex(format!("{}:{}", source_path, candidate.display_name))
                ),
                source_agent_id: agent.id.clone(),
                source_path: source_path.clone(),
                import_key: format!("{}:{}", source_path, candidate.display_name),
                status: if existing_mcp_server_id.is_some() {
                    ResourceDiscoveryStatus::AlreadyImported
                } else {
                    ResourceDiscoveryStatus::Importable
                },
                candidate: Some(candidate),
                existing_mcp_server_id,
                diagnostics: Vec::new(),
            });
        }
    }
    McpServerDiscoveryResponse {
        discoveries,
        diagnostics,
    }
}

/// Home directories an Agent keeps its own configuration in.
///
/// Shared by the import scanner and by native export so both sides agree on
/// where an Agent's files live: a native export that wrote somewhere the
/// scanner never reads would look applied while the Agent saw nothing.
pub(crate) fn agent_native_home_roots(agent: &AgentSnapshotEntry) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for entry in configured_agent_paths(agent) {
        match entry.kind {
            ConfiguredAgentPathKind::SkillRoot | ConfiguredAgentPathKind::McpConfig => continue,
            ConfiguredAgentPathKind::AgentRoot => {}
        }
        let Some(root) = agent_home_from_config_path(&agent.id, &entry.path) else {
            continue;
        };
        push_path_unique_raw(&mut roots, &mut seen, root);
    }
    for root in fallback_agent_roots(&agent.id) {
        push_path_unique_raw(&mut roots, &mut seen, root);
    }
    roots
}

pub(crate) fn import_scan_agent_skill_roots(agent: &AgentSnapshotEntry) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for entry in configured_agent_paths(agent) {
        match entry.kind {
            ConfiguredAgentPathKind::SkillRoot => {
                push_path_unique_raw(&mut roots, &mut seen, entry.path);
                continue;
            }
            ConfiguredAgentPathKind::McpConfig => continue,
            ConfiguredAgentPathKind::AgentRoot => {}
        }
        let Some(root) = agent_home_from_config_path(&agent.id, &entry.path) else {
            continue;
        };
        push_skill_root_candidate(&mut roots, &mut seen, root);
    }
    for root in fallback_agent_roots(&agent.id) {
        push_skill_root_candidate(&mut roots, &mut seen, root);
    }
    roots
}

#[derive(Debug, Clone)]
struct ConfiguredAgentPath {
    path: PathBuf,
    kind: ConfiguredAgentPathKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfiguredAgentPathKind {
    AgentRoot,
    McpConfig,
    SkillRoot,
}

fn agent_home_from_config_path(agent_id: &AgentId, path: &Path) -> Option<PathBuf> {
    if !path.extension().is_some() {
        return Some(path.to_path_buf());
    }
    match agent_id.as_str() {
        "claude" if path.file_name().and_then(|name| name.to_str()) == Some(".claude.json") => {
            path.parent().map(|parent| parent.join(".claude"))
        }
        _ => path.parent().map(Path::to_path_buf),
    }
}

fn mcp_existing_config_paths_for_agent(agent: &AgentSnapshotEntry) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for entry in configured_agent_paths(agent) {
        if entry.kind == ConfiguredAgentPathKind::SkillRoot {
            continue;
        }
        let path = entry.path;
        if path.extension().is_some() {
            push_path_unique_raw(&mut paths, &mut seen, path);
        } else {
            push_mcp_config_candidates_for_root(&mut paths, &mut seen, &agent.id, &path);
        }
    }
    for root in fallback_agent_roots(&agent.id) {
        push_mcp_config_candidates_for_root(&mut paths, &mut seen, &agent.id, &root);
    }
    if agent.id.as_str() == "claude"
        && let Some(home) = dirs::home_dir()
    {
        push_path_unique_raw(&mut paths, &mut seen, home.join(".claude.json"));
    }
    paths
        .into_iter()
        .filter(|path| {
            fs::metadata(path)
                .map(|metadata| metadata.is_file())
                .unwrap_or(false)
        })
        .collect()
}

fn configured_agent_paths(agent: &AgentSnapshotEntry) -> Vec<ConfiguredAgentPath> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for path in &agent.native_config_paths {
        push_non_empty_path(
            &mut paths,
            &mut seen,
            path,
            ConfiguredAgentPathKind::AgentRoot,
        );
    }
    for key in [
        "CODEX_HOME",
        "AGENTS_HOME",
        "CLAUDE_HOME",
        "OPENCODE_HOME",
        "OPENCODE_CONFIG_DIR",
        "GEMINI_HOME",
        "GEMINI_CONFIG_DIR",
        "QWEN_CODE_HOME",
        "QWEN_HOME",
        "GOOSE_HOME",
        "COPILOT_HOME",
        "HERMES_HOME",
        "KIMI_CODE_HOME",
        "KIMI_HOME",
        "CLINE_HOME",
        "CODEBUDDY_HOME",
        "OPENCLAW_HOME",
        "XDG_CONFIG_HOME",
    ] {
        if let Some(value) = agent.env.get(key)
            && let Some(path) = agent_env_config_root(&agent.id, key, value)
        {
            push_path_unique(
                &mut paths,
                &mut seen,
                path,
                ConfiguredAgentPathKind::AgentRoot,
            );
        }
    }
    let dynamic_home_key = format!("{}_HOME", agent_env_prefix(agent.id.as_str()));
    if let Some(value) = agent.env.get(&dynamic_home_key)
        && let Some(path) = agent_env_config_root(&agent.id, &dynamic_home_key, value)
    {
        push_path_unique(
            &mut paths,
            &mut seen,
            path,
            ConfiguredAgentPathKind::AgentRoot,
        );
    }
    push_paths_from_json_value(&mut paths, &mut seen, &agent.params);
    paths
}

fn agent_env_config_root(agent_id: &AgentId, key: &str, value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let path = expand_home_path(value);
    if key == "XDG_CONFIG_HOME" {
        Some(path.join(xdg_agent_config_dir_name(agent_id.as_str())))
    } else {
        Some(path)
    }
}

fn xdg_agent_config_dir_name(agent_id: &str) -> &str {
    match agent_id {
        "copilot" => "github-copilot",
        "qwen-code" => "qwen",
        other => other,
    }
}

fn push_paths_from_json_value(
    paths: &mut Vec<ConfiguredAgentPath>,
    seen: &mut HashSet<String>,
    value: &serde_json::Value,
) {
    let Some(object) = value.as_object() else {
        return;
    };
    for key in [
        "agentDir",
        "agentDirectory",
        "configDir",
        "configDirectory",
        "homeDir",
        "homeDirectory",
        "nativeConfigPath",
        "nativeConfigDir",
    ] {
        if let Some(value) = object.get(key) {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::AgentRoot);
        }
    }
    for key in [
        "agentDirs",
        "configDirs",
        "homeDirs",
        "nativeConfigPaths",
        "nativeConfigDirs",
    ] {
        if let Some(value) = object.get(key) {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::AgentRoot);
        }
    }
    for key in ["mcpConfigPath", "mcpConfigDir"] {
        if let Some(value) = object.get(key) {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::McpConfig);
        }
    }
    for key in ["mcpConfigPaths", "mcpConfigDirs"] {
        if let Some(value) = object.get(key) {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::McpConfig);
        }
    }
    for key in ["skillsDir", "skillDir", "skillsPath", "skillPath"] {
        if let Some(value) = object.get(key) {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::SkillRoot);
        }
    }
    for key in ["skillsDirs", "skillDirs", "skillsPaths", "skillPaths"] {
        if let Some(value) = object.get(key) {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::SkillRoot);
        }
    }
    for key in ["paths", "directories"] {
        if let Some(value) = object.get(key) {
            push_paths_from_nested_json(paths, seen, value);
        }
    }
}

fn push_paths_from_nested_json(
    paths: &mut Vec<ConfiguredAgentPath>,
    seen: &mut HashSet<String>,
    value: &serde_json::Value,
) {
    match value {
        serde_json::Value::Array(values) => {
            for value in values {
                push_path_value(paths, seen, value, ConfiguredAgentPathKind::AgentRoot);
            }
        }
        serde_json::Value::Object(object) => {
            for value in object.values() {
                match value {
                    serde_json::Value::Array(_) | serde_json::Value::String(_) => {
                        push_path_value(paths, seen, value, ConfiguredAgentPathKind::AgentRoot);
                    }
                    serde_json::Value::Object(_) => push_paths_from_nested_json(paths, seen, value),
                    _ => {}
                }
            }
        }
        serde_json::Value::String(_) => {
            push_path_value(paths, seen, value, ConfiguredAgentPathKind::AgentRoot);
        }
        _ => {}
    }
}

fn push_path_value(
    paths: &mut Vec<ConfiguredAgentPath>,
    seen: &mut HashSet<String>,
    value: &serde_json::Value,
    kind: ConfiguredAgentPathKind,
) {
    match value {
        serde_json::Value::String(value) => push_non_empty_path(paths, seen, value, kind),
        serde_json::Value::Array(values) => {
            for value in values {
                push_path_value(paths, seen, value, kind);
            }
        }
        _ => {}
    }
}

fn push_non_empty_path(
    paths: &mut Vec<ConfiguredAgentPath>,
    seen: &mut HashSet<String>,
    value: &str,
    kind: ConfiguredAgentPathKind,
) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    push_path_unique(paths, seen, expand_home_path(value), kind);
}

fn expand_home_path(value: &str) -> PathBuf {
    if value == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    } else if let Some(rest) = value.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(value)
}

fn push_path_unique(
    paths: &mut Vec<ConfiguredAgentPath>,
    seen: &mut HashSet<String>,
    path: PathBuf,
    kind: ConfiguredAgentPathKind,
) {
    let key = comparable_path_key(&path);
    if seen.insert(key) {
        paths.push(ConfiguredAgentPath { path, kind });
    }
}

fn push_path_unique_raw(paths: &mut Vec<PathBuf>, seen: &mut HashSet<String>, path: PathBuf) {
    let key = comparable_path_key(&path);
    if seen.insert(key) {
        paths.push(path);
    }
}

fn push_skill_root_candidate(roots: &mut Vec<PathBuf>, seen: &mut HashSet<String>, root: PathBuf) {
    let skill_root = if root.file_name().and_then(|name| name.to_str()) == Some("skills") {
        root
    } else {
        root.join("skills")
    };
    push_path_unique_raw(roots, seen, skill_root);
}

fn fallback_agent_roots(agent_id: &AgentId) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let Some(home) = dirs::home_dir() else {
        return roots;
    };
    match agent_id.as_str() {
        "codex" => {
            roots.push(
                env::var_os("CODEX_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".codex")),
            );
        }
        "claude" => {
            roots.push(home.join(".claude"));
        }
        "gemini" => {
            roots.push(
                non_empty_env_path("GEMINI_HOME")
                    .or_else(|| non_empty_env_path("GEMINI_CONFIG_DIR"))
                    .unwrap_or_else(|| home.join(".gemini")),
            );
        }
        "opencode" => {
            roots.push(
                non_empty_env_path("OPENCODE_HOME")
                    .or_else(|| non_empty_env_path("OPENCODE_CONFIG_DIR"))
                    .or_else(|| {
                        non_empty_env_path("XDG_CONFIG_HOME").map(|path| path.join("opencode"))
                    })
                    .unwrap_or_else(|| home.join(".config").join("opencode")),
            );
        }
        "qwen-code" | "qwen" => {
            roots.push(
                non_empty_env_path("QWEN_CODE_HOME")
                    .or_else(|| non_empty_env_path("QWEN_HOME"))
                    .unwrap_or_else(|| home.join(".qwen")),
            );
        }
        "goose" => {
            roots.push(
                non_empty_env_path("GOOSE_HOME")
                    .or_else(|| {
                        non_empty_env_path("XDG_CONFIG_HOME").map(|path| path.join("goose"))
                    })
                    .unwrap_or_else(|| home.join(".config").join("goose")),
            );
            roots.push(home.join(".goose"));
        }
        "copilot" => {
            roots.push(
                non_empty_env_path("COPILOT_HOME")
                    .or_else(|| {
                        non_empty_env_path("XDG_CONFIG_HOME")
                            .map(|path| path.join("github-copilot"))
                    })
                    .unwrap_or_else(|| home.join(".config").join("github-copilot")),
            );
            roots.push(home.join(".copilot"));
        }
        "hermes" => {
            roots.push(non_empty_env_path("HERMES_HOME").unwrap_or_else(|| home.join(".hermes")));
        }
        "jcode" => {
            roots.push(non_empty_env_path("JCODE_HOME").unwrap_or_else(|| home.join(".jcode")));
        }
        "kimi-code" | "kimi" => {
            roots.push(
                non_empty_env_path("KIMI_CODE_HOME")
                    .or_else(|| non_empty_env_path("KIMI_HOME"))
                    .unwrap_or_else(|| home.join(".kimi-code")),
            );
        }
        "cline" => {
            roots.push(
                non_empty_env_path("CLINE_HOME")
                    .or_else(|| {
                        non_empty_env_path("XDG_CONFIG_HOME").map(|path| path.join("cline"))
                    })
                    .unwrap_or_else(|| home.join(".cline")),
            );
        }
        "codebuddy" => {
            roots.push(
                non_empty_env_path("CODEBUDDY_HOME").unwrap_or_else(|| home.join(".codebuddy")),
            );
        }
        "openclaw" => {
            roots.push(
                non_empty_env_path("OPENCLAW_HOME")
                    .or_else(|| {
                        non_empty_env_path("XDG_CONFIG_HOME").map(|path| path.join("openclaw"))
                    })
                    .unwrap_or_else(|| home.join(".config").join("openclaw")),
            );
        }
        "qoder" => {
            roots.push(
                non_empty_env_path("QODER_CONFIG_DIR").unwrap_or_else(|| home.join(".qoder")),
            );
        }
        "qoder-cn" => {
            roots.push(
                non_empty_env_path("QODERCN_CONFIG_DIR").unwrap_or_else(|| home.join(".qoder-cn")),
            );
        }
        "trae" => {
            roots.push(non_empty_env_path("TRAE_HOME").unwrap_or_else(|| home.join(".trae")));
            if let Some(cli_home) = non_empty_env_path("TRAECLI_HOME") {
                roots.push(cli_home);
            }
        }
        "omp" => {
            roots.push(
                non_empty_env_path("OMP_CONFIG_DIR")
                    .or_else(|| non_empty_env_path("XDG_CONFIG_HOME").map(|path| path.join("omp")))
                    .unwrap_or_else(|| home.join(".config").join("omp")),
            );
            roots.push(home.join(".omp"));
        }
        "kimchi" => {
            roots.push(
                non_empty_env_path("KIMCHI_CODING_AGENT_DIR")
                    .unwrap_or_else(|| home.join(".config").join("kimchi").join("harness")),
            );
        }
        "muse-code" => {
            roots.push(
                non_empty_env_path("XDG_CONFIG_HOME")
                    .map(|path| path.join("muse"))
                    .unwrap_or_else(|| home.join(".config").join("muse")),
            );
        }
        "sigit" => {
            roots.push(
                non_empty_env_path("XDG_CONFIG_HOME")
                    .map(|path| path.join("sigit"))
                    .unwrap_or_else(|| home.join(".config").join("sigit")),
            );
        }
        "openhands" => {
            roots.push(
                non_empty_env_path("OPENHANDS_HOME").unwrap_or_else(|| home.join(".openhands")),
            );
        }
        "cagent" => {
            roots.push(
                non_empty_env_path("XDG_CONFIG_HOME")
                    .map(|path| path.join("cagent"))
                    .unwrap_or_else(|| home.join(".config").join("cagent")),
            );
        }
        "blackbox" => {
            roots.push(home.join(".blackbox"));
            roots.push(home.join(".blackbox-cli-v2"));
        }
        "gitlab-duo" => {
            roots.push(
                non_empty_env_path("XDG_CONFIG_HOME")
                    .map(|path| path.join("gitlab-duo"))
                    .unwrap_or_else(|| home.join(".config").join("gitlab-duo")),
            );
        }
        "kiro" => {
            roots.push(home.join(".kiro"));
        }
        "factory-droid" => {
            roots.push(home.join(".factory"));
        }
        "auggie" => {
            roots.push(home.join(".augment"));
        }
        "mistral-vibe" => {
            roots.push(non_empty_env_path("VIBE_HOME").unwrap_or_else(|| home.join(".vibe")));
        }
        "crush" => {
            roots.push(
                non_empty_env_path("XDG_CONFIG_HOME")
                    .map(|path| path.join("crush"))
                    .unwrap_or_else(|| home.join(".config").join("crush")),
            );
        }
        "aider" => {
            roots.push(home.join(".aider"));
        }
        _ => {
            roots.push(
                non_empty_env_path(&format!("{}_HOME", agent_env_prefix(agent_id.as_str())))
                    .unwrap_or_else(|| home.join(format!(".{}", agent_id.as_str()))),
            );
            roots.push(
                non_empty_env_path("XDG_CONFIG_HOME")
                    .map(|path| path.join(agent_id.as_str()))
                    .unwrap_or_else(|| home.join(".config").join(agent_id.as_str())),
            );
        }
    }
    roots
}

fn agent_env_prefix(agent_id: &str) -> String {
    agent_id
        .chars()
        .map(|ch| if ch == '-' { '_' } else { ch })
        .collect::<String>()
        .to_ascii_uppercase()
}

fn push_mcp_config_candidates_for_root(
    paths: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    agent_id: &AgentId,
    root: &Path,
) {
    let file_names: &[&str] = match agent_id.as_str() {
        "codex" => &["config.toml", "mcp.json"],
        "claude" => &["settings.json", "claude.json", "mcp.json"],
        "gemini" => &["settings.json", "mcp.json", "config.json"],
        "opencode" => &["opencode.json", "config.json", "mcp.json", "settings.json"],
        "qwen-code" | "qwen" => &["settings.json", "config.json", "mcp.json"],
        "goose" => &[
            "config.yaml",
            "config.yml",
            "settings.json",
            "config.json",
            "mcp.json",
        ],
        "copilot" => &["settings.json", "config.json", "mcp.json"],
        "hermes" => &["config.yaml", "config.yml", "settings.json", "config.json"],
        "jcode" => &["config.toml", "mcp.json"],
        "kimi-code" | "kimi" => &["mcp.json", "settings.json", "config.json"],
        "cline" => &[
            "cline_mcp_settings.json",
            "settings.json",
            "config.json",
            "mcp.json",
        ],
        "codebuddy" => &["settings.json", "config.json", "mcp.json"],
        "openclaw" => &["openclaw.json", "config.json", "settings.json", "mcp.json"],
        _ => &[
            "config.toml",
            "settings.toml",
            "mcp.json",
            "settings.json",
            "config.json",
            "config.yaml",
            "config.yml",
        ],
    };
    for file_name in file_names {
        push_path_unique_raw(paths, seen, root.join(file_name));
    }
}

fn parse_mcp_candidates_for_path(
    agent_id: &AgentId,
    source_path: &str,
    path: &Path,
    content: &str,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> Vec<McpServerCreateRequest> {
    match path.extension().and_then(|value| value.to_str()) {
        Some("toml") => parse_toml_mcp_candidates(agent_id, source_path, content, diagnostics),
        Some("yaml") | Some("yml") => {
            parse_yaml_mcp_candidates(agent_id, source_path, content, diagnostics)
        }
        _ => parse_json_mcp_candidates(agent_id, source_path, content, diagnostics),
    }
}

fn parse_json_mcp_candidates(
    agent_id: &AgentId,
    source_path: &str,
    content: &str,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> Vec<McpServerCreateRequest> {
    let value = match serde_json::from_str::<serde_json::Value>(content) {
        Ok(value) => value,
        Err(error) => {
            diagnostics.push(diagnostic(
                "mcpJsonParseFailed",
                format!("{source_path}: {error}"),
            ));
            return Vec::new();
        }
    };
    let servers = mcp_servers_json_objects(&value);
    if servers.is_empty() {
        diagnostics.push(diagnostic("mcpJsonServersMissing", source_path.to_string()));
        return Vec::new();
    }
    servers
        .iter()
        .flat_map(|servers| servers.iter())
        .filter_map(|(name, config)| mcp_candidate_from_value(agent_id, name, config))
        .collect()
}

fn mcp_servers_json_objects(
    value: &serde_json::Value,
) -> Vec<&serde_json::Map<String, serde_json::Value>> {
    let mut objects = Vec::new();
    let mut saw_container = false;
    for key in ["mcpServers", "mcp_servers", "servers"] {
        if let Some(container) = value.get(key) {
            saw_container = true;
            if let Some(object) = container.as_object() {
                objects.push(object);
            }
        }
    }
    if let Some(container) = value.get("mcp") {
        saw_container = true;
        if let Some(object) = container.as_object() {
            if let Some(servers) = object.get("servers").and_then(serde_json::Value::as_object) {
                objects.push(servers);
            } else {
                objects.push(object);
            }
        }
    }
    if objects.is_empty()
        && !saw_container
        && let Some(object) = value.as_object()
    {
        objects.push(object);
    }
    objects
}

fn parse_toml_mcp_candidates(
    agent_id: &AgentId,
    source_path: &str,
    content: &str,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> Vec<McpServerCreateRequest> {
    let value = match content.parse::<toml::Value>() {
        Ok(value) => value,
        Err(error) => {
            diagnostics.push(diagnostic(
                "mcpTomlParseFailed",
                format!("{source_path}: {error}"),
            ));
            return Vec::new();
        }
    };
    let tables = mcp_servers_toml_tables(&value);
    if tables.is_empty() {
        diagnostics.push(diagnostic("mcpTomlServersMissing", source_path.to_string()));
        return Vec::new();
    }
    tables
        .iter()
        .flat_map(|table| table.iter())
        .filter_map(|(name, config)| {
            let value = toml_value_to_json(config);
            mcp_candidate_from_value(agent_id, name, &value)
        })
        .collect()
}

fn toml_value_to_json(value: &toml::Value) -> serde_json::Value {
    match value {
        toml::Value::String(value) => serde_json::Value::String(value.clone()),
        toml::Value::Integer(value) => serde_json::Value::Number((*value).into()),
        toml::Value::Float(value) => serde_json::Number::from_f64(*value)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        toml::Value::Boolean(value) => serde_json::Value::Bool(*value),
        toml::Value::Datetime(value) => serde_json::Value::String(value.to_string()),
        toml::Value::Array(values) => {
            serde_json::Value::Array(values.iter().map(toml_value_to_json).collect())
        }
        toml::Value::Table(table) => serde_json::Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.clone(), toml_value_to_json(value)))
                .collect(),
        ),
    }
}

fn mcp_servers_toml_tables(value: &toml::Value) -> Vec<&toml::value::Table> {
    let mut tables = Vec::new();
    if let Some(table) = value.get("mcp_servers").and_then(toml::Value::as_table) {
        tables.push(table);
    }
    if let Some(table) = value.get("mcpServers").and_then(toml::Value::as_table) {
        tables.push(table);
    }
    if let Some(mcp_table) = value.get("mcp").and_then(toml::Value::as_table) {
        if let Some(servers_table) = mcp_table.get("servers").and_then(toml::Value::as_table) {
            tables.push(servers_table);
        } else {
            tables.push(mcp_table);
        }
    }
    tables
}

fn parse_yaml_mcp_candidates(
    agent_id: &AgentId,
    source_path: &str,
    content: &str,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> Vec<McpServerCreateRequest> {
    let value = match serde_yaml::from_str::<serde_yaml::Value>(content) {
        Ok(value) => match serde_json::to_value(value) {
            Ok(value) => value,
            Err(error) => {
                diagnostics.push(diagnostic(
                    "mcpYamlConvertFailed",
                    format!("{source_path}: {error}"),
                ));
                return Vec::new();
            }
        },
        Err(error) => {
            diagnostics.push(diagnostic(
                "mcpYamlParseFailed",
                format!("{source_path}: {error}"),
            ));
            return Vec::new();
        }
    };
    let servers = mcp_servers_json_objects(&value);
    if servers.is_empty() {
        diagnostics.push(diagnostic("mcpYamlServersMissing", source_path.to_string()));
        return Vec::new();
    }
    servers
        .iter()
        .flat_map(|servers| servers.iter())
        .filter_map(|(name, config)| mcp_candidate_from_value(agent_id, name, config))
        .collect()
}

fn mcp_candidate_from_value(
    agent_id: &AgentId,
    name: &str,
    value: &serde_json::Value,
) -> Option<McpServerCreateRequest> {
    let object = value.as_object()?;
    let (command, args) = command_and_args_fields(object);
    let url = string_field(object, &["url", "endpoint", "httpUrl", "http_url"]);
    let transport_kind = mcp_transport_kind(object, command.is_some(), url.is_some())?;
    Some(McpServerCreateRequest {
        display_name: string_field(object, &["name", "displayName"])
            .unwrap_or_else(|| name.to_string()),
        transport_kind,
        status: vibex_core::McpServerStatus::Enabled,
        scope_kind: vibex_core::McpServerScopeKind::User,
        project_id: None,
        workspace_id: None,
        command,
        args,
        // Values that carry credentials stay out of the database: they are
        // imported as secret references instead, and resolved at forwarding
        // time from the configured backend.
        env: non_secret_entries(object, &["env", "environment"])
            .into_iter()
            .map(|(name, value)| McpServerEnvEntry { name, value })
            .collect(),
        url,
        headers: non_secret_entries(object, HEADER_CONFIG_KEYS)
            .into_iter()
            .map(|(name, value)| McpServerHeaderEntry { name, value })
            .collect(),
        description: Some(format!(
            "Imported from existing {} MCP config",
            agent_id.as_str()
        )),
        tags: vec!["imported".to_string(), agent_id.as_str().to_string()],
        secret_references: header_secret_references(object),
        provider_matrix: Vec::new(),
    })
}

fn mcp_transport_kind(
    object: &serde_json::Map<String, serde_json::Value>,
    has_command: bool,
    has_url: bool,
) -> Option<McpServerTransportKind> {
    match string_field(object, &["type", "transport", "transportKind"])
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("stdio") | Some("local") if has_command => Some(McpServerTransportKind::Stdio),
        Some("http") | Some("streamable_http") | Some("remote") if has_url => {
            Some(McpServerTransportKind::Http)
        }
        Some("sse") if has_url => Some(McpServerTransportKind::Sse),
        _ if has_command => Some(McpServerTransportKind::Stdio),
        _ if has_url => Some(McpServerTransportKind::Http),
        _ => None,
    }
}

fn command_and_args_fields(
    object: &serde_json::Map<String, serde_json::Value>,
) -> (Option<String>, Vec<String>) {
    let explicit_args = string_array_field(object, &["args", "arguments"]);
    let Some(command_value) = object.get("command").or_else(|| object.get("cmd")) else {
        return (None, explicit_args);
    };
    if let Some(command) = command_value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
    {
        return (Some(command), explicit_args);
    }
    let Some(command_array) = command_value.as_array() else {
        return (None, explicit_args);
    };
    let mut parts = command_array
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    let command = parts.next();
    let args = if explicit_args.is_empty() {
        parts.collect()
    } else {
        explicit_args
    };
    (command, args)
}

/// Header keys used by the native configs Vibex imports from.
const HEADER_CONFIG_KEYS: &[&str] = &["headers", "http_headers", "httpHeaders", "requestHeaders"];

/// Entries from a native config that are safe to store verbatim.
///
/// Anything that looks like a credential is skipped: those are imported as
/// secret references and resolved from the configured backend at forwarding
/// time, so the value never reaches the database.
fn non_secret_entries(
    object: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    for key in keys {
        let Some(map) = object.get(*key).and_then(serde_json::Value::as_object) else {
            continue;
        };
        for (name, value) in map {
            let name = name.trim();
            let Some(value) = value.as_str().map(str::trim) else {
                continue;
            };
            if name.is_empty()
                || name.contains('\0')
                || value.is_empty()
                || looks_like_secret_name(name)
            {
                continue;
            }
            if seen.insert(name.to_ascii_lowercase()) {
                entries.push((name.to_string(), value.to_string()));
            }
        }
    }
    entries.sort_by(|left, right| {
        left.0
            .to_ascii_lowercase()
            .cmp(&right.0.to_ascii_lowercase())
    });
    entries
}

fn looks_like_secret_name(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase();
    [
        "authorization",
        "token",
        "secret",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "api-key",
        "credential",
        "cookie",
        "session",
        "private",
        "signature",
    ]
    .iter()
    .any(|marker| normalized.contains(marker))
}

fn header_secret_references(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Vec<McpServerSecretReferenceCreateRequest> {
    let mut headers = Vec::new();
    let mut seen = HashSet::new();
    for key in HEADER_CONFIG_KEYS {
        let Some(header_object) = object.get(*key).and_then(serde_json::Value::as_object) else {
            continue;
        };
        for header_name in header_object.keys() {
            let header_name = header_name.trim();
            if header_name.is_empty() || header_name.contains('\0') {
                continue;
            }
            if seen.insert(header_name.to_ascii_lowercase()) {
                headers.push(header_name.to_string());
            }
        }
    }
    headers.sort_by_key(|header| header.to_ascii_lowercase());
    headers
        .into_iter()
        .map(|header| McpServerSecretReferenceCreateRequest {
            secret_kind: ProviderSecretKind::Header,
            backend: ProviderSecretBackend::Placeholder,
            setup_state: ProviderSecretSetupState::Missing,
            lookup_key: header.clone(),
            display_label: format!("MCP header {header}"),
            redacted_hint: "present in native config; configure in Vibex".to_string(),
            target: McpSecretTarget::Header,
        })
        .collect()
}

fn string_field(
    object: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    keys.iter()
        .find_map(|key| object.get(*key))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn string_array_field(
    object: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Vec<String> {
    keys.iter()
        .find_map(|key| object.get(*key))
        .and_then(serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn find_existing_mcp_server(
    conn: &vibex_db::DbConnection,
    candidate: &McpServerCreateRequest,
) -> VibexResult<Option<McpServer>> {
    Ok(McpServerRepository::list(conn)?
        .into_iter()
        .find(|server| mcp_candidate_matches_existing(server, candidate)))
}

/// Drops cached runtime-option evidence for Models whose projection answer
/// changed.
///
/// A successful per-Model probe is reused by model id, and that key carries no
/// part of the declaration the probe was projected from: the DeepSeek Harness
/// run options, for one, advertise the reasoning levels the Profile declared.
/// Without this, editing a Model's declared thinking depth leaves the previous
/// vocabulary on screen and the edit looks like it did nothing.
fn invalidate_changed_model_runtime_option_snapshots(
    conn: &vibex_db::DbConnection,
    provider_profile_id: &vibex_core::ProviderProfileId,
    previous: &[ProviderConfiguredModel],
    current: &[ProviderConfiguredModel],
) -> VibexResult<()> {
    for model in current {
        let Some(before) = previous.iter().find(|before| before.id == model.id) else {
            continue;
        };
        if before.wire_api == model.wire_api && before.capabilities == model.capabilities {
            continue;
        }
        ProviderModelRuntimeOptionSnapshotRepository::delete_model(
            conn,
            provider_profile_id,
            &model.id,
        )?;
    }
    Ok(())
}

fn mcp_candidate_matches_existing(server: &McpServer, candidate: &McpServerCreateRequest) -> bool {
    server.display_name == candidate.display_name
        && server.transport_kind == candidate.transport_kind
        && server.command == candidate.command
        && server.url == candidate.url
}

fn merge_mcp_secret_references(
    mut server: McpServer,
    candidate: &McpServerCreateRequest,
) -> McpServer {
    let now = unix_timestamp_ms();
    for secret in &candidate.secret_references {
        let already_present = server.secret_references.iter().any(|existing| {
            existing.target == secret.target
                && existing.lookup_key == secret.lookup_key
                && existing.secret_kind == secret.secret_kind
        });
        if already_present {
            continue;
        }
        server
            .secret_references
            .push(vibex_core::McpServerSecretReference {
                id: vibex_core::RequestId::new(),
                mcp_server_id: server.id.clone(),
                secret_kind: secret.secret_kind,
                backend: secret.backend,
                setup_state: secret.setup_state,
                lookup_key: secret.lookup_key.clone(),
                display_label: secret.display_label.clone(),
                redacted_hint: secret.redacted_hint.clone(),
                target: secret.target,
                created_at_ms: now,
                updated_at_ms: now,
            });
    }
    server
}

fn find_existing_skill_by_source_uri(
    conn: &vibex_db::DbConnection,
    source_uri: &str,
) -> VibexResult<Option<Skill>> {
    Ok(SkillRepository::list(conn)?
        .into_iter()
        .find(|skill| skill.source_uri.as_deref() == Some(source_uri)))
}

struct EffectiveAgentProgramResolution {
    resolved: ResolvedAgentProgram,
    rejected_by_version_policy: bool,
}

fn paths_refer_to_same_binary(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(canonical_left), Ok(canonical_right)) => canonical_left == canonical_right,
        _ => false,
    }
}

fn discovery_version_for_resolved_user_cli<'a>(
    resolved: &ResolvedAgentProgram,
    discovery: Option<&'a AgentDiscoveryRecord>,
) -> Option<&'a str> {
    let discovery = discovery?;
    let version = discovery
        .version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let resolved_user_path = match &resolved.origin {
        ResolvedAgentProgramOrigin::UserCli { binary_path, .. } => Some(binary_path.as_str()),
        ResolvedAgentProgramOrigin::UserCliWithManagedAdapter { cli_path, .. } => {
            Some(cli_path.as_str())
        }
        _ => None,
    }?;
    if let Some(recorded_path) = discovery.binary_path.as_deref()
        && !paths_refer_to_same_binary(recorded_path, resolved_user_path)
    {
        return None;
    }
    Some(version)
}

fn resolve_agent_program_with_discovery(
    definition: &AgentDefinition,
    agent_config: Option<&AgentConfig>,
    managed_record: Option<&AgentManagedInstallationRecord>,
    discovery: Option<&AgentDiscoveryRecord>,
) -> EffectiveAgentProgramResolution {
    let raw = resolve_agent_program(definition, agent_config, managed_record);
    let raw_was_user_backed = raw.origin.is_user_backed();
    let Some(version) = discovery_version_for_resolved_user_cli(&raw, discovery) else {
        return EffectiveAgentProgramResolution {
            resolved: raw,
            rejected_by_version_policy: false,
        };
    };
    let mut gated =
        apply_user_cli_compatibility_policy(definition, raw, Some(version), managed_record);
    let rejected_by_version_policy = raw_was_user_backed
        && matches!(gated.origin, ResolvedAgentProgramOrigin::Unavailable { .. });
    if !rejected_by_version_policy {
        match &mut gated.origin {
            ResolvedAgentProgramOrigin::UserCli {
                version: origin_version,
                ..
            } if origin_version.is_none() => {
                *origin_version = Some(version.to_string());
            }
            ResolvedAgentProgramOrigin::UserCliWithManagedAdapter { cli_version, .. }
                if cli_version.is_none() =>
            {
                *cli_version = Some(version.to_string());
            }
            _ => {}
        }
    }
    EffectiveAgentProgramResolution {
        resolved: gated,
        rejected_by_version_policy,
    }
}

fn executable_basename_matches(command: &str, candidate: &str) -> bool {
    let command_name = Path::new(command.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command.trim());
    let candidate_name = Path::new(candidate.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(candidate.trim());
    #[cfg(windows)]
    {
        if command_name.eq_ignore_ascii_case(candidate_name) {
            return true;
        }
        fn strip_win_ext(name: &str) -> &str {
            let lower = name.to_ascii_lowercase();
            for ext in [".exe", ".cmd", ".bat", ".ps1"] {
                if lower.ends_with(ext) {
                    return &name[..name.len() - ext.len()];
                }
            }
            name
        }
        strip_win_ext(command_name).eq_ignore_ascii_case(strip_win_ext(candidate_name))
    }
    #[cfg(not(windows))]
    {
        command_name.eq_ignore_ascii_case(candidate_name)
    }
}

/// Returns true when a persisted ACP Profile still points at a built-in,
/// preset, Vibex-managed, or standard user-CLI command for `definition` rather
/// than an explicit custom command override (for example a wrapper script or
/// test fixture).
fn profile_command_uses_agent_managed_or_default_runtime(
    definition: &AgentDefinition,
    agent_config: Option<&AgentConfig>,
    managed_record: Option<&AgentManagedInstallationRecord>,
    config: &AcpProviderConfig,
) -> bool {
    let cmd = config.command.trim();
    if cmd.is_empty() {
        return true;
    }
    if definition
        .command
        .as_ref()
        .is_some_and(|def_cmd| def_cmd.command.trim() == cmd)
    {
        return true;
    }
    let preset_id = agent_config
        .map(|cfg| &cfg.params)
        .unwrap_or(&definition.params)
        .get("preset")
        .and_then(serde_json::Value::as_str);
    if preset_id
        .and_then(|id| {
            bundled_acp_catalog_presets()
                .into_iter()
                .find(|preset| preset.preset_id == id)
        })
        .is_some_and(|preset| preset.default_config.command.trim() == cmd)
    {
        return true;
    }
    let managed_root = managed_record
        .and_then(|record| record.install_root.as_deref())
        .filter(|root| !root.trim().is_empty())
        .map(PathBuf::from);
    if managed_record
        .and_then(|record| record.command.as_ref())
        .is_some_and(|managed_cmd| managed_cmd.command.trim() == cmd)
    {
        return true;
    }
    if let Some(root) = managed_root.as_deref()
        && Path::new(cmd).starts_with(root)
    {
        return true;
    }
    if classify_cli_install_method(Path::new(cmd), managed_root.as_deref())
        == vibex_core::CliInstallMethod::VibexManaged
    {
        return true;
    }
    vibex_core::builtin_agent_user_acp_command_candidates(definition)
        .iter()
        .any(|candidate| {
            executable_basename_matches(cmd, &candidate.command) && config.args == candidate.args
        })
}

/// Re-applies the Agent's live `AgentProgramPreference` (`PreferUser` /
/// `PreferManaged`) and user-CLI version compatibility policy when launching
/// through a `ProviderProfile` or `ModelRoute`, while leaving explicit custom
/// command overrides untouched.
fn apply_dynamic_agent_program_to_profile_config(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
    config: &mut AcpProviderConfig,
) -> VibexResult<()> {
    let Some(definition) = agent_definition(conn, agent_id)? else {
        return Ok(());
    };
    if definition.source_kind == vibex_core::AgentSourceKind::Custom {
        return Ok(());
    }
    let agent_config = AgentConfigRepository::get(conn, agent_id)?;
    if agent_config
        .as_ref()
        .is_some_and(|cfg| cfg.program_preference == AgentProgramPreference::CustomCommand)
    {
        return Ok(());
    }
    let managed_record = AgentManagedInstallationRepository::get(conn, agent_id)?;
    if !profile_command_uses_agent_managed_or_default_runtime(
        &definition,
        agent_config.as_ref(),
        managed_record.as_ref(),
        config,
    ) {
        return Ok(());
    }
    let discovery =
        AgentDiscoveryRepository::latest_for_agent(conn, agent_id, DEFAULT_AGENT_CWD_SCOPE)?;
    let effective = resolve_agent_program_with_discovery(
        &definition,
        agent_config.as_ref(),
        managed_record.as_ref(),
        discovery.as_ref(),
    );
    if effective.rejected_by_version_policy
        && let ResolvedAgentProgramOrigin::Unavailable { reason } = &effective.resolved.origin
    {
        return Err(
            VibexError::capability("user_cli_version_incompatible", reason.clone())
                .with_diagnostic("agentId", agent_id.as_str()),
        );
    }
    if !matches!(
        effective.resolved.origin,
        ResolvedAgentProgramOrigin::Unavailable { .. }
    ) && let Some(command) = effective.resolved.command
    {
        config.command = command.command;
        config.args = command.args;
        apply_bridge_env_to_acp_config(config, &effective.resolved.extra_env);
    }
    Ok(())
}

fn apply_resolved_program_to_snapshot(
    snapshot: &mut AgentSnapshotEntry,
    definition: &AgentDefinition,
    config: Option<&AgentConfig>,
    managed_record: Option<&AgentManagedInstallationRecord>,
    discovery: Option<&AgentDiscoveryRecord>,
) {
    if let Some(record) = managed_record {
        snapshot.apply_managed_install_state(record.state.clone());
    }
    let effective =
        resolve_agent_program_with_discovery(definition, config, managed_record, discovery);
    let resolved = effective.resolved;
    snapshot.program_preference = resolved.preference;
    if let Some(command) = resolved.command {
        snapshot.command = Some(command);
    }
    if effective.rejected_by_version_policy {
        snapshot.runtime_status = AgentRuntimeStatus::Unavailable;
        if let ResolvedAgentProgramOrigin::Unavailable { reason } = &resolved.origin {
            snapshot
                .diagnostics
                .retain(|entry| entry.key != "userCliCompatibility");
            snapshot.diagnostics.push(ProviderBindingMetadata {
                key: "userCliCompatibility".to_string(),
                value: reason.clone(),
            });
        }
    } else if snapshot.added
        && matches!(
            resolved.origin,
            ResolvedAgentProgramOrigin::UserCli { .. }
                | ResolvedAgentProgramOrigin::UserCliWithManagedAdapter { .. }
                | ResolvedAgentProgramOrigin::ManagedCopy { .. }
        )
    {
        snapshot.installed = true;
        snapshot.install_status = AgentInstallStatus::Installed;
    }
    snapshot.resolved_origin = Some(resolved.origin);
}

fn apply_bridge_env_to_acp_config(
    config: &mut AcpProviderConfig,
    extra_env: &std::collections::BTreeMap<String, String>,
) {
    // Clear managed bridge override keys before re-applying so switching away
    // from `UserCliWithManagedAdapter` (for example to `PreferManaged`) drops
    // stale `CLAUDE_CODE_EXECUTABLE` and `CODEX_PATH` bindings cleanly.
    config.env.retain(|reference| {
        !matches!(
            reference.key.trim(),
            "CLAUDE_CODE_EXECUTABLE" | "CODEX_PATH"
        )
    });
    for (key, value) in extra_env {
        config
            .env
            .retain(|reference| reference.key.trim() != key.as_str());
        config.env.push(AcpProviderEnvReference {
            key: key.clone(),
            source: AcpProviderEnvSource::Literal,
            value: Some(value.clone()),
            secret_lookup_key: None,
            redacted_hint: "Resolved user CLI executable path".to_string(),
        });
    }
}

fn apply_live_managed_install_progress(
    snapshot: &mut AgentSnapshotEntry,
    progress: AgentManagedInstallProgress,
) {
    snapshot.managed_install.progress = Some(progress);
    if !matches!(
        snapshot.managed_install.status,
        AgentManagedInstallStatus::Installing | AgentManagedInstallStatus::Upgrading
    ) {
        snapshot.managed_install.status = if snapshot.managed_install.has_usable_installation() {
            AgentManagedInstallStatus::Upgrading
        } else {
            AgentManagedInstallStatus::Installing
        };
    }
}

fn build_agent_snapshots(
    definitions: Vec<AgentDefinition>,
    configs: Vec<AgentConfig>,
    discoveries: HashMap<AgentId, AgentDiscoveryRecord>,
    managed_installations: &HashMap<AgentId, AgentManagedInstallationRecord>,
) -> Vec<AgentSnapshotEntry> {
    let configs_by_id = configs
        .iter()
        .map(|config| (config.agent_id.clone(), config))
        .collect::<HashMap<_, _>>();
    let mut snapshots = definitions
        .iter()
        .map(|definition| {
            let config = configs_by_id.get(&definition.id).copied();
            let discovery = discoveries.get(&definition.id);
            let mut snapshot = AgentSnapshotEntry::from_definition(definition, config, discovery);
            apply_resolved_program_to_snapshot(
                &mut snapshot,
                definition,
                config,
                managed_installations.get(&definition.id),
                discovery,
            );
            snapshot
        })
        .collect::<Vec<_>>();
    snapshots.sort_by(|left, right| {
        left.order_index
            .cmp(&right.order_index)
            .then_with(|| left.label.cmp(&right.label))
    });
    snapshots
}

fn refresh_changed_agent_discoveries(
    conn: &vibex_db::DbConnection,
    snapshots: &[AgentSnapshotEntry],
    discoveries: &mut HashMap<AgentId, AgentDiscoveryRecord>,
) -> VibexResult<()> {
    for snapshot in snapshots {
        let existing = discoveries.get(&snapshot.id);
        let mut discovery = low_cost_agent_discovery(snapshot, DEFAULT_AGENT_CWD_SCOPE);
        preserve_cached_agent_version(existing, &mut discovery);
        if agent_discovery_changed(existing, &discovery) {
            AgentDiscoveryRepository::insert(conn, &discovery)?;
            discoveries.insert(discovery.agent_id.clone(), discovery);
        }
    }
    Ok(())
}

fn preserve_cached_agent_version(
    existing: Option<&AgentDiscoveryRecord>,
    candidate: &mut AgentDiscoveryRecord,
) {
    let Some(existing) = existing else {
        return;
    };
    if candidate.version.is_none()
        && candidate.install_status == AgentInstallStatus::Installed
        && candidate.binary_path == existing.binary_path
    {
        candidate.version.clone_from(&existing.version);
    }
}

fn agent_discovery_changed(
    existing: Option<&AgentDiscoveryRecord>,
    candidate: &AgentDiscoveryRecord,
) -> bool {
    let Some(existing) = existing else {
        return true;
    };
    existing.install_status == AgentInstallStatus::Unknown
        || existing.config_status == AgentConfigStatus::Unknown
        || existing.runtime_status == AgentRuntimeStatus::Unknown
        || existing.install_status != candidate.install_status
        || existing.config_status != candidate.config_status
        || existing.runtime_status != candidate.runtime_status
        || existing.binary_path != candidate.binary_path
        || existing.version != candidate.version
        || existing.native_config_paths != candidate.native_config_paths
        || existing.models != candidate.models
        || existing.modes != candidate.modes
}

fn low_cost_agent_discovery(
    snapshot: &AgentSnapshotEntry,
    cwd_scope: &str,
) -> AgentDiscoveryRecord {
    let now = unix_timestamp_ms();
    if !snapshot.added {
        return AgentDiscoveryRecord {
            discovery_record_id: format!("agent_discovery_{}_{}", snapshot.id, now),
            agent_id: snapshot.id.clone(),
            cwd_scope: cwd_scope.to_string(),
            install_status: AgentInstallStatus::Disabled,
            config_status: AgentConfigStatus::Disabled,
            runtime_status: AgentRuntimeStatus::Disabled,
            binary_path: None,
            version: None,
            native_config_paths: Vec::new(),
            models: Vec::new(),
            modes: snapshot.modes.clone(),
            diagnostics: vec![ProviderBindingMetadata {
                key: "probe".to_string(),
                value: "removed agents are not probed".to_string(),
            }],
            discovered_at_ms: now,
        };
    }

    let runtime_binary = snapshot
        .command
        .as_ref()
        .and_then(|command| resolve_binary_path(&command.command));
    let agent_binary = resolve_agent_cli_binary(snapshot, runtime_binary.as_deref());
    let install_status = if agent_binary.is_some() {
        AgentInstallStatus::Installed
    } else {
        AgentInstallStatus::Missing
    };
    let native_config_paths = native_config_paths_for_agent(&snapshot.id);
    let config_status =
        if !native_config_paths.is_empty() || install_status == AgentInstallStatus::Installed {
            AgentConfigStatus::Configured
        } else {
            AgentConfigStatus::NeedsConfiguration
        };
    let runtime_status = if !snapshot.enabled {
        AgentRuntimeStatus::Disabled
    } else if runtime_binary.is_some() {
        AgentRuntimeStatus::Ready
    } else {
        AgentRuntimeStatus::Unavailable
    };
    let mut diagnostics = Vec::new();
    diagnostics.push(ProviderBindingMetadata {
        key: "probe".to_string(),
        value: "low_cost_no_runtime_spawn".to_string(),
    });
    if let Some(path) = agent_binary.as_deref() {
        diagnostics.push(ProviderBindingMetadata {
            key: "binaryPath".to_string(),
            value: path.to_string(),
        });
    }
    if let Some(path) = runtime_binary.as_deref()
        && agent_binary.as_deref() != Some(path)
    {
        diagnostics.push(ProviderBindingMetadata {
            key: "runtimeBinaryPath".to_string(),
            value: path.to_string(),
        });
    } else if runtime_binary.is_none() && agent_binary.is_some() {
        diagnostics.push(ProviderBindingMetadata {
            key: "runtime".to_string(),
            value: "acp_runtime_command_missing".to_string(),
        });
    }

    AgentDiscoveryRecord {
        discovery_record_id: format!("agent_discovery_{}_{}", snapshot.id, now),
        agent_id: snapshot.id.clone(),
        cwd_scope: cwd_scope.to_string(),
        install_status,
        config_status,
        runtime_status,
        binary_path: agent_binary,
        version: None,
        native_config_paths,
        models: Vec::new(),
        modes: snapshot.modes.clone(),
        diagnostics,
        discovered_at_ms: now,
    }
}

/// Explicit Config Center refreshes may identify a trusted PATH-launched Agent
/// CLI without starting its ACP runtime or creating a session. Ordinary list
/// and cached-discovery paths never call this helper.
fn probe_explicit_agent_version(
    snapshot: &AgentSnapshotEntry,
    discovery: &mut AgentDiscoveryRecord,
) {
    if discovery.install_status != AgentInstallStatus::Installed {
        return;
    }
    let Some(trusted_binary_names) = trusted_version_probe_binary_names(snapshot.id.as_str())
    else {
        return;
    };
    let Some(binary_path) = discovery.binary_path.as_deref() else {
        return;
    };
    let trusted = Path::new(binary_path)
        .file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            trusted_binary_names
                .iter()
                .any(|trusted| name.eq_ignore_ascii_case(trusted))
        });
    if !trusted {
        discovery.diagnostics.push(ProviderBindingMetadata {
            key: "versionProbe".to_string(),
            value: "agent_version_probe_command_untrusted".to_string(),
        });
        return;
    }
    match probe_cli_version(Path::new(binary_path)) {
        Ok(version) => {
            discovery.version = Some(version.clone());
            discovery.diagnostics.push(ProviderBindingMetadata {
                key: "version".to_string(),
                value: version,
            });
        }
        Err(code) => discovery.diagnostics.push(ProviderBindingMetadata {
            key: "versionProbe".to_string(),
            value: code.to_string(),
        }),
    }
}

/// Copilot is deliberately absent: the npm package is a SEA bootstrapper that
/// resolves its payload from `~/.cache/copilot/pkg/<version>`, so a `--version`
/// probe reports the cached payload's version rather than the installed
/// package's. A managed install records the authoritative npm version instead.
fn trusted_version_probe_binary_names(agent_id: &str) -> Option<&'static [&'static str]> {
    match agent_id {
        "claude" => Some(&["claude"]),
        "gemini" => Some(&["gemini"]),
        "opencode" => Some(&["opencode"]),
        "codewhale" => Some(&["codewhale"]),
        "crow-cli" => Some(&["crow-cli"]),
        "goose" => Some(&["goose"]),
        "grok" => Some(&["grok"]),
        "hermes" => Some(&["hermes"]),
        "jcode" => Some(&["jcode"]),
        "kilo" => Some(&["kilo"]),
        "kimi" => Some(&["kimi"]),
        "mistral-vibe" => Some(&["vibe-acp"]),
        "poolside" => Some(&["pool"]),
        "stakpak" => Some(&["stakpak"]),
        "vtcode" => Some(&["vtcode"]),
        "autohand" => Some(&["autohand"]),
        "bob" => Some(&["bob"]),
        "cortex-code" => Some(&["cortex"]),
        "gitlab-duo" => Some(&["duo", "gitlab-duo"]),
        "harn" => Some(&["harn"]),
        "kimchi" => Some(&["kimchi"]),
        "muse-code" => Some(&["muse"]),
        "sigit" => Some(&["sigit"]),
        "trae" => Some(&["traecli", "traex"]),
        "qoder" => Some(&["qodercli", "qoder"]),
        "qoder-cn" => Some(&["qoderclicn", "qodercn"]),
        "kiro" => Some(&["kiro-cli"]),
        "junie" => Some(&["junie"]),
        "auggie" => Some(&["auggie"]),
        "omp" => Some(&["omp"]),
        "openhands" => Some(&["openhands"]),
        "cagent" => Some(&["cagent", "docker-agent"]),
        "blackbox" => Some(&["blackbox"]),
        "openclaw" => Some(&["openclaw"]),
        "command-code" => Some(&["cmd", "command-code", "commandcode"]),
        "autodev" => Some(&["autodev", "xiuper"]),
        "crush" => Some(&["crush", "crush-acp"]),
        "aider" => Some(&["aider"]),
        _ => None,
    }
}

const CLI_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CLI_VERSION_PROBE_OUTPUT_BYTES: usize = 64 * 1024;
const AGENT_VERSION_CACHE_TTL_MS: i64 = 5 * 60 * 1_000;

fn agent_version_cache_is_fresh(discovery: &AgentDiscoveryRecord, now_ms: i64) -> bool {
    discovery.version.is_some()
        && discovery.install_status == AgentInstallStatus::Installed
        && discovery.discovered_at_ms <= now_ms
        && now_ms.saturating_sub(discovery.discovered_at_ms) < AGENT_VERSION_CACHE_TTL_MS
}

fn build_cli_version_probe_command(binary_path: &Path) -> Command {
    let mut command = Command::new(binary_path);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    let sanitized_by_appdir = cfg!(target_os = "linux")
        && env::var_os("APPDIR")
            .map(PathBuf::from)
            .is_some_and(|dir| dir.is_absolute());
    if !sanitized_by_appdir && env::var_os("APPIMAGE").is_some() {
        for key in ["APPDIR", "APPIMAGE", "OWD", "LD_LIBRARY_PATH"] {
            command.env_remove(key);
        }
    }
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn drain_bounded_probe_pipe<R: std::io::Read>(mut pipe: R, max_bytes: usize) -> Vec<u8> {
    use std::io::Read as _;

    let mut captured = Vec::new();
    let _ = pipe
        .by_ref()
        .take(max_bytes as u64)
        .read_to_end(&mut captured);
    if captured.len() < max_bytes {
        return captured;
    }
    if parse_cli_version(&captured).is_some() {
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        return captured;
    }
    // Keep a bounded rolling tail (<= max_bytes) while draining any remaining
    // bytes so a CLI wrapper that emits >64 KiB of banner noise before printing
    // its version neither deadlocks on a full pipe nor triggers EPIPE.
    let keep_tail = max_bytes / 2;
    let mut chunk = [0u8; 4096];
    loop {
        let to_read = chunk.len().min(max_bytes.max(1));
        match pipe.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(read) => {
                if captured.len().saturating_add(read) > max_bytes {
                    if parse_cli_version(&captured).is_some() {
                        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
                        break;
                    }
                    let target_len = keep_tail.min(max_bytes.saturating_sub(read));
                    let drop_len = captured.len().saturating_sub(target_len);
                    captured.drain(..drop_len);
                }
                captured.extend_from_slice(&chunk[..read]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    captured
}

fn spawn_bounded_probe_pipe_reader<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    pipe.map(|pipe| {
        std::thread::spawn(move || {
            drain_bounded_probe_pipe(pipe, MAX_CLI_VERSION_PROBE_OUTPUT_BYTES)
        })
    })
}

fn join_probe_pipe_reader(handle: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

fn probe_cli_version(binary_path: &Path) -> Result<String, &'static str> {
    use command_group::CommandGroup as _;

    let mut command = build_cli_version_probe_command(binary_path);
    let mut group = command.group();
    #[cfg(windows)]
    {
        group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW);
    }
    let mut child = group
        .spawn()
        .map_err(|_| "agent_version_probe_spawn_failed")?;
    let stdout_reader = spawn_bounded_probe_pipe_reader(child.inner().stdout.take());
    let stderr_reader = spawn_bounded_probe_pipe_reader(child.inner().stderr.take());
    let deadline = Instant::now() + CLI_VERSION_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = join_probe_pipe_reader(stdout_reader);
                let stderr = join_probe_pipe_reader(stderr_reader);
                if !status.success() {
                    return Err("agent_version_probe_exit_failed");
                }
                return parse_cli_version(&stdout)
                    .or_else(|| parse_cli_version(&stderr))
                    .ok_or("agent_version_probe_output_invalid");
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = join_probe_pipe_reader(stdout_reader);
                let _ = join_probe_pipe_reader(stderr_reader);
                return Err("agent_version_probe_timeout");
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = join_probe_pipe_reader(stdout_reader);
                let _ = join_probe_pipe_reader(stderr_reader);
                return Err("agent_version_probe_wait_failed");
            }
        }
    }
}

fn parse_cli_version(output: &[u8]) -> Option<String> {
    String::from_utf8_lossy(output)
        .split_whitespace()
        .map(|token| {
            token.trim_matches(|character: char| {
                !(character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+'))
            })
        })
        .map(|token| token.strip_prefix('v').unwrap_or(token))
        .find(|token| Version::parse(token).is_ok())
        .map(ToString::to_string)
}

fn resolve_agent_cli_binary(
    snapshot: &AgentSnapshotEntry,
    runtime_binary: Option<&str>,
) -> Option<String> {
    let native_commands: &[&str] = match snapshot.id.as_str() {
        "claude" => &["claude"],
        "codex" => &["codex"],
        "antigravity" => &["agy", "antigravity"],
        _ => &[],
    };
    native_commands
        .iter()
        .find_map(|command| resolve_binary_path(command))
        .or_else(|| runtime_binary.map(ToString::to_string))
}

/// Resolves an Agent command through the same PATH, login-shell, and
/// runtime-manager search used by Provider discovery.
pub fn resolve_binary_path(command: &str) -> Option<String> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    let allow_gui_bundle = has_path_separator(command);
    binary_path_candidates(command)
        .into_iter()
        .find(|candidate| {
            executable_file_exists(candidate)
                && (allow_gui_bundle || !is_macos_gui_app_binary(candidate))
        })
        .map(|candidate| candidate.to_string_lossy().to_string())
}

fn binary_path_candidates(command: &str) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    if has_path_separator(command) {
        push_executable_candidate_variants(&mut candidates, &mut seen, PathBuf::from(command));
        return candidates;
    }
    push_path_binary_candidates(&mut candidates, &mut seen, command);
    program_resolution::push_extended_user_binary_candidates(
        &mut candidates,
        &mut seen,
        command,
        push_executable_candidate_variants,
    );
    push_env_manager_binary_candidates(&mut candidates, &mut seen, command);
    push_home_manager_binary_candidates(&mut candidates, &mut seen, command);
    push_fixed_binary_candidates(&mut candidates, &mut seen, command);
    push_windows_binary_candidates(&mut candidates, &mut seen, command);
    candidates
}

fn has_path_separator(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}

fn push_path_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
) {
    let Some(path_var) = env::var_os("PATH") else {
        return;
    };
    for dir in env::split_paths(&path_var).filter(|dir| !dir.as_os_str().is_empty()) {
        push_executable_candidate_variants(candidates, seen, dir.join(command));
    }
}

fn push_env_manager_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
) {
    for (env_key, suffix) in [
        ("NPM_CONFIG_PREFIX", &["bin"][..]),
        ("VOLTA_HOME", &["bin"][..]),
        ("ASDF_DATA_DIR", &["shims"][..]),
        ("MISE_DATA_DIR", &["shims"][..]),
        ("PNPM_HOME", &[][..]),
    ] {
        let Some(mut candidate) = non_empty_env_path(env_key) else {
            continue;
        };
        for component in suffix {
            candidate.push(component);
        }
        candidate.push(command);
        push_executable_candidate_variants(candidates, seen, candidate);
    }

    if let Some(nvm_dir) = non_empty_env_path("NVM_DIR") {
        push_versioned_binary_candidates(
            candidates,
            seen,
            nvm_dir.join("versions").join("node"),
            &["bin"],
            command,
        );
    }
    if let Some(fnm_dir) = non_empty_env_path("FNM_DIR") {
        push_versioned_binary_candidates(
            candidates,
            seen,
            fnm_dir.join("node-versions"),
            &["installation", "bin"],
            command,
        );
    }
}

fn push_home_manager_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    for prefix in [
        &[".nvm", "current", "bin"][..],
        &[".volta", "bin"][..],
        &[".asdf", "shims"][..],
        &[".local", "share", "mise", "shims"][..],
        &[".config", "mise", "shims"][..],
        &[".local", "bin"][..],
        &[".bun", "bin"][..],
        &[".npm-global", "bin"][..],
        &[".npm-packages", "bin"][..],
        &[".local", "share", "pnpm"][..],
        &["Library", "pnpm"][..],
    ] {
        let mut candidate = home.clone();
        for component in prefix {
            candidate.push(component);
        }
        candidate.push(command);
        push_executable_candidate_variants(candidates, seen, candidate);
    }

    push_versioned_binary_candidates(
        candidates,
        seen,
        home.join(".nvm").join("versions").join("node"),
        &["bin"],
        command,
    );
    push_versioned_binary_candidates(
        candidates,
        seen,
        home.join(".local")
            .join("share")
            .join("fnm")
            .join("node-versions"),
        &["installation", "bin"],
        command,
    );
    push_versioned_binary_candidates(
        candidates,
        seen,
        home.join("Library")
            .join("Application Support")
            .join("fnm")
            .join("node-versions"),
        &["installation", "bin"],
        command,
    );
}

fn push_versioned_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    versions_dir: PathBuf,
    suffix: &[&str],
    command: &str,
) {
    let Ok(entries) = fs::read_dir(versions_dir) else {
        return;
    };
    let mut discovered = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .map(|entry| {
            let mut candidate = entry.path();
            for component in suffix {
                candidate.push(component);
            }
            candidate.push(command);
            candidate
        })
        .collect::<Vec<_>>();
    discovered.sort_by(|left, right| right.cmp(left));
    for candidate in discovered {
        push_executable_candidate_variants(candidates, seen, candidate);
    }
}

fn push_fixed_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
) {
    #[cfg(not(windows))]
    {
        for prefix in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "/usr/bin",
            "/bin",
        ] {
            push_executable_candidate_variants(candidates, seen, Path::new(prefix).join(command));
        }
    }
    #[cfg(windows)]
    {
        let _ = (candidates, seen, command);
    }
}

fn push_windows_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
) {
    #[cfg(windows)]
    {
        if let Some(appdata) = non_empty_env_path("APPDATA") {
            push_executable_candidate_variants(candidates, seen, appdata.join("npm").join(command));
        }
        if let Some(local_appdata) = non_empty_env_path("LOCALAPPDATA") {
            push_winget_binary_candidates(candidates, seen, command, &local_appdata);
            if command.eq_ignore_ascii_case("codex") {
                push_codex_microsoft_store_candidates(candidates, seen, &local_appdata);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (candidates, seen, command);
    }
}

#[cfg(windows)]
fn push_winget_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
    local_appdata: &Path,
) {
    let package_root = local_appdata
        .join("Microsoft")
        .join("WinGet")
        .join("Packages");
    let Ok(entries) = fs::read_dir(package_root) else {
        return;
    };
    let mut package_dirs = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    package_dirs.sort();
    for package_dir in package_dirs {
        push_executable_candidate_variants(candidates, seen, package_dir.join(command));
    }
}

#[cfg(windows)]
fn push_codex_microsoft_store_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    local_appdata: &Path,
) {
    let package_root = local_appdata.join("Packages");
    let Ok(entries) = fs::read_dir(package_root) else {
        return;
    };
    let mut codex_packages = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("OpenAI.Codex_")
        })
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    codex_packages.sort();
    for package in codex_packages {
        push_executable_candidate_variants(
            candidates,
            seen,
            package
                .join("LocalCache")
                .join("Local")
                .join("OpenAI")
                .join("Codex")
                .join("bin")
                .join("codex.exe"),
        );
    }
}

fn push_executable_candidate_variants(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    candidate: PathBuf,
) {
    for variant in executable_candidate_variants(candidate) {
        let key = comparable_path_key(&variant);
        if seen.insert(key) {
            candidates.push(variant);
        }
    }
}

fn executable_candidate_variants(candidate: PathBuf) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        if candidate.extension().is_some() {
            return vec![candidate];
        }
        // Windows cannot start a file without an extension. npm, pnpm and
        // others put an extensionless shell script for Git Bash next to the
        // real `.cmd`/`.exe`, so the bare name is never a candidate here.
        let mut variants = Vec::new();
        let base = candidate.to_string_lossy();
        for extension in windows_executable_extensions() {
            variants.push(PathBuf::from(format!("{base}{extension}")));
        }
        variants
    }
    #[cfg(not(windows))]
    {
        vec![candidate]
    }
}

#[cfg(windows)]
fn windows_executable_extensions() -> Vec<String> {
    let mut extensions = Vec::new();
    if let Some(pathext) = env::var_os("PATHEXT") {
        for extension in pathext.to_string_lossy().split(';') {
            let extension = extension.trim();
            if extension.is_empty() {
                continue;
            }
            let extension = extension.to_ascii_lowercase();
            let extension = if extension.starts_with('.') {
                extension
            } else {
                format!(".{extension}")
            };
            if !extensions
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&extension))
            {
                extensions.push(extension);
            }
        }
    }
    for extension in [".exe", ".cmd", ".bat", ".com"] {
        if !extensions
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(extension))
        {
            extensions.push(extension.to_string());
        }
    }
    extensions
}

fn comparable_path_key(path: &Path) -> String {
    #[cfg(windows)]
    {
        let mut key = path.to_string_lossy().to_string();
        key = key.replace('\\', "/");
        key.make_ascii_lowercase();
        key
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().to_string()
    }
}

fn executable_file_exists(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn native_config_paths_for_agent(agent_id: &AgentId) -> Vec<String> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let home = dirs::home_dir();
    match agent_id.as_str() {
        "codex" => {
            if let Some(codex_home) = non_empty_env_path("CODEX_HOME")
                .or_else(|| home.as_ref().map(|home| home.join(".codex")))
            {
                for file_name in ["auth.json", "config.toml", "models_cache.json", "mcp.json"] {
                    push_existing_path(&mut paths, &mut seen, codex_home.join(file_name));
                }
            }
        }
        "claude" => {
            if let Some(home) = home.as_ref() {
                let claude_home = home.join(".claude");
                for path in [
                    claude_home.join("settings.json"),
                    claude_home.join("claude.json"),
                    claude_home.join("mcp.json"),
                    home.join(".claude.json"),
                ] {
                    push_existing_path(&mut paths, &mut seen, path);
                }
            }
        }
        "opencode" => {
            if let Some(config_dir) = non_empty_env_path("XDG_CONFIG_HOME")
                .map(|path| path.join("opencode"))
                .or_else(|| {
                    home.as_ref()
                        .map(|home| home.join(".config").join("opencode"))
                })
            {
                for file_name in ["opencode.json", ".env"] {
                    push_existing_path(&mut paths, &mut seen, config_dir.join(file_name));
                }
            }
            let data_dir = non_empty_env_path("XDG_DATA_HOME")
                .map(|path| path.join("opencode"))
                .or_else(|| {
                    home.as_ref()
                        .map(|home| home.join(".local").join("share").join("opencode"))
                });
            if let Some(db_path) = non_empty_env_path("OPENCODE_DB") {
                let db_path = if db_path.is_absolute() {
                    db_path
                } else if let Some(data_dir) = data_dir.as_ref() {
                    data_dir.join(db_path)
                } else {
                    db_path
                };
                push_existing_path(&mut paths, &mut seen, db_path);
            }
            if let Some(data_dir) = data_dir {
                push_existing_path(&mut paths, &mut seen, data_dir.join("opencode.db"));
            }
        }
        _ => {}
    }
    paths
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).and_then(|value| {
        if value.is_empty() {
            None
        } else {
            Some(PathBuf::from(value))
        }
    })
}

fn push_existing_path(paths: &mut Vec<String>, seen: &mut HashSet<String>, path: PathBuf) {
    if fs::metadata(&path).is_ok() {
        let key = comparable_path_key(&path);
        if seen.insert(key) {
            paths.push(path.to_string_lossy().to_string());
        }
    }
}

fn bundled_acp_catalog_presets() -> Vec<AcpProviderCatalogPreset> {
    let mut presets = vec![
        opencode_acp_preset(),
        claude_acp_preset(),
        codex_acp_preset(),
        zcode_acp_preset(),
    ];
    presets.extend(
        acp_agent_catalog_entries()
            .iter()
            .map(generic_acp_catalog_preset),
    );
    presets
}

/// Feature tokens granted to bundled ACP presets. They project onto
/// `ProviderCapabilities` via `acp_capabilities_from_config`; the generic ACP
/// runtime supports all of them for any conforming ACP CLI.
fn default_acp_preset_features() -> Vec<String> {
    [
        "agent_messages",
        "streaming",
        "tool_calls",
        "permission_requests",
        "reasoning",
        "plan",
        "interrupt",
        "slash_commands",
        "skills",
        "image_input",
        "file_attachments",
        "session_persistence",
        // Stdio MCP forwarding is mandatory for every conforming ACP agent, so
        // the preset grants it by default. Agents that reject forwarded
        // servers opt out through `without_mcp_server_support()` in the
        // catalog, and HTTP/SSE entries stay gated on the agent's advertised
        // `mcpCapabilities` at session open.
        "mcp_servers",
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect()
}

fn acp_catalog_preset(
    preset_id: &str,
    display_name: &str,
    description: &str,
    command: &str,
    args: &[&str],
    tags: &[&str],
) -> AcpProviderCatalogPreset {
    AcpProviderCatalogPreset {
        preset_id: preset_id.to_string(),
        display_name: display_name.to_string(),
        description: description.to_string(),
        default_config: AcpProviderConfig {
            command: command.to_string(),
            args: args.iter().map(ToString::to_string).collect(),
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: default_acp_preset_features(),
            disabled_tools: Vec::new(),
        },
        tags: tags.iter().map(ToString::to_string).collect(),
        editable: true,
    }
}

fn generic_acp_catalog_preset(entry: &AcpAgentCatalogEntry) -> AcpProviderCatalogPreset {
    let (command, args) = entry
        .command
        .split_first()
        .expect("bundled ACP Agent commands are non-empty");
    let mut preset = acp_catalog_preset(
        entry.preset_id,
        entry.label,
        entry.description,
        command,
        args,
        &["local", "acp", entry.id],
    );
    preset.default_config.env = entry
        .env
        .iter()
        .map(|(key, value)| AcpProviderEnvReference {
            key: (*key).to_string(),
            source: AcpProviderEnvSource::Literal,
            value: Some((*value).to_string()),
            secret_lookup_key: None,
            redacted_hint: "bundled catalog value".to_string(),
        })
        .collect();
    if entry.supports_mcp_servers == Some(false) {
        preset
            .default_config
            .features
            .retain(|feature| !matches!(feature.as_str(), "mcp" | "mcp_servers"));
    }
    if matches!(entry.id, "antigravity" | "kimi") {
        // Both Agents route shell tools through ACP terminal/* callbacks and
        // expose a first-class ACP terminal login method (Antigravity 1.5.x
        // `antigravity acp --login` and Kimi terminal login).
        preset.default_config.terminal_tools = true;
        preset.default_config.terminal_auth = true;
    }
    preset
}

fn opencode_acp_preset() -> AcpProviderCatalogPreset {
    AcpProviderCatalogPreset {
        preset_id: OPENCODE_PRESET_ID.to_string(),
        display_name: "OpenCode ACP".to_string(),
        description:
            "Command-based OpenCode ACP provider profile. Validation does not start opencode."
                .to_string(),
        default_config: AcpProviderConfig {
            command: "/usr/bin/opencode".to_string(),
            args: vec!["acp".to_string()],
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: Vec::new(),
            modes: vec!["default".to_string()],
            features: default_acp_preset_features(),
            disabled_tools: Vec::new(),
        },
        tags: vec![
            "local".to_string(),
            "acp".to_string(),
            "opencode".to_string(),
        ],
        editable: true,
    }
}

fn claude_acp_preset() -> AcpProviderCatalogPreset {
    let mut preset = acp_catalog_preset(
        "claude-agent-acp",
        "Claude Code (ACP)",
        "Claude Code through the fixed @agentclientprotocol/claude-agent-acp@0.120.1 Adapter managed by the Compatibility Registry.",
        "claude-agent-acp",
        &[],
        &["local", "acp", "claude"],
    );
    // Session modes the pinned adapter advertises whenever the CLI settings
    // leave them enabled; gated modes (bypassPermissions, and `auto` when
    // `disableAutoMode` is set) are discovered live by the runtime option
    // catalog probe instead of being promised here. `auto` keeps the same id
    // through 0.120.1, and the bridge still clamps it per-model.
    preset.default_config.modes = ["default", "acceptEdits", "plan", "auto"]
        .into_iter()
        .map(ToString::to_string)
        .collect();
    preset
}

fn codex_acp_preset() -> AcpProviderCatalogPreset {
    let mut preset = acp_catalog_preset(
        "codex-acp",
        "Codex (ACP)",
        "Codex through the fixed @agentclientprotocol/codex-acp@2.18.0 Adapter managed by the Compatibility Registry.",
        "codex-acp",
        &[],
        &["local", "acp", "codex"],
    );
    preset.default_config.modes = ["read-only", "agent", "agent-full-access"]
        .into_iter()
        .map(ToString::to_string)
        .collect();
    preset
}

fn zcode_acp_preset() -> AcpProviderCatalogPreset {
    acp_catalog_preset(
        "zcode-acp-server",
        "ZCode (ACP)",
        "ZCode through the fixed zcode-acp-server@0.120.0 Adapter managed by the Compatibility Registry.",
        "zcode-acp-server",
        &[],
        &["local", "acp", "zcode"],
    )
}

fn resolve_acp_create_config(
    preset_id: Option<&str>,
    config: Option<AcpProviderConfig>,
) -> VibexResult<AcpProviderConfig> {
    if let Some(preset_id) = preset_id {
        let preset = bundled_acp_catalog_presets()
            .into_iter()
            .find(|preset| preset.preset_id == preset_id)
            .ok_or_else(|| {
                VibexError::validation("acp_preset_not_found", "ACP catalog preset was not found")
                    .with_diagnostic("presetId", preset_id)
            })?;
        return Ok(config.unwrap_or(preset.default_config));
    }
    config.ok_or_else(|| {
        VibexError::validation(
            "acp_config_missing",
            "custom ACP profile creation requires typed ACP configuration",
        )
    })
}

fn apply_agent_auth_secret_writes(
    writes: &[(String, String)],
) -> VibexResult<Vec<(String, Option<String>)>> {
    let mut applied = Vec::with_capacity(writes.len());
    for (lookup_key, value) in writes {
        let previous = match secrets::resolve_provider_secret_reference(
            ProviderSecretBackend::OsKeychain,
            ProviderSecretSetupState::Available,
            lookup_key,
        ) {
            Ok(previous) => previous,
            Err(error) => {
                return Err(agent_auth_secret_rollback_error(error, &applied));
            }
        };
        if let Err(error) = secrets::store_provider_secret(lookup_key, value) {
            return Err(agent_auth_secret_rollback_error(error, &applied));
        }
        applied.push((lookup_key.clone(), previous));
    }
    Ok(applied)
}

fn agent_auth_secret_rollback_error(
    error: VibexError,
    applied: &[(String, Option<String>)],
) -> VibexError {
    let failures = rollback_agent_auth_secret_writes(applied);
    if failures == 0 {
        error
    } else {
        error.with_diagnostic("keychainRollbackFailures", failures.to_string())
    }
}

fn rollback_agent_auth_secret_writes(applied: &[(String, Option<String>)]) -> usize {
    applied
        .iter()
        .rev()
        .filter(|(lookup_key, previous)| {
            let result = match previous {
                Some(previous) => secrets::store_provider_secret(lookup_key, previous),
                None => secrets::delete_provider_secret(lookup_key),
            };
            result.is_err()
        })
        .count()
}

fn inherit_agent_acp_runtime_options(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
    options: Option<ProviderOptions>,
) -> VibexResult<ProviderOptions> {
    let options = options.unwrap_or_else(ProviderOptions::empty);
    if acp_config_from_options(&options)?.is_some() {
        return Ok(options);
    }

    let mut runtime_config = None;
    for profile in ProviderProfileRepository::list_by_agent(conn, agent_id, true)? {
        if profile.kind != ProviderKind::Acp {
            continue;
        }
        if let Some(config) = acp_config_from_options(&profile.provider_options)? {
            runtime_config = Some(config);
            break;
        }
    }
    let runtime_config = match runtime_config {
        Some(config) => config,
        None => default_acp_runtime_config_for_agent(conn, agent_id)?,
    };
    merge_acp_runtime_options(options, runtime_config)
}

fn without_internal_profile_role(mut options: ProviderOptions) -> ProviderOptions {
    options
        .entries
        .retain(|entry| entry.key.trim() != INTERNAL_PROFILE_ROLE_OPTION_KEY);
    options
}

fn default_acp_runtime_config_for_agent(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
) -> VibexResult<AcpProviderConfig> {
    let definition = agent_definition(conn, agent_id)?.ok_or_else(|| {
        VibexError::validation("agent_not_found", "Agent was not found")
            .with_diagnostic("agentId", agent_id.as_str())
    })?;
    let agent_config = AgentConfigRepository::get(conn, agent_id)?;
    let managed_record = AgentManagedInstallationRepository::get(conn, agent_id)?;
    let discovery =
        AgentDiscoveryRepository::latest_for_agent(conn, agent_id, DEFAULT_AGENT_CWD_SCOPE)?;
    let effective = resolve_agent_program_with_discovery(
        &definition,
        agent_config.as_ref(),
        managed_record.as_ref(),
        discovery.as_ref(),
    );
    if effective.rejected_by_version_policy
        && let ResolvedAgentProgramOrigin::Unavailable { reason } = &effective.resolved.origin
    {
        return Err(
            VibexError::capability("user_cli_version_incompatible", reason.clone())
                .with_diagnostic("agentId", agent_id.as_str()),
        );
    }
    let resolved = effective.resolved;
    let preset_id = agent_config
        .as_ref()
        .map(|config| &config.params)
        .unwrap_or(&definition.params)
        .get("preset")
        .and_then(serde_json::Value::as_str);
    let mut config = preset_id
        .and_then(|preset_id| {
            bundled_acp_catalog_presets()
                .into_iter()
                .find(|preset| preset.preset_id == preset_id)
        })
        .map(|preset| preset.default_config)
        .unwrap_or_else(|| AcpProviderConfig {
            command: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: default_acp_preset_features(),
            disabled_tools: Vec::new(),
        });
    if let Some(command) = resolved
        .command
        .as_ref()
        .or_else(|| {
            agent_config
                .as_ref()
                .and_then(|agent| agent.command.as_ref())
        })
        .or(definition.command.as_ref())
    {
        config.command = command.command.clone();
        config.args = command.args.clone();
    }
    apply_bridge_env_to_acp_config(&mut config, &resolved.extra_env);
    let agent_env = agent_config
        .as_ref()
        .map(|agent| &agent.env)
        .unwrap_or(&definition.env);
    for (key, value) in agent_env {
        config
            .env
            .retain(|reference| reference.key.trim() != key.as_str());
        config.env.push(AcpProviderEnvReference {
            key: key.clone(),
            source: AcpProviderEnvSource::Literal,
            value: Some(value.clone()),
            secret_lookup_key: None,
            redacted_hint: "Agent configuration value".to_string(),
        });
    }
    validate_acp_config(&config).map_err(|error| {
        error
            .with_diagnostic("agentId", agent_id.as_str())
            .with_recovery_hint(
                "Configure a valid ACP command for this Agent before adding model provider profiles.",
            )
    })?;
    Ok(config)
}

fn merge_acp_runtime_options(
    mut options: ProviderOptions,
    config: AcpProviderConfig,
) -> VibexResult<ProviderOptions> {
    validate_provider_option_keys(&options)?;
    options
        .entries
        .retain(|entry| entry.key.trim() != ACP_CONFIG_OPTION_KEY);
    let encoded = acp_config_to_options(&config)?
        .entries
        .into_iter()
        .next()
        .expect("typed ACP options always contain the ACP config entry");
    options.entries.push(encoded);
    validate_acp_profile_options(Some(&options))?;
    Ok(options)
}

fn with_acp_configured_models(
    options: ProviderOptions,
    models: Vec<String>,
) -> VibexResult<ProviderOptions> {
    let mut config = acp_config_from_options(&options)?.ok_or_else(|| {
        VibexError::validation(
            "acp_config_missing",
            "ACP model provider profile is missing its inherited runtime configuration",
        )
    })?;
    config.models = models;
    merge_acp_runtime_options(options, config)
}

fn configured_acp_model_ids(
    configured_models: &[ProviderConfiguredModel],
    default_model: Option<&str>,
) -> Vec<String> {
    let mut models = Vec::new();
    for model in configured_models.iter().filter(|model| model.enabled) {
        let model = model.id.trim();
        if !model.is_empty() && !models.iter().any(|existing| existing == model) {
            models.push(model.to_string());
        }
    }
    if models.is_empty()
        && let Some(model) = default_model
            .map(str::trim)
            .filter(|model| !model.is_empty())
    {
        models.push(model.to_string());
    }
    models
}

pub fn acp_config_to_options(config: &AcpProviderConfig) -> VibexResult<ProviderOptions> {
    validate_acp_config(config)?;
    let encoded = serde_json::to_string(config).map_err(|error| {
        VibexError::validation(
            "acp_config_encode_failed",
            "ACP provider config could not be encoded",
        )
        .with_diagnostic("serde", error.to_string())
    })?;
    Ok(ProviderOptions {
        schema_version: 1,
        entries: vec![option_entry(ACP_CONFIG_OPTION_KEY, encoded)],
    })
}

pub fn acp_config_from_options(
    options: &ProviderOptions,
) -> VibexResult<Option<AcpProviderConfig>> {
    validate_provider_option_keys(options)?;
    let Some(entry) = options
        .entries
        .iter()
        .find(|entry| entry.key == ACP_CONFIG_OPTION_KEY)
    else {
        return Ok(None);
    };
    let config = serde_json::from_str::<AcpProviderConfig>(&entry.value).map_err(|error| {
        VibexError::validation(
            "acp_config_decode_failed",
            "ACP provider config could not be decoded",
        )
        .with_diagnostic("serde", error.to_string())
    })?;
    validate_acp_config(&config)?;
    Ok(Some(config))
}

pub fn codex_runtime_config_from_profile(
    profile: &ProviderProfile,
    model_override: Option<String>,
) -> VibexResult<CodexProviderRuntimeConfig> {
    if agent_model_provider_kind(&profile.agent_id) != ProviderKind::Codex {
        return Err(VibexError::validation(
            "codex_profile_kind_mismatch",
            "Codex runtime config requires a Codex Agent provider profile",
        )
        .with_diagnostic("providerProfileId", profile.id.as_str())
        .with_diagnostic("providerKind", profile.kind.to_string()));
    }
    let provider_config_toml = provider_runtime_option_value(
        &profile.provider_options,
        CODEX_MODEL_PROVIDER_CONFIG_TOML_OPTION_KEY,
    )?;
    let explicit_model_provider_id = provider_runtime_option_value(
        &profile.provider_options,
        CODEX_MODEL_PROVIDER_ID_OPTION_KEY,
    )?;
    let native_model_provider_id = if explicit_model_provider_id.is_none() {
        provider_runtime_option_value(
            &profile.provider_options,
            CODEX_NATIVE_MODEL_PROVIDER_OPTION_KEY,
        )?
    } else {
        None
    };
    let model_provider_id = explicit_model_provider_id
        .or(native_model_provider_id)
        .or_else(|| profile.account_alias.clone())
        .map(|value| sanitize_codex_model_provider_id(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "vibex".to_string());

    let provider_config_toml_keys = provider_config_toml
        .as_deref()
        .map(codex_provider_toml_keys)
        .unwrap_or_default();
    let api_key_env_key =
        provider_runtime_option_value(&profile.provider_options, CODEX_API_KEY_ENV_OPTION_KEY)?
            .or_else(|| {
                provider_config_toml
                    .as_deref()
                    .and_then(codex_provider_toml_env_key)
            })
            .unwrap_or_else(|| "OPENAI_API_KEY".to_string());
    let wire_api =
        provider_runtime_option_value(&profile.provider_options, "wireApi")?.or_else(|| {
            provider_config_toml
                .as_deref()
                .and_then(codex_provider_toml_wire_api)
        });
    if let Some(wire_api) = wire_api.as_deref() {
        validate_codex_wire_api(wire_api)?;
    }
    let api_key = secrets::preferred_api_key_reference(&profile.secrets, &api_key_env_key)
        .map(secrets::resolve_provider_secret)
        .transpose()?
        .flatten();

    let model = model_override
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .or_else(|| profile.default_model.clone());

    Ok(CodexProviderRuntimeConfig {
        model,
        model_provider_id,
        provider_config_toml,
        provider_config_toml_keys,
        base_url: profile.base_url.clone(),
        wire_api,
        api_key_env_key,
        api_key,
    })
}

/// The wire protocols `agent_id` can speak, from its projection descriptors.
///
/// An empty answer means no descriptor is registered for the Agent, which
/// callers read as "unknown, do not narrow": a shared record may be created
/// before any Agent claims it.
fn agent_supported_wire_protocols(agent_id: &AgentId) -> VibexResult<Vec<String>> {
    let registry = vibex_core::AgentProviderProjectionRegistry::builtin()?;
    Ok(registry
        .descriptors_for_agent(agent_id)
        .flat_map(|descriptor| descriptor.model_interfaces.iter())
        .map(|interface| interface.wire_protocol_id.clone())
        .collect())
}

fn validate_agent_model_interfaces(
    agent_id: &AgentId,
    models: &[ProviderConfiguredModel],
    options: Option<&ProviderOptions>,
) -> VibexResult<()> {
    let supported_protocols = agent_supported_wire_protocols(agent_id)?;
    if !supported_protocols.is_empty() {
        for model in models {
            if let Some(wire_api) = model.wire_api
                && !supported_protocols
                    .iter()
                    .any(|protocol| protocol == wire_api.wire_protocol_id())
            {
                return Err(unsupported_model_interface(
                    agent_id,
                    wire_api.wire_protocol_id(),
                ));
            }
        }
    }

    if agent_id.as_str() == "codex"
        && let Some(options) = options
    {
        if let Some(wire_api) = provider_runtime_option_value(options, "wireApi")? {
            validate_codex_wire_api(&wire_api)?;
        }
        if let Some(fragment) =
            provider_runtime_option_value(options, CODEX_MODEL_PROVIDER_CONFIG_TOML_OPTION_KEY)?
            && let Some(wire_api) = codex_provider_toml_wire_api(&fragment)
        {
            validate_codex_wire_api(&wire_api)?;
        }
    }
    Ok(())
}

fn validate_codex_wire_api(value: &str) -> VibexResult<()> {
    let normalized = value.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    if matches!(normalized.as_str(), "responses" | "openai_responses") {
        return Ok(());
    }
    Err(unsupported_model_interface(
        &AgentId::parse("codex")?,
        value,
    ))
}

fn unsupported_model_interface(agent_id: &AgentId, wire_api: &str) -> VibexError {
    VibexError::validation(
        "agent_model_interface_unsupported",
        "model interface is not supported by the selected Agent projection descriptor",
    )
    .with_diagnostic("agentId", agent_id.as_str())
    .with_diagnostic("wireProtocolId", wire_api)
}

pub fn provider_option_value(options: &ProviderOptions, key: &str) -> Option<String> {
    options
        .entries
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| entry.value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn provider_runtime_option_value(
    options: &ProviderOptions,
    key: &str,
) -> VibexResult<Option<String>> {
    let mut resolved: Option<String> = None;
    for entry in options
        .entries
        .iter()
        .filter(|entry| entry.key.trim() == key)
    {
        let value = entry.value.trim().to_string();
        if value.is_empty() {
            continue;
        }
        if let Some(existing) = resolved.as_ref() {
            if existing != &value {
                return Err(VibexError::validation(
                    "provider_option_key_conflict",
                    "provider option key has conflicting runtime values",
                )
                .with_diagnostic("key", key));
            }
            continue;
        }
        resolved = Some(value);
    }
    Ok(resolved)
}

fn codex_provider_toml_env_key(toml_fragment: &str) -> Option<String> {
    codex_provider_toml_string(toml_fragment, "env_key")
}

fn codex_provider_toml_wire_api(toml_fragment: &str) -> Option<String> {
    codex_provider_toml_string(toml_fragment, "wire_api")
}

fn codex_provider_toml_string(toml_fragment: &str, key: &str) -> Option<String> {
    toml_fragment
        .parse::<toml::Value>()
        .ok()
        .and_then(|value| {
            value
                .get(key)
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .map(str::to_string)
        })
        .filter(|value| !value.is_empty())
}

fn codex_provider_toml_keys(toml_fragment: &str) -> Vec<String> {
    toml_fragment
        .parse::<toml::Value>()
        .ok()
        .and_then(|value| {
            value
                .as_table()
                .map(|table| table.keys().cloned().collect::<Vec<_>>())
        })
        .unwrap_or_default()
}

fn sanitize_codex_model_provider_id(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    sanitized.trim_matches('-').chars().take(80).collect()
}

fn validate_acp_profile_options(options: Option<&ProviderOptions>) -> VibexResult<()> {
    let options = options.ok_or_else(|| {
        VibexError::validation(
            "acp_config_missing",
            "ACP provider profiles require typed ACP configuration",
        )
    })?;
    if acp_config_from_options(options)?.is_none() {
        return Err(VibexError::validation(
            "acp_config_missing",
            "ACP provider profiles require typed ACP configuration",
        ));
    }
    Ok(())
}

fn validate_provider_option_keys(options: &ProviderOptions) -> VibexResult<()> {
    let mut keys = HashSet::new();
    for entry in &options.entries {
        let key = entry.key.trim();
        if key.is_empty() {
            return Err(VibexError::validation(
                "provider_option_key_empty",
                "provider option keys must not be empty",
            ));
        }
        if !keys.insert(key.to_string()) {
            return Err(VibexError::validation(
                "provider_option_key_duplicate",
                "provider option keys must be unique",
            )
            .with_diagnostic("key", key));
        }
    }
    Ok(())
}

fn validate_acp_config(config: &AcpProviderConfig) -> VibexResult<()> {
    if config.command.trim().is_empty() {
        return Err(VibexError::validation(
            "acp_command_empty",
            "ACP provider command must not be empty",
        ));
    }
    validate_no_control_chars("acp_command_invalid", "command", &config.command)?;
    validate_string_list("args", &config.args, true)?;
    validate_acp_env(&config.env)?;
    if let Some(cwd_template) = config.cwd_template.as_deref() {
        validate_acp_cwd_template(cwd_template)?;
    }
    validate_string_list("models", &config.models, false)?;
    validate_string_list("modes", &config.modes, false)?;
    validate_string_list("features", &config.features, false)?;
    validate_string_list("disabledTools", &config.disabled_tools, false)?;
    Ok(())
}

fn validate_no_control_chars(code: &str, field: &str, value: &str) -> VibexResult<()> {
    if value.contains('\0') || value.contains('\n') || value.contains('\r') {
        return Err(VibexError::validation(
            code,
            "ACP provider config fields must not contain control characters",
        )
        .with_diagnostic("field", field));
    }
    Ok(())
}

fn validate_string_list(field: &str, values: &[String], allow_duplicates: bool) -> VibexResult<()> {
    let mut seen = HashSet::new();
    for value in values {
        if value.trim().is_empty() {
            return Err(VibexError::validation(
                "acp_list_value_empty",
                "ACP provider list values must not be empty",
            )
            .with_diagnostic("field", field));
        }
        validate_no_control_chars("acp_list_value_invalid", field, value)?;
        if !allow_duplicates && !seen.insert(value.trim().to_string()) {
            return Err(VibexError::validation(
                "acp_list_value_duplicate",
                "ACP provider list values must be unique",
            )
            .with_diagnostic("field", field)
            .with_diagnostic("value", value.trim()));
        }
    }
    Ok(())
}

fn validate_acp_env(env: &[AcpProviderEnvReference]) -> VibexResult<()> {
    let mut keys = HashSet::new();
    for reference in env {
        let key = reference.key.trim();
        if !is_valid_env_key(key) {
            return Err(VibexError::validation(
                "acp_env_key_invalid",
                "ACP environment keys must use shell environment variable syntax",
            )
            .with_diagnostic("key", key));
        }
        if !keys.insert(key.to_string()) {
            return Err(VibexError::validation(
                "acp_env_key_duplicate",
                "ACP environment keys must be unique",
            )
            .with_diagnostic("key", key));
        }
        validate_no_control_chars("acp_env_key_invalid", "env.key", key)?;
        validate_acp_env_reference(reference)?;
    }
    Ok(())
}

fn validate_acp_env_reference(reference: &AcpProviderEnvReference) -> VibexResult<()> {
    match reference.source {
        AcpProviderEnvSource::ProcessEnvironment => {
            if reference.value.is_some() || reference.secret_lookup_key.is_some() {
                return Err(VibexError::validation(
                    "acp_env_reference_invalid",
                    "process environment references must not carry literal or secret values",
                )
                .with_diagnostic("key", reference.key.trim()));
            }
        }
        AcpProviderEnvSource::SecretReference => {
            let lookup_key = reference.secret_lookup_key.as_deref().unwrap_or("").trim();
            if lookup_key.is_empty()
                || lookup_key.contains(['\0', '\n', '\r'])
                || reference.value.is_some()
            {
                return Err(VibexError::validation(
                    "acp_env_secret_reference_invalid",
                    "secret ACP environment references require a lookup key and no literal value",
                )
                .with_diagnostic("key", reference.key.trim()));
            }
        }
        AcpProviderEnvSource::Literal => {
            let value = reference.value.as_deref().unwrap_or("");
            validate_no_control_chars("acp_env_literal_invalid", "env.value", value)?;
            if looks_secret_like(&reference.key, value) {
                return Err(VibexError::validation(
                    "acp_env_literal_secret_rejected",
                    "credential-like ACP environment values must use secret references",
                )
                .with_diagnostic("key", reference.key.trim()));
            }
        }
    }
    Ok(())
}

fn is_valid_env_key(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

fn looks_secret_like(key: &str, value: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.contains("TOKEN")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
        || upper.contains("API_KEY")
        || (upper.ends_with("_KEY") && value.len() > 8)
}

fn validate_acp_cwd_template(cwd_template: &str) -> VibexResult<()> {
    let trimmed = cwd_template.trim();
    if trimmed.is_empty() {
        return Err(VibexError::validation(
            "acp_cwd_template_empty",
            "ACP cwd template must not be empty when provided",
        ));
    }
    validate_no_control_chars("acp_cwd_template_invalid", "cwdTemplate", trimmed)?;
    let normalized = trimmed
        .replace("{workspaceRoot}", "workspace-root")
        .replace("{projectRoot}", "project-root");
    if Path::new(&normalized)
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(VibexError::validation(
            "acp_cwd_template_traversal",
            "ACP cwd template must not contain path traversal",
        )
        .with_diagnostic("cwdTemplate", trimmed));
    }
    Ok(())
}

fn build_preview(
    profile: &ProviderProfile,
    mcp_servers: &[McpServer],
    skills: &[Skill],
    prompts: &[Prompt],
) -> ProviderInjectionPreview {
    let created_at_ms = unix_timestamp_ms();
    let acp_config = if profile.kind == ProviderKind::Acp {
        acp_config_from_options(&profile.provider_options)
            .ok()
            .flatten()
    } else {
        None
    };
    let model = profile.default_model.clone().or_else(|| {
        profile
            .configured_models
            .iter()
            .find(|model| model.enabled && !model.id.trim().is_empty())
            .map(|model| model.id.trim().to_string())
    });
    let endpoint = profile
        .base_url
        .clone()
        .or_else(|| default_endpoint(agent_model_provider_kind(&profile.agent_id)));
    let mut sdk_options = Vec::new();
    push_optional_field(&mut sdk_options, "model", model.clone(), false, "profile");
    push_optional_field(
        &mut sdk_options,
        "endpoint",
        endpoint.clone(),
        false,
        "profile",
    );
    sdk_options.extend(
        profile
            .provider_options
            .entries
            .iter()
            .filter(|entry| entry.key != ACP_CONFIG_OPTION_KEY)
            .map(|entry| ProviderInjectionField {
                key: entry.key.clone(),
                value: entry.value.clone(),
                secret: false,
                source: "provider_options".to_string(),
            }),
    );
    if let Some(config) = acp_config.as_ref() {
        sdk_options.push(ProviderInjectionField {
            key: "processStrategy".to_string(),
            value: serde_json::to_string(&config.process_strategy)
                .unwrap_or_else(|_| "\"per_session\"".to_string())
                .trim_matches('"')
                .to_string(),
            secret: false,
            source: "acp_config".to_string(),
        });
        push_optional_field(
            &mut sdk_options,
            "cwdTemplate",
            config.cwd_template.clone(),
            false,
            "acp_config",
        );
        for model in &config.models {
            sdk_options.push(ProviderInjectionField {
                key: "acpModel".to_string(),
                value: model.clone(),
                secret: false,
                source: "acp_config".to_string(),
            });
        }
        for mode in &config.modes {
            sdk_options.push(ProviderInjectionField {
                key: "acpMode".to_string(),
                value: mode.clone(),
                secret: false,
                source: "acp_config".to_string(),
            });
        }
        for feature in &config.features {
            sdk_options.push(ProviderInjectionField {
                key: "acpFeature".to_string(),
                value: feature.clone(),
                secret: false,
                source: "acp_config".to_string(),
            });
        }
        for tool in &config.disabled_tools {
            sdk_options.push(ProviderInjectionField {
                key: "disabledTool".to_string(),
                value: tool.clone(),
                secret: false,
                source: "acp_config".to_string(),
            });
        }
    }

    let mut cli_args = Vec::new();
    if let Some(config) = acp_config.as_ref() {
        cli_args.extend(acp_cli_fields(config));
    } else {
        if let Some(model) = model.as_ref() {
            cli_args.push(ProviderInjectionField {
                key: "--model".to_string(),
                value: model.clone(),
                secret: false,
                source: "profile".to_string(),
            });
        }
        if let Some(endpoint) = endpoint.as_ref() {
            cli_args.push(ProviderInjectionField {
                key: "--base-url".to_string(),
                value: endpoint.clone(),
                secret: false,
                source: "profile".to_string(),
            });
        }
    }

    let mut env = secret_env_fields(profile);
    if let Some(config) = acp_config.as_ref() {
        env.extend(acp_env_fields(config));
    }
    let overlay_files = vec![ProviderInjectionOverlayFile {
        path: format!("~/.vibex/runtime/{}/provider.json", profile.id.as_str()),
        description: "temporary Vibex-scoped provider overlay".to_string(),
        redacted_preview: provider_overlay_preview(profile, acp_config.as_ref()),
    }];

    ProviderInjectionPreview {
        preview_id: RequestId::new(),
        profile: profile.summary(),
        strategy_order: vec![
            ProviderInjectionStrategy::SdkParameters,
            ProviderInjectionStrategy::CliArgs,
            ProviderInjectionStrategy::ProcessEnvironment,
            ProviderInjectionStrategy::TemporaryConfigOverlay,
        ],
        endpoint,
        model,
        sdk_options,
        cli_args,
        env,
        overlay_files,
        mcp_servers: mcp_servers
            .iter()
            .map(|server| format_mcp_preview_entry(server, profile.kind))
            .collect(),
        skills: skills
            .iter()
            .map(|skill| format_skill_preview_entry(skill, profile.kind))
            .chain(prompts.iter().map(format_prompt_preview_entry))
            .collect(),
        sandbox_defaults: profile.sandbox_defaults.clone(),
        network_defaults: profile.network_defaults.clone(),
        permission_defaults: profile.permission_defaults.clone(),
        created_at_ms,
    }
}

fn filter_profiles<'a>(
    profiles: &'a [ProviderProfile],
    provider_profile_ids: Option<&Vec<ProviderProfileId>>,
) -> Vec<&'a ProviderProfile> {
    let selected: Option<HashSet<&str>> =
        provider_profile_ids.map(|ids| ids.iter().map(ProviderProfileId::as_str).collect());
    profiles
        .iter()
        .filter(|profile| {
            selected
                .as_ref()
                .is_none_or(|ids| ids.contains(profile.id.as_str()))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum ProviderApiProbeKind {
    ModelList,
    SimplePrompt,
}

struct ProviderApiProbeOutcome {
    passed: bool,
    code: String,
    message: String,
    latency_ms: Option<u32>,
    diagnostics: Vec<ProviderBindingMetadata>,
}

fn run_provider_api_probe(
    profile: &ProviderProfile,
    probe_kind: ProviderApiProbeKind,
) -> VibexResult<ProviderApiProbeOutcome> {
    let Some(wire_api) = effective_profile_wire_api(profile)? else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_protocol_missing",
            "Provider profile does not select a supported model API protocol",
            vec![diagnostic("wireProtocolId", "missing")],
        ));
    };
    match wire_api {
        vibex_core::ProviderModelWireApi::OpenaiResponses
        | vibex_core::ProviderModelWireApi::OpenaiChatCompletions => {
            run_openai_compatible_api_probe(profile, probe_kind, wire_api)
        }
        vibex_core::ProviderModelWireApi::AnthropicMessages => {
            run_anthropic_api_probe(profile, probe_kind)
        }
        vibex_core::ProviderModelWireApi::GoogleGenerativeAi
        | vibex_core::ProviderModelWireApi::GoogleVertex => {
            run_google_generative_ai_probe(profile, probe_kind, wire_api)
        }
        vibex_core::ProviderModelWireApi::AwsBedrockConverse => {
            run_bedrock_converse_probe(profile, probe_kind)
        }
        // Mistral Conversations is projected for Agents whose own client owns
        // the wire format; Vibex has no probe that speaks it yet, so it reports
        // the gap instead of running an OpenAI-shaped request the endpoint
        // would answer differently.
        vibex_core::ProviderModelWireApi::MistralConversations => Ok(provider_api_probe_fail(
            "agent_model_provider_protocol_unsupported",
            "Provider API probe is not implemented for the Mistral Conversations protocol",
            vec![diagnostic(
                "wireProtocolId",
                vibex_core::WIRE_PROTOCOL_MISTRAL_CONVERSATIONS,
            )],
        )),
    }
}

fn run_openai_compatible_api_probe(
    profile: &ProviderProfile,
    probe_kind: ProviderApiProbeKind,
    wire_api: vibex_core::ProviderModelWireApi,
) -> VibexResult<ProviderApiProbeOutcome> {
    let Some(api_key) = resolved_profile_secret_value(profile)? else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available API key",
            vec![diagnostic("secret", "missing")],
        ));
    };
    let Some(base_url) = profile_protocol_base_url(profile, wire_api) else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
            vec![diagnostic("endpoint", "missing")],
        ));
    };

    let client = provider_probe_http_client()?;
    match probe_kind {
        ProviderApiProbeKind::ModelList => {
            let endpoints = provider_api_endpoint_candidates(
                base_url,
                "models",
                profile_uses_full_api_url(profile),
                false,
            );
            probe_get_json(
                &client,
                &endpoints,
                |request| request.bearer_auth(&api_key),
                "agent_model_provider_model_list_probe_passed",
                "Model list API request succeeded",
            )
        }
        ProviderApiProbeKind::SimplePrompt => {
            let Some(model) = profile
                .default_model
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            else {
                return Ok(provider_api_probe_fail(
                    "agent_model_provider_model_missing",
                    "Provider profile is missing a default model",
                    vec![diagnostic("model", "missing")],
                ));
            };
            let (path, body) =
                if wire_api == vibex_core::ProviderModelWireApi::OpenaiChatCompletions {
                    (
                        "chat/completions",
                        serde_json::json!({
                            "model": model,
                            "messages": [{ "role": "user", "content": "ping" }],
                            "max_tokens": 1,
                            "stream": false
                        }),
                    )
                } else {
                    (
                        "responses",
                        serde_json::json!({
                            "model": model,
                            "input": "ping",
                            "max_output_tokens": 1,
                            "stream": false
                        }),
                    )
                };
            let endpoints = provider_api_endpoint_candidates(
                base_url,
                path,
                profile_uses_full_api_url(profile),
                false,
            );
            probe_post_json(
                &client,
                &endpoints,
                body,
                |request| request.bearer_auth(&api_key),
                "agent_model_provider_simple_prompt_probe_passed",
                "Simple prompt API request succeeded",
            )
        }
    }
}

fn run_anthropic_api_probe(
    profile: &ProviderProfile,
    probe_kind: ProviderApiProbeKind,
) -> VibexResult<ProviderApiProbeOutcome> {
    let Some(api_key) = resolved_profile_secret_value(profile)? else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available auth token",
            vec![diagnostic("secret", "missing")],
        ));
    };
    let Some(base_url) =
        profile_protocol_base_url(profile, vibex_core::ProviderModelWireApi::AnthropicMessages)
    else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
            vec![diagnostic("endpoint", "missing")],
        ));
    };

    let client = provider_probe_http_client()?;
    match probe_kind {
        ProviderApiProbeKind::ModelList => {
            let endpoints = provider_api_endpoint_candidates(
                base_url,
                "models",
                profile_uses_full_api_url(profile),
                true,
            );
            probe_get_json(
                &client,
                &endpoints,
                |request| {
                    request
                        .header("x-api-key", &api_key)
                        .header("anthropic-version", "2023-06-01")
                },
                "agent_model_provider_model_list_probe_passed",
                "Model list API request succeeded",
            )
        }
        ProviderApiProbeKind::SimplePrompt => {
            let Some(model) = profile
                .default_model
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            else {
                return Ok(provider_api_probe_fail(
                    "agent_model_provider_model_missing",
                    "Provider profile is missing a default model",
                    vec![diagnostic("model", "missing")],
                ));
            };
            let endpoints = provider_api_endpoint_candidates(
                base_url,
                "messages",
                profile_uses_full_api_url(profile),
                true,
            );
            let body = serde_json::json!({
                "model": model,
                "max_tokens": 1,
                "messages": [{ "role": "user", "content": "ping" }]
            });
            probe_post_json(
                &client,
                &endpoints,
                body,
                |request| {
                    request
                        .header("x-api-key", &api_key)
                        .header("anthropic-version", "2023-06-01")
                },
                "agent_model_provider_simple_prompt_probe_passed",
                "Simple prompt API request succeeded",
            )
        }
    }
}

fn run_google_generative_ai_probe(
    profile: &ProviderProfile,
    probe_kind: ProviderApiProbeKind,
    wire_api: vibex_core::ProviderModelWireApi,
) -> VibexResult<ProviderApiProbeOutcome> {
    let Some(api_key) = resolved_profile_secret_value(profile)? else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available API key",
            vec![diagnostic("secret", "missing")],
        ));
    };
    let Some(base_url) = profile_protocol_base_url(profile, wire_api) else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
            vec![diagnostic("endpoint", "missing")],
        ));
    };
    let client = provider_probe_http_client()?;
    match probe_kind {
        ProviderApiProbeKind::ModelList => probe_get_json(
            &client,
            &google_endpoint_candidates(
                base_url,
                "models",
                profile_uses_full_api_url(profile),
                wire_api,
            ),
            |request| request.header("x-goog-api-key", &api_key),
            "agent_model_provider_model_list_probe_passed",
            "Google model list API request succeeded",
        ),
        ProviderApiProbeKind::SimplePrompt => {
            let Some(model) = profile
                .default_model
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            else {
                return Ok(provider_api_probe_fail(
                    "agent_model_provider_model_missing",
                    "Provider profile is missing a default model",
                    vec![diagnostic("model", "missing")],
                ));
            };
            let model = model.strip_prefix("models/").unwrap_or(model);
            let model = encoded_url_path_segment(model)?;
            probe_post_json(
                &client,
                &google_endpoint_candidates(
                    base_url,
                    &format!("models/{model}:generateContent"),
                    profile_uses_full_api_url(profile),
                    wire_api,
                ),
                serde_json::json!({
                    "contents": [{"role": "user", "parts": [{"text": "ping"}]}],
                    "generationConfig": {"maxOutputTokens": 1}
                }),
                |request| request.header("x-goog-api-key", &api_key),
                "agent_model_provider_simple_prompt_probe_passed",
                "Google Generative AI prompt request succeeded",
            )
        }
    }
}

fn run_bedrock_converse_probe(
    profile: &ProviderProfile,
    probe_kind: ProviderApiProbeKind,
) -> VibexResult<ProviderApiProbeOutcome> {
    let Some(api_key) = resolved_profile_secret_value(profile)? else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available API key",
            vec![diagnostic("secret", "missing")],
        ));
    };
    let Some(base_url) = profile_protocol_base_url(
        profile,
        vibex_core::ProviderModelWireApi::AwsBedrockConverse,
    ) else {
        return Ok(provider_api_probe_fail(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
            vec![diagnostic("endpoint", "missing")],
        ));
    };
    let client = provider_probe_http_client()?;
    match probe_kind {
        ProviderApiProbeKind::ModelList => probe_get_json(
            &client,
            &provider_api_endpoint_candidates(
                base_url,
                "models",
                profile_uses_full_api_url(profile),
                false,
            ),
            |request| request.bearer_auth(&api_key),
            "agent_model_provider_model_list_probe_passed",
            "Bedrock-compatible model list API request succeeded",
        ),
        ProviderApiProbeKind::SimplePrompt => {
            let Some(model) = profile
                .default_model
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            else {
                return Ok(provider_api_probe_fail(
                    "agent_model_provider_model_missing",
                    "Provider profile is missing a default model",
                    vec![diagnostic("model", "missing")],
                ));
            };
            let model = encoded_url_path_segment(model)?;
            probe_post_json(
                &client,
                &provider_api_endpoint_candidates(
                    base_url,
                    &format!("model/{model}/converse"),
                    profile_uses_full_api_url(profile),
                    false,
                ),
                serde_json::json!({
                    "messages": [{
                        "role": "user",
                        "content": [{"text": "ping"}]
                    }],
                    "inferenceConfig": {"maxTokens": 1}
                }),
                |request| request.bearer_auth(&api_key),
                "agent_model_provider_simple_prompt_probe_passed",
                "Bedrock Converse prompt request succeeded",
            )
        }
    }
}

fn effective_profile_wire_api(
    profile: &ProviderProfile,
) -> VibexResult<Option<vibex_core::ProviderModelWireApi>> {
    let configured = profile
        .default_model
        .as_deref()
        .and_then(|default_model| {
            profile
                .configured_models
                .iter()
                .find(|model| model.id == default_model && model.enabled)
        })
        .and_then(|model| model.wire_api)
        .or_else(|| {
            profile
                .configured_models
                .iter()
                .find(|model| model.enabled && model.wire_api.is_some())
                .and_then(|model| model.wire_api)
        });
    if configured.is_some() {
        return Ok(configured);
    }
    if let Some(value) = provider_option_value(&profile.provider_options, "wireApi")
        && let Some(wire_api) = provider_model_wire_api_from_alias(&value)
    {
        return Ok(Some(wire_api));
    }
    let registry = vibex_core::AgentProviderProjectionRegistry::builtin()?;
    Ok(registry
        .descriptors_for_agent(&profile.agent_id)
        .flat_map(|descriptor| descriptor.model_interfaces.iter())
        .find_map(|interface| {
            vibex_core::ProviderModelWireApi::from_wire_protocol_id(&interface.wire_protocol_id)
        }))
}

fn profile_protocol_base_url(
    profile: &ProviderProfile,
    wire_api: vibex_core::ProviderModelWireApi,
) -> Option<&str> {
    let option_key = wire_api.protocol_base_url_option_key();
    profile
        .provider_options
        .entries
        .iter()
        .find(|entry| entry.key.trim() == option_key)
        .map(|entry| entry.value.trim())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            profile
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
}

fn provider_model_wire_api_from_alias(value: &str) -> Option<vibex_core::ProviderModelWireApi> {
    let normalized = value.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    if normalized.contains("bedrock") || normalized == "converse" {
        Some(vibex_core::ProviderModelWireApi::AwsBedrockConverse)
    } else if normalized.contains("google") || normalized.contains("gemini") {
        Some(vibex_core::ProviderModelWireApi::GoogleGenerativeAi)
    } else if normalized.contains("anthropic") || normalized == "messages" {
        Some(vibex_core::ProviderModelWireApi::AnthropicMessages)
    } else if normalized.contains("chat") || normalized == "completions" {
        Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions)
    } else if normalized.contains("response") {
        Some(vibex_core::ProviderModelWireApi::OpenaiResponses)
    } else {
        None
    }
}

fn fetch_provider_profile_models(
    profile: &ProviderProfile,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    let api_key = resolved_profile_secret_value(profile)?;
    fetch_provider_models_with_secret(profile, api_key.as_deref())
}

/// Describes an unsaved Provider draft as the transient Profile a fetch reads.
///
/// The identity is freshly minted and never written: discovery only needs the
/// Agent (for the default wire protocol), the typed address and options, and the
/// Models the draft already configures, because those can pin the protocol
/// themselves. The credential travels beside this value instead of inside it.
fn shared_provider_api_key(
    profile: &vibex_core::ModelProviderProfile,
) -> VibexResult<Option<String>> {
    for credential in &profile.credentials {
        let Some(reference) = credential.credential.secret_reference() else {
            continue;
        };
        if let Some(secret) = crate::secrets::resolve_provider_secret_reference(
            reference.backend,
            reference.setup_state,
            &reference.lookup_key,
        )? {
            return Ok(Some(secret));
        }
    }
    Ok(None)
}

fn shared_provider_credential_secret(
    credential: &vibex_core::ModelProviderCredentialReference,
) -> VibexResult<Option<String>> {
    let Some(reference) = credential.credential.secret_reference() else {
        return Ok(None);
    };
    crate::secrets::resolve_provider_secret_reference(
        reference.backend,
        reference.setup_state,
        &reference.lookup_key,
    )
}

/// Builds the transient v1 Profile a shared Provider's fetch/test reuses.
///
/// A shared record states its protocol on its endpoints, not in a `wireApi`
/// option the way a v1 Profile does. The probe is the adapter between the two
/// shapes, so an endpoint that names a protocol is carried over as the pin the
/// fetch path reads; otherwise a record that is perfectly well described would
/// still look protocol-less to it.
fn shared_provider_probe_profile(
    profile: &vibex_core::ModelProviderProfile,
) -> VibexResult<ProviderProfile> {
    let mut probe = ProviderProfile::local_default(ProviderKind::Acp);
    probe.id = ProviderProfileId::new();
    probe.agent_id = AgentId::parse("provider-probe").map_err(|_| {
        VibexError::validation(
            "model_provider_probe_agent_invalid",
            "the internal probe Agent id is invalid",
        )
    })?;
    probe.display_name = profile.display_name.clone();
    probe.status = ProviderProfileStatus::Enabled;
    probe.base_url = profile
        .primary_api_endpoint()
        .map(|endpoint| endpoint.url.clone());
    probe.default_model = profile.default_model_id.clone();
    probe.configured_models = profile
        .configured_models
        .iter()
        .map(|model| {
            let wire_api = model
                .metadata
                .iter()
                .find(|entry| entry.key == "wireApi")
                .and_then(|entry| {
                    vibex_core::ProviderModelWireApi::from_wire_protocol_id(&entry.value)
                });
            ProviderConfiguredModel {
                id: model.id.clone(),
                display_name: model.display_name.clone(),
                enabled: model.enabled,
                wire_api,
                capabilities: model.capabilities.clone(),
            }
        })
        .collect();
    let mut options = ProviderOptions::empty();
    // The record's own declaration: a shared Provider names its protocol on the
    // endpoint, and the fetch path reads the v1 `wireApi` pin. Carrying one to
    // the other is what lets a record with a protocol-specific address be
    // fetched without probing at all.
    if let Some(wire_api) = shared_provider_declared_wire_api(profile) {
        options.entries.push(vibex_core::ProviderBindingMetadata {
            key: "wireApi".to_string(),
            value: wire_api.wire_protocol_id().to_string(),
        });
    }
    for endpoint in &profile.endpoints {
        if let Some(wire_protocol_id) = endpoint.wire_protocol_id.as_deref()
            && let Some(wire_api) =
                vibex_core::ProviderModelWireApi::from_wire_protocol_id(wire_protocol_id)
        {
            options.entries.push(vibex_core::ProviderBindingMetadata {
                key: wire_api.protocol_base_url_option_key(),
                value: endpoint.url.clone(),
            });
        }
    }
    if options.entries.is_empty()
        && let Some(endpoint) = profile.primary_api_endpoint()
    {
        options.entries.push(vibex_core::ProviderBindingMetadata {
            key: "apiRequestUrl".to_string(),
            value: endpoint.url.clone(),
        });
    }
    probe.provider_options = options;
    Ok(probe)
}

fn draft_provider_profile(request: &AgentModelProviderDraftFetchModelsRequest) -> ProviderProfile {
    let mut profile = ProviderProfile::local_default(ProviderKind::Acp);
    profile.id = ProviderProfileId::new();
    profile.agent_id = request.agent_id.clone();
    profile.display_name = "Provider draft".to_string();
    profile.status = ProviderProfileStatus::Enabled;
    let base_url = request.base_url.trim();
    profile.base_url = (!base_url.is_empty()).then(|| base_url.to_string());
    profile.configured_models = request.configured_models.clone();
    // The first enabled Model is the one a save would record as the default,
    // and the default decides the protocol when several Models declare one.
    profile.default_model = profile
        .configured_models
        .iter()
        .find(|model| model.enabled)
        .map(|model| model.id.clone());
    profile.provider_options = request
        .provider_options
        .clone()
        .unwrap_or_else(ProviderOptions::empty);
    profile
}

/// The protocol a shared record itself declares, if any.
///
/// A v2 Provider names its API on the endpoint (`wireProtocolId`), or on a
/// Model's `wireApi` metadata. Both are declarations a save recorded, so they
/// outrank asking the endpoint what it speaks.
fn shared_provider_declared_wire_api(
    profile: &vibex_core::ModelProviderProfile,
) -> Option<vibex_core::ProviderModelWireApi> {
    let declared_model = profile
        .default_model_id
        .as_deref()
        .and_then(|default_model| {
            profile
                .configured_models
                .iter()
                .find(|model| model.id == default_model && model.enabled)
        })
        .and_then(shared_model_wire_api)
        .or_else(|| {
            profile
                .configured_models
                .iter()
                .find(|model| model.enabled && shared_model_wire_api(model).is_some())
                .and_then(shared_model_wire_api)
        });
    declared_model.or_else(|| {
        profile
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.kind == vibex_core::ModelProviderEndpointKind::Api)
            .find_map(|endpoint| {
                endpoint
                    .wire_protocol_id
                    .as_deref()
                    .and_then(vibex_core::ProviderModelWireApi::from_wire_protocol_id)
            })
    })
}

fn shared_model_wire_api(
    model: &vibex_core::ModelProviderCatalogEntry,
) -> Option<vibex_core::ProviderModelWireApi> {
    model
        .metadata
        .iter()
        .find(|entry| entry.key == "wireApi")
        .and_then(|entry| vibex_core::ProviderModelWireApi::from_wire_protocol_id(&entry.value))
}

/// The protocols an undeclared Provider is asked in, widest first.
///
/// A record may hold nothing but a provider-wide address — the normal result of
/// pasting a relay URL — and that address usually still answers a model list.
/// The order matches the Provider editor's "Detect APIs": the surface most
/// compatible endpoints speak comes first, so the common case costs one request
/// and never reaches the rest.
const PROVIDER_DISCOVERY_PROTOCOLS: [vibex_core::ProviderModelWireApi; 4] = [
    vibex_core::ProviderModelWireApi::OpenaiChatCompletions,
    vibex_core::ProviderModelWireApi::OpenaiResponses,
    vibex_core::ProviderModelWireApi::AnthropicMessages,
    vibex_core::ProviderModelWireApi::GoogleGenerativeAi,
];

/// Fetches a catalogue, asking the endpoint what it speaks when nothing
/// declares a protocol.
///
/// A saved v1 Profile usually has an Agent to inherit a protocol from. Two
/// callers do not: a shared Provider (no Agent at all) and the Provider editor's
/// unsaved draft (an Agent, but the user may have typed a relay address it
/// speaks no protocol for). Refusing those until someone hand-writes a
/// `wireApi` made "Fetch models" unusable on exactly the Providers that needed
/// discovery most. A profile that declares its protocol keeps the
/// single-request path; one that does not is asked in turn, and the answer says
/// which protocol replied.
///
/// A missing credential does not end the walk either. A local model server
/// authenticates nothing, and its answer is the only way to tell a keyless
/// service from a remote one that rejects the request.
fn fetch_models_resolving_protocol(
    profile: &ProviderProfile,
    api_key: Option<&str>,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    if let Some(declared) = effective_profile_wire_api(profile)? {
        let (models, mut diagnostics) = fetch_provider_models_with_secret(profile, api_key)?;
        diagnosed_protocol(&mut diagnostics, declared);
        return Ok((models, diagnostics));
    }
    let mut first_error: Option<VibexError> = None;
    let mut attempted = Vec::new();
    for wire_api in PROVIDER_DISCOVERY_PROTOCOLS {
        attempted.push(wire_api.wire_protocol_id());
        let mut candidate = profile.clone();
        candidate
            .provider_options
            .entries
            .push(ProviderBindingMetadata {
                key: "wireApi".to_string(),
                value: wire_api.wire_protocol_id().to_string(),
            });
        match fetch_provider_models_with_secret(&candidate, api_key) {
            Ok((models, mut diagnostics)) => {
                diagnosed_protocol(&mut diagnostics, wire_api);
                return Ok((models, diagnostics));
            }
            Err(error) => {
                // A host that never answered would not answer the next
                // protocol either, so the walk ends there. Every HTTP answer
                // keeps it going: the protocols do not share an auth header,
                // and a relay that only speaks Anthropic rejects the bearer
                // request with `401` before its own route is ever tried.
                if error.code == "agent_model_provider_model_fetch_transport_failed" {
                    return Err(
                        error.with_diagnostic("attemptedWireProtocols", attempted.join(","))
                    );
                }
                first_error.get_or_insert(error);
            }
        }
    }
    let mut error = first_error.unwrap_or_else(|| {
        VibexError::validation(
            "agent_model_provider_protocol_missing",
            "No supported model API protocol answered the Provider's address",
        )
    });
    error = error.with_diagnostic("attemptedWireProtocols", attempted.join(","));
    Err(error)
}

/// Records which protocol a shared discovery ended up speaking.
fn diagnosed_protocol(
    diagnostics: &mut Vec<ProviderBindingMetadata>,
    wire_api: vibex_core::ProviderModelWireApi,
) {
    diagnostics.push(ProviderBindingMetadata {
        key: "wireProtocolId".to_string(),
        value: wire_api.wire_protocol_id().to_string(),
    });
}

/// Fetches a Provider's catalogue with a credential the caller already holds.
///
/// A saved Profile resolves its own Secret; the Provider editor's unsaved draft
/// carries the key the user typed. `None` means the endpoint authenticates
/// nothing, as a model server on this machine does; the OpenAI-compatible
/// request then leaves without an `Authorization` header. Everything else about
/// the call — protocol, endpoint, and response shape — is the same either way.
fn fetch_provider_models_with_secret(
    profile: &ProviderProfile,
    api_key: Option<&str>,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    match effective_profile_wire_api(profile)? {
        Some(vibex_core::ProviderModelWireApi::OpenaiResponses) => {
            fetch_openai_compatible_profile_models(
                profile,
                api_key,
                vibex_core::ProviderModelWireApi::OpenaiResponses,
            )
        }
        Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions) => {
            fetch_openai_compatible_profile_models(
                profile,
                api_key,
                vibex_core::ProviderModelWireApi::OpenaiChatCompletions,
            )
        }
        Some(vibex_core::ProviderModelWireApi::AnthropicMessages) => {
            fetch_anthropic_profile_models(profile, api_key)
        }
        Some(vibex_core::ProviderModelWireApi::GoogleGenerativeAi) => fetch_google_profile_models(
            profile,
            api_key,
            vibex_core::ProviderModelWireApi::GoogleGenerativeAi,
        ),
        Some(vibex_core::ProviderModelWireApi::GoogleVertex) => fetch_google_profile_models(
            profile,
            api_key,
            vibex_core::ProviderModelWireApi::GoogleVertex,
        ),
        Some(vibex_core::ProviderModelWireApi::AwsBedrockConverse) => {
            fetch_bedrock_profile_models(profile, api_key)
        }
        // No model-listing call speaks the Mistral Conversations wire format
        // yet. Declaring that is better than listing models through the
        // OpenAI-compatible route, whose endpoint and response shape differ.
        Some(vibex_core::ProviderModelWireApi::MistralConversations) => {
            Err(VibexError::validation(
                "agent_model_provider_protocol_unsupported",
                "Model discovery is not implemented for the Mistral Conversations protocol; add models manually",
            ))
        }
        None => Err(VibexError::validation(
            "agent_model_provider_protocol_missing",
            "Provider profile does not select a supported model API protocol",
        )),
    }
}

fn fetch_openai_compatible_profile_models(
    profile: &ProviderProfile,
    api_key: Option<&str>,
    wire_api: vibex_core::ProviderModelWireApi,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    let Some(base_url) = profile_protocol_base_url(profile, wire_api) else {
        return Err(VibexError::validation(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
        ));
    };

    let client = provider_probe_http_client()?;
    fetch_models_from_endpoints(
        &client,
        &model_list_endpoint_candidates(base_url, profile_uses_full_api_url(profile), false),
        |request| match api_key {
            Some(api_key) => request.bearer_auth(api_key),
            None => request,
        },
    )
}

fn fetch_google_profile_models(
    profile: &ProviderProfile,
    api_key: Option<&str>,
    wire_api: vibex_core::ProviderModelWireApi,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    let Some(api_key) = api_key else {
        return Err(VibexError::validation(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available API key",
        ));
    };
    let Some(base_url) = profile_protocol_base_url(profile, wire_api) else {
        return Err(VibexError::validation(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
        ));
    };
    let client = provider_probe_http_client()?;
    fetch_models_from_endpoints(
        &client,
        &google_endpoint_candidates(
            base_url,
            "models",
            profile_uses_full_api_url(profile),
            wire_api,
        ),
        |request| request.header("x-goog-api-key", api_key),
    )
}

fn google_endpoint_candidates(
    base_url: &str,
    path: &str,
    full_url: bool,
    wire_api: vibex_core::ProviderModelWireApi,
) -> Vec<String> {
    if wire_api == vibex_core::ProviderModelWireApi::GoogleVertex {
        google_vertex_endpoint_candidates(base_url, path, full_url)
    } else {
        google_api_endpoint_candidates(base_url, path, full_url)
    }
}

fn fetch_bedrock_profile_models(
    profile: &ProviderProfile,
    api_key: Option<&str>,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    let Some(api_key) = api_key else {
        return Err(VibexError::validation(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available API key",
        ));
    };
    let Some(base_url) = profile_protocol_base_url(
        profile,
        vibex_core::ProviderModelWireApi::AwsBedrockConverse,
    ) else {
        return Err(VibexError::validation(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
        ));
    };
    let client = provider_probe_http_client()?;
    fetch_models_from_endpoints(
        &client,
        &model_list_endpoint_candidates(base_url, profile_uses_full_api_url(profile), false),
        |request| request.bearer_auth(api_key),
    )
}

fn fetch_anthropic_profile_models(
    profile: &ProviderProfile,
    api_key: Option<&str>,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)> {
    let Some(api_key) = api_key else {
        return Err(VibexError::validation(
            "agent_model_provider_secret_missing",
            "Provider profile is missing an available auth token",
        ));
    };
    let Some(base_url) =
        profile_protocol_base_url(profile, vibex_core::ProviderModelWireApi::AnthropicMessages)
    else {
        return Err(VibexError::validation(
            "agent_model_provider_endpoint_missing",
            "Provider profile is missing an API request URL",
        ));
    };

    let client = provider_probe_http_client()?;
    fetch_models_from_endpoints(
        &client,
        &model_list_endpoint_candidates(base_url, profile_uses_full_api_url(profile), true),
        |request| {
            request
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
        },
    )
}

const MAX_PROVIDER_MODEL_LIST_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PROVIDER_PROBE_ERROR_BODY_BYTES: usize = 64 * 1024;

fn read_bounded_provider_text(
    response: reqwest::blocking::Response,
    max_bytes: usize,
) -> Result<String, String> {
    use std::io::Read as _;

    if let Some(len) = response.content_length()
        && len > max_bytes as u64
    {
        return Err(format!(
            "response body length {len} exceeds {max_bytes} byte limit"
        ));
    }
    let initial_cap = response
        .content_length()
        .map(|len| (len as usize).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    response
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > max_bytes {
        return Err(format!("response body exceeds {max_bytes} byte limit"));
    }
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

fn read_bounded_provider_error_body(
    response: reqwest::blocking::Response,
    max_bytes: usize,
) -> String {
    use std::io::Read as _;

    let mut buf = Vec::new();
    let _ = response.take(max_bytes as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn fetch_models_from_endpoints<F>(
    client: &reqwest::blocking::Client,
    endpoints: &[String],
    apply_auth: F,
) -> VibexResult<(Vec<String>, Vec<ProviderBindingMetadata>)>
where
    F: Fn(reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder + Copy,
{
    let mut last_error: Option<VibexError> = None;
    for endpoint in endpoints {
        let started = Instant::now();
        let response = apply_auth(client.get(endpoint).header("accept", "application/json")).send();
        let latency_ms = elapsed_ms(started);
        match response {
            Ok(response) if response.status().is_success() => {
                let status = response.status().as_u16();
                let body =
                    read_bounded_provider_text(response, MAX_PROVIDER_MODEL_LIST_RESPONSE_BYTES)
                        .map_err(|error| {
                            VibexError::capability(
                                "agent_model_provider_model_fetch_body_failed",
                                "failed to read provider model list response",
                            )
                            .with_diagnostic("endpoint", diagnostic_url(endpoint))
                            .with_diagnostic("error", error)
                        })?;
                let models = parse_provider_model_ids(&body)?;
                if models.is_empty() {
                    return Err(VibexError::capability(
                        "agent_model_provider_model_fetch_empty",
                        "provider model list response did not contain model ids",
                    )
                    .with_diagnostic("endpoint", diagnostic_url(endpoint)));
                }
                return Ok((
                    models,
                    vec![
                        diagnostic("endpoint", diagnostic_url(endpoint)),
                        diagnostic("httpStatus", status.to_string()),
                        diagnostic("latencyMs", latency_ms.to_string()),
                        diagnostic("redacted", "true"),
                    ],
                ));
            }
            Ok(response) => {
                let status = response.status().as_u16();
                let body =
                    read_bounded_provider_error_body(response, MAX_PROVIDER_PROBE_ERROR_BODY_BYTES);
                let error = VibexError::capability(
                    "agent_model_provider_model_fetch_http_failed",
                    format!("Provider model list request failed with HTTP {status}"),
                )
                .with_diagnostic("endpoint", diagnostic_url(endpoint))
                .with_diagnostic("httpStatus", status.to_string())
                .with_diagnostic("response", truncate_diagnostic_value(&body))
                .with_diagnostic("latencyMs", latency_ms.to_string())
                .with_diagnostic("redacted", "true");
                if !matches!(status, 404 | 405) {
                    return Err(error);
                }
                last_error = Some(error);
            }
            Err(error) => {
                last_error = Some(
                    VibexError::capability(
                        "agent_model_provider_model_fetch_transport_failed",
                        "Provider model list request failed before receiving an HTTP response",
                    )
                    .with_diagnostic("endpoint", diagnostic_url(endpoint))
                    .with_diagnostic("error", truncate_diagnostic_value(&error.to_string()))
                    .with_diagnostic("latencyMs", latency_ms.to_string())
                    .with_diagnostic("redacted", "true"),
                );
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        VibexError::validation(
            "agent_model_provider_endpoint_missing",
            "Provider profile did not produce an API endpoint to fetch models",
        )
    }))
}

fn parse_provider_model_ids(body: &str) -> VibexResult<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|error| {
        VibexError::capability(
            "agent_model_provider_model_fetch_parse_failed",
            "failed to parse provider model list response",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let mut models = Vec::new();
    collect_model_ids_from_value(&value, &mut models);
    models.sort();
    models.dedup();
    Ok(models)
}

fn collect_model_ids_from_value(value: &serde_json::Value, models: &mut Vec<String>) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_model_ids_from_value(item, models);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(id) = map
                .get("id")
                .or_else(|| map.get("name"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                && !models.iter().any(|existing| existing == id)
            {
                models.push(id.to_string());
            }
            if let Some(data) = map
                .get("data")
                .or_else(|| map.get("models"))
                .or_else(|| map.get("availableModels"))
            {
                collect_model_ids_from_value(data, models);
            }
        }
        _ => {}
    }
}

fn resolved_profile_secret_value(profile: &ProviderProfile) -> VibexResult<Option<String>> {
    let secret_kind = editable_profile_secret_kind(profile);
    preferred_editable_profile_secret(profile, secret_kind)
        .map(secrets::resolve_provider_secret)
        .transpose()
        .map(Option::flatten)
}

fn profile_uses_full_api_url(profile: &ProviderProfile) -> bool {
    provider_option_value(&profile.provider_options, "apiRequestFullUrl").as_deref() == Some("true")
}

const MAX_PROVIDER_PROBE_REDIRECT_HOPS: usize = 5;

fn is_same_http_origin(origin: &reqwest::Url, target: &reqwest::Url) -> bool {
    if !matches!(origin.scheme(), "http" | "https") || origin.scheme() != target.scheme() {
        return false;
    }
    let same_host = match (origin.host_str(), target.host_str()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    same_host && origin.port_or_known_default() == target.port_or_known_default()
}

fn is_non_public_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
        || (octets[0] == 198 && (octets[1] & 0xfe) == 18)
        || octets[0] == 0
        || octets[0] >= 240
}

fn is_non_public_ipv6(ip: std::net::Ipv6Addr) -> bool {
    let segments = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || (segments[0] & 0xfe00) == 0xfc00
        || ip.is_unicast_link_local()
        || (segments[0] & 0xffc0) == 0xfe80
        || ip.to_ipv4_mapped().is_some_and(is_non_public_ipv4)
}

fn is_local_or_private_probe_host(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => is_non_public_ipv4(ip),
        Some(url::Host::Ipv6(ip)) => is_non_public_ipv6(ip),
        Some(url::Host::Domain(domain)) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            host.is_empty()
                || host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || host.ends_with(".internal")
                || host.ends_with(".home.arpa")
                || !host.contains('.')
        }
        None => true,
    }
}

fn provider_secret_probe_redirect_allowed(
    previous: &[reqwest::Url],
    target: &reqwest::Url,
) -> Result<(), &'static str> {
    if previous.len() > MAX_PROVIDER_PROBE_REDIRECT_HOPS {
        return Err("too many provider probe redirects");
    }
    if !matches!(target.scheme(), "http" | "https") {
        return Err("refused non-HTTP(S) provider probe redirect");
    }
    let Some(origin) = previous.first() else {
        return Err("refused provider probe redirect without origin");
    };
    if is_same_http_origin(origin, target) {
        Ok(())
    } else {
        Err("refused cross-origin provider probe redirect")
    }
}

fn provider_secret_probe_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match provider_secret_probe_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

fn provider_endpoint_probe_redirect_allowed(
    previous: &[reqwest::Url],
    target: &reqwest::Url,
) -> Result<(), &'static str> {
    if previous.len() > MAX_PROVIDER_PROBE_REDIRECT_HOPS {
        return Err("too many provider endpoint probe redirects");
    }
    if !matches!(target.scheme(), "http" | "https") {
        return Err("refused non-HTTP(S) provider endpoint probe redirect");
    }
    let Some(origin) = previous.first() else {
        return Err("refused provider endpoint probe redirect without origin");
    };
    if previous.iter().any(|url| url.scheme() == "https") && target.scheme() != "https" {
        return Err("refused HTTPS-to-HTTP downgrade provider endpoint probe redirect");
    }
    if is_same_http_origin(origin, target) {
        return Ok(());
    }
    if is_local_or_private_probe_host(target) {
        return Err("refused cross-origin provider endpoint probe redirect to local/private host");
    }
    Ok(())
}

fn provider_endpoint_probe_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match provider_endpoint_probe_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

fn shared_endpoint_probe_http_client() -> Result<reqwest::blocking::Client, reqwest::Error> {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .redirect(provider_endpoint_probe_redirect_policy())
        .build()?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

fn provider_probe_http_client() -> VibexResult<reqwest::blocking::Client> {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(provider_secret_probe_redirect_policy())
        .user_agent("Vibex/0.1 provider-probe")
        .build()
        .map_err(|error| {
            VibexError::capability(
                "agent_model_provider_probe_client_failed",
                "failed to build provider API probe client",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

fn provider_api_endpoint_candidates(
    base_url: &str,
    path: &str,
    full_url: bool,
    prefer_v1: bool,
) -> Vec<String> {
    let base = base_url.trim().trim_end_matches('/');
    if full_url {
        return vec![base.to_string()];
    }
    let path = path.trim_start_matches('/');
    if base.ends_with("/v1") {
        return vec![format!("{base}/{path}")];
    }
    let direct = format!("{base}/{path}");
    let v1 = format!("{base}/v1/{path}");
    if prefer_v1 {
        vec![v1, direct]
    } else {
        vec![direct, v1]
    }
}

fn google_api_endpoint_candidates(base_url: &str, path: &str, full_url: bool) -> Vec<String> {
    let base = base_url.trim().trim_end_matches('/');
    if full_url {
        return vec![base.to_string()];
    }
    let path = path.trim_start_matches('/');
    if base.ends_with("/v1beta") || base.ends_with("/v1") {
        return vec![format!("{base}/{path}")];
    }
    vec![
        format!("{base}/v1beta/{path}"),
        format!("{base}/v1/{path}"),
        format!("{base}/{path}"),
    ]
}

/// Vertex AI serves the same Gemini models under a `publishers/google` route.
/// A Provider endpoint may already carry that segment or a version suffix, so
/// the candidates cover the spellings a user can reasonably paste.
fn google_vertex_endpoint_candidates(base_url: &str, path: &str, full_url: bool) -> Vec<String> {
    let base = base_url.trim().trim_end_matches('/');
    if full_url {
        return vec![base.to_string()];
    }
    let path = path.trim_start_matches('/');
    if base.ends_with("/v1beta1") || base.ends_with("/v1") {
        return vec![format!("{base}/{path}")];
    }
    if base.ends_with("/publishers/google/models") || base.ends_with("/publishers/google") {
        return vec![format!("{base}/{path}")];
    }
    vec![
        format!("{base}/v1beta1/publishers/google/{path}"),
        format!("{base}/v1/publishers/google/{path}"),
        format!("{base}/{path}"),
    ]
}

fn encoded_url_path_segment(value: &str) -> VibexResult<String> {
    let mut url = reqwest::Url::parse("https://vibex.invalid/").map_err(|error| {
        VibexError::validation(
            "agent_model_provider_model_url_invalid",
            "failed to prepare the provider model request path",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    url.path_segments_mut()
        .map_err(|_| {
            VibexError::validation(
                "agent_model_provider_model_url_invalid",
                "failed to prepare the provider model request path",
            )
        })?
        .push(value);
    Ok(url.path().trim_start_matches('/').to_string())
}

fn model_list_endpoint_candidates(base_url: &str, full_url: bool, prefer_v1: bool) -> Vec<String> {
    let mut candidates = provider_api_endpoint_candidates(base_url, "models", full_url, prefer_v1);
    if full_url {
        return candidates;
    }

    let trimmed = base_url.trim().trim_end_matches('/');
    const COMPAT_SUFFIXES: &[&str] = &[
        "/api/claudecode",
        "/api/anthropic",
        "/apps/anthropic",
        "/api/coding",
        "/claudecode",
        "/anthropic",
        "/step_plan",
        "/coding",
        "/claude",
    ];
    for suffix in COMPAT_SUFFIXES {
        if let Some(root) = trimmed.strip_suffix(suffix) {
            for candidate in provider_api_endpoint_candidates(root, "models", false, prefer_v1) {
                if !candidates.iter().any(|existing| existing == &candidate) {
                    candidates.push(candidate);
                }
            }
        }
    }
    candidates
}

fn probe_get_json<F>(
    client: &reqwest::blocking::Client,
    endpoints: &[String],
    apply_auth: F,
    success_code: &str,
    success_message: &str,
) -> VibexResult<ProviderApiProbeOutcome>
where
    F: Fn(reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder + Copy,
{
    let mut last_failure = provider_api_probe_fail(
        "agent_model_provider_probe_endpoint_missing",
        "Provider profile did not produce an API endpoint to probe",
        vec![diagnostic("endpoint", "missing")],
    );
    for endpoint in endpoints {
        let started = Instant::now();
        let response = apply_auth(client.get(endpoint).header("accept", "application/json")).send();
        let latency_ms = elapsed_ms(started);
        match response {
            Ok(response) if response.status().is_success() => {
                return Ok(provider_api_probe_pass(
                    success_code,
                    success_message,
                    endpoint,
                    response.status().as_u16(),
                    latency_ms,
                ));
            }
            Ok(response) => {
                let status = response.status().as_u16();
                let body =
                    read_bounded_provider_error_body(response, MAX_PROVIDER_PROBE_ERROR_BODY_BYTES);
                last_failure = provider_api_probe_http_failure(endpoint, status, body, latency_ms);
                if !matches!(status, 404 | 405) {
                    return Ok(last_failure);
                }
            }
            Err(error) => {
                last_failure = provider_api_probe_transport_failure(endpoint, error, latency_ms);
            }
        }
    }
    Ok(last_failure)
}

fn probe_post_json<F>(
    client: &reqwest::blocking::Client,
    endpoints: &[String],
    body: serde_json::Value,
    apply_auth: F,
    success_code: &str,
    success_message: &str,
) -> VibexResult<ProviderApiProbeOutcome>
where
    F: Fn(reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder + Copy,
{
    let mut last_failure = provider_api_probe_fail(
        "agent_model_provider_probe_endpoint_missing",
        "Provider profile did not produce an API endpoint to probe",
        vec![diagnostic("endpoint", "missing")],
    );
    for endpoint in endpoints {
        let started = Instant::now();
        let response = apply_auth(client.post(endpoint).json(&body)).send();
        let latency_ms = elapsed_ms(started);
        match response {
            Ok(response) if response.status().is_success() => {
                return Ok(provider_api_probe_pass(
                    success_code,
                    success_message,
                    endpoint,
                    response.status().as_u16(),
                    latency_ms,
                ));
            }
            Ok(response) => {
                let status = response.status().as_u16();
                let body =
                    read_bounded_provider_error_body(response, MAX_PROVIDER_PROBE_ERROR_BODY_BYTES);
                last_failure = provider_api_probe_http_failure(endpoint, status, body, latency_ms);
                if !matches!(status, 404 | 405) {
                    return Ok(last_failure);
                }
            }
            Err(error) => {
                last_failure = provider_api_probe_transport_failure(endpoint, error, latency_ms);
            }
        }
    }
    Ok(last_failure)
}

fn provider_api_probe_pass(
    code: &str,
    message: &str,
    endpoint: &str,
    http_status: u16,
    latency_ms: u32,
) -> ProviderApiProbeOutcome {
    ProviderApiProbeOutcome {
        passed: true,
        code: code.to_string(),
        message: message.to_string(),
        latency_ms: Some(latency_ms),
        diagnostics: vec![
            diagnostic("endpoint", diagnostic_url(endpoint)),
            diagnostic("httpStatus", http_status.to_string()),
            diagnostic("redacted", "true"),
        ],
    }
}

fn provider_api_probe_http_failure(
    endpoint: &str,
    http_status: u16,
    body: String,
    latency_ms: u32,
) -> ProviderApiProbeOutcome {
    provider_api_probe_fail(
        "agent_model_provider_api_request_failed",
        format!("Provider API request failed with HTTP {http_status}"),
        vec![
            diagnostic("endpoint", diagnostic_url(endpoint)),
            diagnostic("httpStatus", http_status.to_string()),
            diagnostic("response", truncate_diagnostic_value(&body)),
            diagnostic("latencyMs", latency_ms.to_string()),
            diagnostic("redacted", "true"),
        ],
    )
}

fn provider_api_probe_transport_failure(
    endpoint: &str,
    error: reqwest::Error,
    latency_ms: u32,
) -> ProviderApiProbeOutcome {
    provider_api_probe_fail(
        "agent_model_provider_api_transport_failed",
        "Provider API request failed before receiving an HTTP response",
        vec![
            diagnostic("endpoint", diagnostic_url(endpoint)),
            diagnostic("error", truncate_diagnostic_value(&error.to_string())),
            diagnostic("latencyMs", latency_ms.to_string()),
            diagnostic("redacted", "true"),
        ],
    )
}

fn provider_api_probe_fail(
    code: impl Into<String>,
    message: impl Into<String>,
    diagnostics: Vec<ProviderBindingMetadata>,
) -> ProviderApiProbeOutcome {
    ProviderApiProbeOutcome {
        passed: false,
        code: code.into(),
        message: message.into(),
        latency_ms: None,
        diagnostics,
    }
}

fn elapsed_ms(started: Instant) -> u32 {
    started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32
}

fn truncate_diagnostic_value(value: &str) -> String {
    let value = value.trim();
    const MAX_LEN: usize = 300;
    if value.len() <= MAX_LEN {
        value.to_string()
    } else {
        let end = value
            .char_indices()
            .map(|(index, _)| index)
            .take_while(|index| *index <= MAX_LEN)
            .last()
            .unwrap_or(0);
        format!("{}...", &value[..end])
    }
}

fn provider_health_probe_result(
    profile: &ProviderProfile,
    probe_kind: ProviderHealthProbeKind,
    checked_at_ms: i64,
) -> VibexResult<ProviderHealthProbeResult> {
    let (status, summary, diagnostics, latency_ms) = match (profile.kind, probe_kind) {
        (_, ProviderHealthProbeKind::BinaryExists) | (_, ProviderHealthProbeKind::Version) => (
            ProviderHealthStatus::Skipped,
            "Local binary discovery is not run by default checks".to_string(),
            vec![diagnostic("providerFree", "true")],
            Some(0),
        ),
        (_, ProviderHealthProbeKind::AuthStatus) | (_, ProviderHealthProbeKind::ModelList) => {
            let outcome = run_provider_api_probe(profile, ProviderApiProbeKind::ModelList)?;
            (
                if outcome.passed {
                    ProviderHealthStatus::Pass
                } else {
                    ProviderHealthStatus::Fail
                },
                outcome.message,
                outcome.diagnostics,
                outcome.latency_ms,
            )
        }
        (_, ProviderHealthProbeKind::StreamingFirstByte)
        | (_, ProviderHealthProbeKind::SimplePrompt) => {
            let outcome = run_provider_api_probe(profile, ProviderApiProbeKind::SimplePrompt)?;
            (
                if outcome.passed {
                    ProviderHealthStatus::Pass
                } else {
                    ProviderHealthStatus::Fail
                },
                outcome.message,
                outcome.diagnostics,
                outcome.latency_ms,
            )
        }
    };

    Ok(ProviderHealthProbeResult {
        health_record_id: RequestId::new(),
        provider_profile_id: profile.id.clone(),
        provider_kind: profile.kind,
        probe_kind,
        status,
        summary,
        latency_ms,
        checked_at_ms,
        expires_at_ms: Some(checked_at_ms + 15 * 60 * 1_000),
        diagnostics,
    })
}

fn build_health_summaries(
    profiles: &[ProviderProfile],
    records: &[ProviderHealthProbeResult],
) -> Vec<ProviderHealthSummary> {
    profiles
        .iter()
        .map(|profile| {
            let mut probe_results: Vec<_> = records
                .iter()
                .filter(|record| record.provider_profile_id == profile.id)
                .cloned()
                .collect();
            probe_results.sort_by_key(|record| probe_rank(record.probe_kind));
            let last_checked_at_ms = probe_results
                .iter()
                .map(|record| record.checked_at_ms)
                .max();
            let expires_at_ms = probe_results
                .iter()
                .filter_map(|record| record.expires_at_ms)
                .min();
            ProviderHealthSummary {
                profile: profile.summary(),
                overall_status: overall_health_status(&probe_results),
                last_checked_at_ms,
                expires_at_ms,
                probe_results,
            }
        })
        .collect()
}

fn deterministic_capability_probe_result(
    profile: &ProviderProfile,
    checked_at_ms: i64,
) -> ProviderCapabilityProbeResult {
    let (status, summary, capabilities, source, diagnostics) = match profile.kind {
        ProviderKind::Acp => match acp_config_from_options(&profile.provider_options) {
            Ok(Some(config)) => {
                let capabilities = acp_capabilities_from_config(&config);
                (
                    ProviderCapabilityProbeStatus::Pass,
                    "ACP capabilities projected from typed profile config without starting a provider process".to_string(),
                    capabilities,
                    "acp_profile_config".to_string(),
                    vec![
                        diagnostic("providerFree", "true"),
                        diagnostic("rawProviderPayloadStored", "false"),
                    ],
                )
            }
            Ok(None) => (
                ProviderCapabilityProbeStatus::Fail,
                "ACP profile is missing typed ACP configuration".to_string(),
                ProviderCapabilities::conservative(ProviderKind::Acp, "acp-capability-fallback"),
                "acp_config_missing".to_string(),
                vec![diagnostic("redacted", "true")],
            ),
            Err(error) => (
                ProviderCapabilityProbeStatus::Fail,
                "ACP profile configuration is invalid; conservative capabilities are in effect"
                    .to_string(),
                ProviderCapabilities::conservative(ProviderKind::Acp, "acp-capability-fallback"),
                "acp_config_invalid".to_string(),
                vec![
                    diagnostic("redacted", "true"),
                    diagnostic("errorCode", &error.code),
                ],
            ),
        },
        kind => (
            ProviderCapabilityProbeStatus::Unsupported,
            "Capability probing is currently implemented for ACP provider profiles only"
                .to_string(),
            ProviderCapabilities::conservative(kind, "capability-probe-unsupported"),
            "non_acp_static".to_string(),
            vec![diagnostic("providerFree", "true")],
        ),
    };

    ProviderCapabilityProbeResult {
        capability_record_id: RequestId::new(),
        provider_profile_id: profile.id.clone(),
        provider_kind: profile.kind,
        status,
        summary,
        capabilities,
        source,
        checked_at_ms,
        expires_at_ms: Some(checked_at_ms + 15 * 60 * 1_000),
        diagnostics,
    }
}

fn build_capability_summaries(
    profiles: &[ProviderProfile],
    records: &[ProviderCapabilityProbeResult],
    now_ms: i64,
) -> Vec<ProviderCapabilitySummary> {
    profiles
        .iter()
        .map(|profile| {
            let latest = records
                .iter()
                .find(|record| record.provider_profile_id == profile.id);
            let (status, effective_capabilities, capability_source, fresh, diagnostics) =
                effective_capability_state(profile, latest, now_ms);
            ProviderCapabilitySummary {
                profile: profile.summary(),
                status,
                effective_capabilities,
                capability_source,
                fresh,
                last_checked_at_ms: latest.map(|record| record.checked_at_ms),
                expires_at_ms: latest.and_then(|record| record.expires_at_ms),
                diagnostics,
            }
        })
        .collect()
}

fn effective_capability_state(
    profile: &ProviderProfile,
    latest: Option<&ProviderCapabilityProbeResult>,
    now_ms: i64,
) -> (
    ProviderCapabilityProbeStatus,
    ProviderCapabilities,
    String,
    bool,
    Vec<ProviderBindingMetadata>,
) {
    let fallback_source = if profile.kind == ProviderKind::Acp {
        "acp-foundation-static"
    } else {
        "capability-probe-unsupported"
    };
    let fallback = ProviderCapabilities::conservative(profile.kind, fallback_source);
    let Some(record) = latest else {
        return (
            ProviderCapabilityProbeStatus::Unknown,
            fallback,
            fallback_source.to_string(),
            false,
            vec![diagnostic("probeRequired", "true")],
        );
    };
    let fresh = record
        .expires_at_ms
        .is_none_or(|expires_at_ms| expires_at_ms > now_ms);
    if record.status == ProviderCapabilityProbeStatus::Pass && fresh {
        return (
            record.status,
            record.capabilities.clone(),
            record.source.clone(),
            true,
            record.diagnostics.clone(),
        );
    }
    let status = if !fresh {
        ProviderCapabilityProbeStatus::Stale
    } else {
        record.status
    };
    (
        status,
        fallback,
        fallback_source.to_string(),
        false,
        record.diagnostics.clone(),
    )
}

pub fn acp_capabilities_from_config(config: &AcpProviderConfig) -> ProviderCapabilities {
    let mut capabilities =
        ProviderCapabilities::conservative(ProviderKind::Acp, "acp_profile_config");
    capabilities.model_list = !config.models.is_empty();
    capabilities.dynamic_modes = !config.modes.is_empty();
    capabilities.session_persistence =
        acp_feature_enabled(config, &["session_persistence", "resume"]);
    capabilities.session_listing = acp_feature_enabled(config, &["session_listing", "sessions"]);
    capabilities.streaming = acp_feature_enabled(config, &["streaming", "agent_deltas"]);
    capabilities.mcp_servers = acp_feature_enabled(config, &["mcp_servers", "mcp"]);
    capabilities.slash_commands = acp_feature_enabled(config, &["slash_commands"]);
    capabilities.skills = acp_feature_enabled(config, &["skills"]);
    capabilities.reasoning_stream = acp_feature_enabled(config, &["reasoning", "reasoning_stream"]);
    capabilities.plan = acp_feature_enabled(config, &["plan", "plans"]);
    capabilities.tool_invocations =
        acp_feature_enabled(config, &["tool_calls", "tool_invocations", "tools"])
            && !all_tools_disabled(config);
    capabilities.permission_requests =
        acp_feature_enabled(config, &["permission_requests", "permissions"]);
    // Vibex hosts ACP form elicitation for every profile through the shared
    // runtime callback; this capability is not an agent-specific feature flag.
    capabilities.elicitation = true;
    capabilities.image_input = acp_feature_enabled(config, &["image_input", "images"]);
    capabilities.file_attachments =
        acp_feature_enabled(config, &["file_attachments", "attachments"]);
    capabilities.fork_rollback = acp_feature_enabled(config, &["fork_rollback"]);
    capabilities.interrupt = acp_feature_enabled(config, &["interrupt"]);
    capabilities.terminal_tools = config.terminal_tools
        || acp_feature_enabled(config, &["terminal_tools", "terminal", "terminals"]);
    capabilities.terminal_auth = config.terminal_auth
        || acp_feature_enabled(
            config,
            &["terminal_auth", "auth_terminal", "login_terminal"],
        );
    capabilities.terminal_activity_hooks =
        acp_feature_enabled(config, &["terminal_activity_hooks", "terminal_hooks"]);
    if acp_feature_enabled(config, &["goal", "goals", "goal_mode"]) {
        // Static floor only: the live `initialize` advertisement decides which
        // control verbs exist, and goal snapshots carry that vocabulary.
        capabilities.goal = vibex_core::GoalCapability::observe();
    }
    capabilities
}

fn acp_feature_enabled(config: &AcpProviderConfig, aliases: &[&str]) -> bool {
    config.features.iter().any(|feature| {
        let normalized = normalize_capability_token(feature);
        aliases
            .iter()
            .any(|alias| normalized == normalize_capability_token(alias))
    })
}

fn all_tools_disabled(config: &AcpProviderConfig) -> bool {
    config.disabled_tools.iter().any(|tool| {
        let normalized = normalize_capability_token(tool);
        matches!(normalized.as_str(), "*" | "all" | "tools" | "tool_calls")
    })
}

fn normalize_capability_token(value: &str) -> String {
    value.trim().to_ascii_lowercase().replace(['-', ' '], "_")
}

fn overall_health_status(records: &[ProviderHealthProbeResult]) -> ProviderHealthStatus {
    if records.is_empty() {
        return ProviderHealthStatus::Unknown;
    }
    if records
        .iter()
        .any(|record| record.status == ProviderHealthStatus::Fail)
    {
        return ProviderHealthStatus::Fail;
    }
    if records
        .iter()
        .any(|record| record.status == ProviderHealthStatus::Warn)
    {
        return ProviderHealthStatus::Warn;
    }
    if records
        .iter()
        .any(|record| record.status == ProviderHealthStatus::Unknown)
    {
        return ProviderHealthStatus::Unknown;
    }
    if records
        .iter()
        .any(|record| record.status == ProviderHealthStatus::Pass)
    {
        return ProviderHealthStatus::Pass;
    }
    ProviderHealthStatus::Unsupported
}

fn build_usage_summaries(
    profiles: &[&ProviderProfile],
    records: &[ProviderUsageRecord],
    include_empty: bool,
) -> Vec<ProviderUsageSummary> {
    profiles
        .iter()
        .filter_map(|profile| {
            let balances: Vec<_> = records
                .iter()
                .filter(|record| record.provider_profile_id == profile.id)
                .map(|record| ProviderUsageBalance {
                    unit: record.unit,
                    label: record.label.clone(),
                    used: record.used,
                    limit_value: record.limit_value,
                    remaining: record.remaining,
                    window: record.window.clone(),
                    recorded_at_ms: record.recorded_at_ms,
                })
                .collect();
            if balances.is_empty() && !include_empty {
                return None;
            }
            let latest_recorded_at_ms = balances.iter().map(|balance| balance.recorded_at_ms).max();
            Some(ProviderUsageSummary {
                profile: profile.summary(),
                balances,
                latest_recorded_at_ms,
            })
        })
        .collect()
}

fn build_failover_recommendations(
    selected_profiles: &[&ProviderProfile],
    all_profiles: &[ProviderProfile],
    health: &[ProviderHealthSummary],
    usage: &[ProviderUsageSummary],
) -> Vec<ProviderFailoverRecommendation> {
    let health_by_profile: HashMap<_, _> = health
        .iter()
        .map(|summary| (summary.profile.id.as_str(), summary))
        .collect();
    let usage_by_profile: HashMap<_, _> = usage
        .iter()
        .map(|summary| (summary.profile.id.as_str(), summary))
        .collect();
    let now = unix_timestamp_ms();

    selected_profiles
        .iter()
        .map(|profile| {
            let source_health = health_by_profile.get(profile.id.as_str()).copied();
            let source_usage = usage_by_profile.get(profile.id.as_str()).copied();
            let mut reasons = recommendation_reasons(profile, source_health, source_usage, now);

            if reasons.is_empty() {
                return ProviderFailoverRecommendation {
                    recommendation_id: RequestId::new(),
                    source_profile: profile.summary(),
                    candidate_profile: None,
                    status: ProviderFailoverRecommendationStatus::NoAction,
                    reasons,
                    confidence: 0.0,
                    message: "Current profile has no failover recommendation".to_string(),
                    created_at_ms: now,
                };
            }

            let candidate = all_profiles.iter().find(|candidate| {
                candidate.id != profile.id
                    && candidate.kind == profile.kind
                    && candidate.status == ProviderProfileStatus::Enabled
                    && is_better_candidate(
                        health_by_profile.get(candidate.id.as_str()).copied(),
                        usage_by_profile.get(candidate.id.as_str()).copied(),
                    )
            });

            if let Some(candidate) = candidate {
                reasons.push(ProviderFailoverRecommendationReason::CandidateAvailable);
                ProviderFailoverRecommendation {
                    recommendation_id: RequestId::new(),
                    source_profile: profile.summary(),
                    candidate_profile: Some(candidate.summary()),
                    status: ProviderFailoverRecommendationStatus::Recommended,
                    reasons,
                    confidence: 0.72,
                    message: format!(
                        "Consider switching to {} after user review; automatic failover is disabled",
                        candidate.display_name
                    ),
                    created_at_ms: now,
                }
            } else {
                reasons.push(ProviderFailoverRecommendationReason::NoCandidate);
                ProviderFailoverRecommendation {
                    recommendation_id: RequestId::new(),
                    source_profile: profile.summary(),
                    candidate_profile: None,
                    status: ProviderFailoverRecommendationStatus::Blocked,
                    reasons,
                    confidence: 0.25,
                    message: "Profile has risk signals, but no same-kind enabled candidate is ready".to_string(),
                    created_at_ms: now,
                }
            }
        })
        .collect()
}

fn recommendation_reasons(
    profile: &ProviderProfile,
    health: Option<&ProviderHealthSummary>,
    usage: Option<&ProviderUsageSummary>,
    now: i64,
) -> Vec<ProviderFailoverRecommendationReason> {
    let mut reasons = Vec::new();
    if profile.status == ProviderProfileStatus::Disabled {
        reasons.push(ProviderFailoverRecommendationReason::DisabledProfile);
    }
    if health.is_none_or(|summary| summary.overall_status == ProviderHealthStatus::Unknown) {
        reasons.push(ProviderFailoverRecommendationReason::StaleHealth);
    }
    if health.is_some_and(|summary| summary.overall_status == ProviderHealthStatus::Fail) {
        reasons.push(ProviderFailoverRecommendationReason::FailingHealth);
    }
    if health.is_some_and(|summary| {
        summary.probe_results.iter().any(|record| {
            record.probe_kind == ProviderHealthProbeKind::AuthStatus
                && record.status == ProviderHealthStatus::Fail
        })
    }) {
        reasons.push(ProviderFailoverRecommendationReason::MissingAuth);
    }
    if health
        .and_then(|summary| summary.expires_at_ms)
        .is_some_and(|expires| expires < now)
    {
        reasons.push(ProviderFailoverRecommendationReason::StaleHealth);
    }
    if usage.is_some_and(usage_exhausted) {
        reasons.push(ProviderFailoverRecommendationReason::UsageExhausted);
    }
    reasons.sort_by_key(|reason| format!("{reason:?}"));
    reasons.dedup();
    reasons
}

fn is_better_candidate(
    health: Option<&ProviderHealthSummary>,
    usage: Option<&ProviderUsageSummary>,
) -> bool {
    let healthy = health.is_some_and(|summary| {
        matches!(
            summary.overall_status,
            ProviderHealthStatus::Pass | ProviderHealthStatus::Warn
        )
    });
    healthy && !usage.is_some_and(usage_exhausted)
}

fn usage_exhausted(summary: &ProviderUsageSummary) -> bool {
    summary.balances.iter().any(|balance| {
        balance.remaining.is_some_and(|remaining| remaining <= 0.0)
            || balance
                .used
                .zip(balance.limit_value)
                .is_some_and(|(used, limit)| limit > 0.0 && used >= limit)
    })
}

fn probe_rank(kind: ProviderHealthProbeKind) -> u8 {
    match kind {
        ProviderHealthProbeKind::BinaryExists => 0,
        ProviderHealthProbeKind::Version => 1,
        ProviderHealthProbeKind::AuthStatus => 2,
        ProviderHealthProbeKind::ModelList => 3,
        ProviderHealthProbeKind::StreamingFirstByte => 4,
        ProviderHealthProbeKind::SimplePrompt => 5,
    }
}

fn diagnostic(key: impl Into<String>, value: impl Into<String>) -> ProviderBindingMetadata {
    ProviderBindingMetadata {
        key: key.into(),
        value: value.into(),
    }
}

fn secret_env_fields(profile: &ProviderProfile) -> Vec<ProviderInjectionField> {
    let mut fields: Vec<_> = profile
        .secrets
        .iter()
        .map(|secret| ProviderInjectionField {
            key: secret.lookup_key.clone(),
            value: secret.redacted_hint.clone(),
            secret: true,
            source: format!("{:?}", secret.backend).to_lowercase(),
        })
        .collect();

    if fields.is_empty()
        && let Some((key, label)) = default_secret_env(agent_model_provider_kind(&profile.agent_id))
    {
        fields.push(ProviderInjectionField {
            key: key.to_string(),
            value: format!("<{} placeholder>", label),
            secret: true,
            source: "placeholder".to_string(),
        });
    }
    fields
}

fn acp_cli_fields(config: &AcpProviderConfig) -> Vec<ProviderInjectionField> {
    let mut fields = vec![ProviderInjectionField {
        key: "command".to_string(),
        value: config.command.clone(),
        secret: false,
        source: "acp_config".to_string(),
    }];
    fields.extend(
        config
            .args
            .iter()
            .enumerate()
            .map(|(index, arg)| ProviderInjectionField {
                key: format!("arg[{index}]"),
                value: arg.clone(),
                secret: false,
                source: "acp_config".to_string(),
            }),
    );
    fields
}

fn acp_env_fields(config: &AcpProviderConfig) -> Vec<ProviderInjectionField> {
    config
        .env
        .iter()
        .map(|reference| {
            let (value, secret, source) = match reference.source {
                AcpProviderEnvSource::Literal => (
                    reference.value.clone().unwrap_or_default(),
                    false,
                    "acp_literal",
                ),
                AcpProviderEnvSource::ProcessEnvironment => {
                    ("<process environment>".to_string(), true, "acp_process_env")
                }
                AcpProviderEnvSource::SecretReference => (
                    if reference.redacted_hint.trim().is_empty() {
                        "<secret reference>".to_string()
                    } else {
                        reference.redacted_hint.clone()
                    },
                    true,
                    "acp_secret_reference",
                ),
            };
            ProviderInjectionField {
                key: reference.key.clone(),
                value,
                secret,
                source: source.to_string(),
            }
        })
        .collect()
}

fn provider_overlay_preview(
    profile: &ProviderProfile,
    acp_config: Option<&AcpProviderConfig>,
) -> String {
    if let Some(config) = acp_config {
        return serde_json::json!({
            "provider": profile.kind.to_string(),
            "profileId": profile.id.as_str(),
            "acp": {
                "command": config.command,
                "args": config.args.len(),
                "cwdTemplate": config.cwd_template,
                "env": "redacted",
            }
        })
        .to_string();
    }
    serde_json::json!({
        "provider": profile.kind.to_string(),
        "profileId": profile.id.as_str(),
        "secrets": "redacted",
    })
    .to_string()
}

fn default_secret_env(kind: ProviderKind) -> Option<(&'static str, &'static str)> {
    match kind {
        ProviderKind::Codex => Some(("OPENAI_API_KEY", "missing api key")),
        ProviderKind::Claude => Some(("ANTHROPIC_API_KEY", "missing auth token")),
        ProviderKind::Acp => None,
    }
}

fn default_endpoint(kind: ProviderKind) -> Option<String> {
    match kind {
        ProviderKind::Codex => Some("https://api.openai.invalid/v1".to_string()),
        ProviderKind::Claude => Some("https://api.anthropic.invalid".to_string()),
        ProviderKind::Acp => None,
    }
}

fn push_optional_field(
    fields: &mut Vec<ProviderInjectionField>,
    key: &str,
    value: Option<String>,
    secret: bool,
    source: &str,
) {
    if let Some(value) = value {
        fields.push(ProviderInjectionField {
            key: key.to_string(),
            value,
            secret,
            source: source.to_string(),
        });
    }
}

fn normalize_mcp_create_request(mut request: McpServerCreateRequest) -> McpServerCreateRequest {
    let now = unix_timestamp_ms();
    request.provider_matrix = request
        .provider_matrix
        .into_iter()
        .map(|entry| McpServerProviderMatrix {
            provider_kind: entry.provider_kind,
            enabled: entry.enabled,
            updated_at_ms: now,
        })
        .collect();
    request
}

fn validate_mcp_create_request(request: &McpServerCreateRequest) -> VibexResult<()> {
    validate_mcp_display_name(&request.display_name)?;
    match request.transport_kind {
        McpServerTransportKind::Stdio => {
            if request
                .command
                .as_deref()
                .is_none_or(|command| command.trim().is_empty())
            {
                return Err(VibexError::validation(
                    "mcp_server_stdio_command_missing",
                    "stdio MCP servers require a command",
                ));
            }
        }
        McpServerTransportKind::Http | McpServerTransportKind::Sse => {
            validate_mcp_url(request.url.as_deref())?;
        }
    }
    Ok(())
}

fn validate_mcp_server_record(server: &McpServer) -> VibexResult<()> {
    validate_mcp_display_name(&server.display_name)?;
    match server.transport_kind {
        McpServerTransportKind::Stdio => {
            if server
                .command
                .as_deref()
                .is_none_or(|command| command.trim().is_empty())
            {
                return Err(VibexError::validation(
                    "mcp_server_stdio_command_missing",
                    "stdio MCP servers require a command",
                ));
            }
        }
        McpServerTransportKind::Http | McpServerTransportKind::Sse => {
            validate_mcp_url(server.url.as_deref())?;
        }
    }
    Ok(())
}

fn validate_mcp_server_result(server: &McpServer) -> McpServerValidationResult {
    let checked_at_ms = unix_timestamp_ms();
    if server.display_name.trim().is_empty() {
        return mcp_validation_result(
            McpServerValidationStatus::Fail,
            "mcp_server_name_empty",
            "MCP server display name must not be empty",
            checked_at_ms,
        );
    }
    match server.transport_kind {
        McpServerTransportKind::Stdio
            if server
                .command
                .as_deref()
                .is_none_or(|command| command.trim().is_empty()) =>
        {
            mcp_validation_result(
                McpServerValidationStatus::Fail,
                "mcp_server_stdio_command_missing",
                "stdio MCP server command is missing; no process was started",
                checked_at_ms,
            )
        }
        McpServerTransportKind::Http | McpServerTransportKind::Sse
            if !mcp_url_shape_is_valid(server.url.as_deref()) =>
        {
            mcp_validation_result(
                McpServerValidationStatus::Fail,
                "mcp_server_url_invalid",
                "HTTP/SSE MCP server URL must start with http:// or https://; no network request was made",
                checked_at_ms,
            )
        }
        _ => {
            let mut result = mcp_validation_result(
                McpServerValidationStatus::Pass,
                "mcp_server_validation_passed",
                "MCP server metadata passed deterministic local validation; no process or network was used",
                checked_at_ms,
            );
            result
                .diagnostics
                .push(diagnostic("noProcessOrNetwork", "true"));
            result
        }
    }
}

fn mcp_validation_result(
    status: McpServerValidationStatus,
    code: impl Into<String>,
    message: impl Into<String>,
    checked_at_ms: i64,
) -> McpServerValidationResult {
    McpServerValidationResult {
        status,
        code: code.into(),
        message: message.into(),
        diagnostics: vec![diagnostic("deterministic", "true")],
        checked_at_ms,
    }
}

fn validate_mcp_display_name(display_name: &str) -> VibexResult<()> {
    if display_name.trim().is_empty() {
        return Err(VibexError::validation(
            "mcp_server_name_empty",
            "MCP server display name must not be empty",
        ));
    }
    Ok(())
}

fn validate_mcp_url(url: Option<&str>) -> VibexResult<()> {
    if mcp_url_shape_is_valid(url) {
        return Ok(());
    }
    Err(VibexError::validation(
        "mcp_server_url_invalid",
        "HTTP/SSE MCP servers require an http:// or https:// URL",
    ))
}

fn mcp_url_shape_is_valid(url: Option<&str>) -> bool {
    let Some(url) = url.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    rest.is_some_and(|value| !value.trim_matches('/').is_empty() && !value.contains(' '))
}

fn format_mcp_preview_entry(server: &McpServer, provider_kind: ProviderKind) -> String {
    let secret_refs = if server.secret_references.is_empty() {
        "no secret references".to_string()
    } else {
        server
            .secret_references
            .iter()
            .map(|secret| {
                format!(
                    "{}:{}={}",
                    format!("{:?}", secret.target).to_lowercase(),
                    secret.lookup_key,
                    secret.redacted_hint
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "{} ({}) -> {}; {}",
        server.display_name, server.transport_kind, provider_kind, secret_refs
    )
}

fn normalize_skill_create_request(mut request: SkillCreateRequest) -> SkillCreateRequest {
    let now = unix_timestamp_ms();
    request.provider_matrix = request
        .provider_matrix
        .into_iter()
        .map(|entry| SkillProviderMatrix {
            provider_kind: entry.provider_kind,
            enabled: entry.enabled,
            updated_at_ms: now,
        })
        .collect();
    request
}

fn validate_skill_create_request(request: &SkillCreateRequest) -> VibexResult<()> {
    validate_skill_display_name(&request.display_name)?;
    validate_skill_metadata(
        request.source_kind,
        request.source_uri.as_deref(),
        request.description.as_deref(),
        request.content_preview.as_deref(),
        request.body.as_deref(),
    )
}

fn validate_skill_record(skill: &Skill) -> VibexResult<()> {
    validate_skill_display_name(&skill.display_name)?;
    validate_skill_metadata(
        skill.source_kind,
        skill.source_uri.as_deref(),
        skill.description.as_deref(),
        skill.content_preview.as_deref(),
        skill.body.as_deref(),
    )
}

fn validate_skill_metadata(
    source_kind: SkillSourceKind,
    source_uri: Option<&str>,
    description: Option<&str>,
    content_preview: Option<&str>,
    body: Option<&str>,
) -> VibexResult<()> {
    if source_kind == SkillSourceKind::Manual
        && description.is_none_or(|value| value.trim().is_empty())
        && content_preview.is_none_or(|value| value.trim().is_empty())
        && body.is_none_or(|value| value.trim().is_empty())
    {
        return Err(VibexError::validation(
            "skill_manual_content_missing",
            "manual Skills require a description, content preview, or body",
        ));
    }
    if source_kind != SkillSourceKind::Manual && !skill_source_uri_shape_is_valid(source_uri) {
        return Err(VibexError::validation(
            "skill_source_uri_invalid",
            "Skill source URI shape is invalid; no network or filesystem read was used",
        ));
    }
    Ok(())
}

fn validate_skill_result(skill: &Skill) -> SkillValidationResult {
    let checked_at_ms = unix_timestamp_ms();
    if skill.display_name.trim().is_empty() {
        return skill_validation_result(
            SkillValidationStatus::Fail,
            "skill_name_empty",
            "Skill display name must not be empty",
            checked_at_ms,
        );
    }
    if skill.source_kind == SkillSourceKind::Manual
        && skill
            .description
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        && skill
            .content_preview
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        && skill
            .body
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
    {
        return skill_validation_result(
            SkillValidationStatus::Fail,
            "skill_manual_content_missing",
            "Manual Skill is missing a description, content preview, or body",
            checked_at_ms,
        );
    }
    if skill.source_kind != SkillSourceKind::Manual
        && !skill_source_uri_shape_is_valid(skill.source_uri.as_deref())
    {
        return skill_validation_result(
            SkillValidationStatus::Fail,
            "skill_source_uri_invalid",
            "Skill source URI must be metadata-shaped; no fetch, clone, or folder scan was run",
            checked_at_ms,
        );
    }
    let mut result = skill_validation_result(
        SkillValidationStatus::Pass,
        "skill_validation_passed",
        "Skill metadata passed deterministic local validation; no network, clone, folder read, or native write was used",
        checked_at_ms,
    );
    result
        .diagnostics
        .push(diagnostic("noNetworkOrNativeWrite", "true"));
    result
}

fn skill_validation_result(
    status: SkillValidationStatus,
    code: impl Into<String>,
    message: impl Into<String>,
    checked_at_ms: i64,
) -> SkillValidationResult {
    SkillValidationResult {
        status,
        code: code.into(),
        message: message.into(),
        diagnostics: vec![diagnostic("deterministic", "true")],
        checked_at_ms,
    }
}

fn validate_skill_display_name(display_name: &str) -> VibexResult<()> {
    if display_name.trim().is_empty() {
        return Err(VibexError::validation(
            "skill_name_empty",
            "Skill display name must not be empty",
        ));
    }
    Ok(())
}

fn skill_source_uri_shape_is_valid(source_uri: Option<&str>) -> bool {
    let Some(source_uri) = source_uri.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    if source_uri.contains('\n') || source_uri.contains('\r') {
        return false;
    }
    source_uri.starts_with("https://")
        || source_uri.starts_with("http://")
        || source_uri.starts_with("git@")
        || source_uri.starts_with("file://")
        || source_uri.starts_with("/")
        || source_uri.starts_with("./")
        || source_uri.starts_with("../")
        || source_uri.contains('/')
}

fn validate_prompt_create_request(request: &PromptCreateRequest) -> VibexResult<()> {
    validate_prompt_display_name(&request.display_name)?;
    validate_prompt_body(&request.body)
}

fn validate_prompt_record(prompt: &Prompt) -> VibexResult<()> {
    validate_prompt_display_name(&prompt.display_name)?;
    validate_prompt_body(&prompt.body)
}

fn validate_prompt_result(prompt: &Prompt) -> PromptValidationResult {
    let checked_at_ms = unix_timestamp_ms();
    if prompt.display_name.trim().is_empty() {
        return prompt_validation_result(
            PromptValidationStatus::Fail,
            "prompt_name_empty",
            "Prompt display name must not be empty",
            checked_at_ms,
        );
    }
    if prompt.body.trim().is_empty() {
        return prompt_validation_result(
            PromptValidationStatus::Fail,
            "prompt_body_empty",
            "Prompt body must not be empty",
            checked_at_ms,
        );
    }
    let mut result = prompt_validation_result(
        PromptValidationStatus::Pass,
        "prompt_validation_passed",
        "Prompt metadata passed deterministic local validation",
        checked_at_ms,
    );
    result
        .diagnostics
        .push(diagnostic("noNativePromptWrite", "true"));
    result
}

fn prompt_validation_result(
    status: PromptValidationStatus,
    code: impl Into<String>,
    message: impl Into<String>,
    checked_at_ms: i64,
) -> PromptValidationResult {
    PromptValidationResult {
        status,
        code: code.into(),
        message: message.into(),
        diagnostics: vec![diagnostic("deterministic", "true")],
        checked_at_ms,
    }
}

fn validate_prompt_display_name(display_name: &str) -> VibexResult<()> {
    if display_name.trim().is_empty() {
        return Err(VibexError::validation(
            "prompt_name_empty",
            "Prompt display name must not be empty",
        ));
    }
    Ok(())
}

fn validate_prompt_body(body: &str) -> VibexResult<()> {
    if body.trim().is_empty() {
        return Err(VibexError::validation(
            "prompt_body_empty",
            "Prompt body must not be empty",
        ));
    }
    Ok(())
}

fn validate_hook_display_name(display_name: &str) -> VibexResult<()> {
    if display_name.trim().is_empty() {
        return Err(VibexError::validation(
            "hook_name_empty",
            "Hook display name must not be empty",
        ));
    }
    Ok(())
}

fn build_hook_install_preview(hook: &Hook, target_path: Option<String>) -> HookInstallPreview {
    let target_path = target_path.unwrap_or_else(|| match hook.provider_kind {
        ProviderKind::Claude => "~/.claude/settings.json".to_string(),
        ProviderKind::Codex => "~/.codex/config.toml".to_string(),
        ProviderKind::Acp => "~/.vibex/acp-hooks.json".to_string(),
    });
    let marker = hook.managed_marker.clone();
    HookInstallPreview {
        preview_id: RequestId::new(),
        hook_id: hook.id.clone(),
        target_path: target_path.clone(),
        marker: marker.clone(),
        redacted_preview: format!(
            "preview only for {} {} hook at {}; future install is marker-based and removes only {} blocks; command={}",
            hook.provider_kind,
            format!("{:?}", hook.event_kind).to_lowercase(),
            target_path,
            marker,
            hook.command_preview
                .as_deref()
                .unwrap_or("<not configured>")
        ),
        created_at_ms: unix_timestamp_ms(),
    }
}

fn format_skill_preview_entry(skill: &Skill, provider_kind: ProviderKind) -> String {
    format!(
        "Skill: {} ({:?}) -> {}; scope={:?}",
        skill.display_name, skill.source_kind, provider_kind, skill.scope_kind
    )
}

fn format_prompt_preview_entry(prompt: &Prompt) -> String {
    format!(
        "Prompt: {} ({:?}); scope={:?}; content stored in Vibex",
        prompt.display_name, prompt.kind, prompt.scope_kind
    )
}

fn validate_display_name(display_name: &str) -> VibexResult<()> {
    if display_name.trim().is_empty() {
        return Err(VibexError::validation(
            "provider_profile_name_empty",
            "provider profile display name must not be empty",
        ));
    }
    Ok(())
}

fn agent_definitions(conn: &vibex_db::DbConnection) -> VibexResult<Vec<AgentDefinition>> {
    let mut definitions = builtin_agent_definitions();
    definitions.extend(
        CustomAgentDefinitionRepository::list(conn)?
            .iter()
            .filter_map(custom_agent_definition),
    );
    Ok(definitions)
}

fn agent_definition(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
) -> VibexResult<Option<AgentDefinition>> {
    if let Some(definition) = builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.id == *agent_id)
    {
        return Ok(Some(definition));
    }
    Ok(CustomAgentDefinitionRepository::get(conn, agent_id)?
        .as_ref()
        .and_then(custom_agent_definition))
}

fn require_agent_definition(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
) -> VibexResult<AgentDefinition> {
    agent_definition(conn, agent_id)?.ok_or_else(|| {
        VibexError::validation("agent_not_found", "Agent was not found")
            .with_diagnostic("agentId", agent_id.as_str())
    })
}

fn validate_profile_agent_kind(
    conn: &vibex_db::DbConnection,
    agent_id: Option<&AgentId>,
    provider_kind: ProviderKind,
) -> VibexResult<()> {
    let Some(agent_id) = agent_id else {
        return Ok(());
    };
    // ACP profiles are also the typed launch boundary for persisted custom
    // Agents; their identity is validated by the calling catalog service.
    if provider_kind == ProviderKind::Acp {
        return Ok(());
    }
    require_agent_definition(conn, agent_id)?;
    let configuration_kind = agent_model_provider_kind(agent_id);
    if provider_kind != ProviderKind::Acp && provider_kind != configuration_kind {
        return Err(VibexError::validation(
            "provider_profile_kind_mismatch",
            "provider profile kind is not supported by the Agent configuration",
        )
        .with_diagnostic("agentId", agent_id.as_str())
        .with_diagnostic("providerKind", provider_kind.to_string())
        .with_diagnostic("configurationProviderKind", configuration_kind.to_string()));
    }
    Ok(())
}

fn agent_configuration_provider_kind(_agent_id: &AgentId) -> ProviderKind {
    ProviderKind::Acp
}

fn agent_model_provider_kind(agent_id: &AgentId) -> ProviderKind {
    match agent_id.as_str() {
        "claude" => ProviderKind::Claude,
        "codex" => ProviderKind::Codex,
        _ => ProviderKind::Acp,
    }
}

fn require_agent_profile(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
    provider_profile_id: &ProviderProfileId,
) -> VibexResult<ProviderProfile> {
    require_agent_definition(conn, agent_id)?;
    let profile = ProviderProfileRepository::get(conn, provider_profile_id)?.ok_or_else(|| {
        VibexError::validation(
            "provider_profile_not_found",
            "provider profile was not found",
        )
        .with_diagnostic("providerProfileId", provider_profile_id.as_str())
    })?;
    if profile.agent_id != *agent_id {
        return Err(VibexError::validation(
            "provider_profile_agent_mismatch",
            "provider profile belongs to another agent",
        )
        .with_diagnostic("agentId", agent_id.as_str())
        .with_diagnostic("profileAgentId", profile.agent_id.as_str())
        .with_diagnostic("providerProfileId", provider_profile_id.as_str()));
    }
    Ok(profile)
}

fn editable_profile_secret_kind(profile: &ProviderProfile) -> ProviderSecretKind {
    profile
        .secrets
        .iter()
        .find(|secret| secret.backend != ProviderSecretBackend::Placeholder)
        .or_else(|| profile.secrets.first())
        .map(|secret| secret.secret_kind)
        .unwrap_or_else(|| {
            default_editable_secret_kind(agent_model_provider_kind(&profile.agent_id))
        })
}

fn default_editable_secret_kind(kind: ProviderKind) -> ProviderSecretKind {
    match kind {
        ProviderKind::Codex => ProviderSecretKind::ApiKey,
        ProviderKind::Claude | ProviderKind::Acp => ProviderSecretKind::AuthToken,
    }
}

fn editable_profile_secret_display_label(
    profile: &ProviderProfile,
    secret_kind: ProviderSecretKind,
) -> String {
    profile
        .secrets
        .iter()
        .find(|secret| secret.secret_kind == secret_kind && !secret.display_label.trim().is_empty())
        .map(|secret| secret.display_label.clone())
        .or_else(|| {
            if agent_model_provider_kind(&profile.agent_id) == ProviderKind::Codex {
                provider_option_value(&profile.provider_options, CODEX_API_KEY_ENV_OPTION_KEY)
            } else {
                None
            }
        })
        .or_else(|| {
            default_editable_secret_label(agent_model_provider_kind(&profile.agent_id))
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "API Key".to_string())
}

fn default_editable_secret_label(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::Codex => Some("OPENAI_API_KEY"),
        ProviderKind::Claude => Some("ANTHROPIC_API_KEY"),
        ProviderKind::Acp => Some("OPENCODE_AUTH_TOKEN"),
    }
}

fn preferred_editable_profile_secret(
    profile: &ProviderProfile,
    secret_kind: ProviderSecretKind,
) -> Option<&ProviderSecretReference> {
    profile
        .secrets
        .iter()
        .find(|secret| {
            secret.secret_kind == secret_kind
                && secret.backend != ProviderSecretBackend::Placeholder
        })
        .or_else(|| {
            profile
                .secrets
                .iter()
                .find(|secret| secret.secret_kind == secret_kind)
        })
}

fn build_agent_model_provider_secret_value_response(
    agent_id: AgentId,
    profile: &ProviderProfile,
) -> VibexResult<AgentModelProviderProfileSecretValueResponse> {
    let secret_kind = editable_profile_secret_kind(profile);
    let display_label = editable_profile_secret_display_label(profile, secret_kind);
    let reference = preferred_editable_profile_secret(profile, secret_kind);
    let value = reference
        .map(secrets::resolve_provider_secret)
        .transpose()?
        .flatten();

    Ok(AgentModelProviderProfileSecretValueResponse {
        agent_id,
        provider_profile_id: profile.id.clone(),
        secret_kind,
        backend: reference
            .map(|secret| secret.backend)
            .unwrap_or(ProviderSecretBackend::Placeholder),
        setup_state: reference
            .map(|secret| secret.setup_state)
            .unwrap_or(ProviderSecretSetupState::Missing),
        lookup_key: reference.map(|secret| secret.lookup_key.clone()),
        display_label,
        redacted_hint: reference
            .map(|secret| secret.redacted_hint.clone())
            .unwrap_or_else(|| "not configured".to_string()),
        value,
        updated_at_ms: reference
            .map(|secret| secret.updated_at_ms)
            .unwrap_or(profile.updated_at_ms),
    })
}

fn require_failover_agent_profile(
    conn: &vibex_db::DbConnection,
    agent_id: &AgentId,
    provider_profile_id: &ProviderProfileId,
) -> VibexResult<ProviderProfile> {
    require_agent_definition(conn, agent_id)?;
    let profile = ProviderProfileRepository::get(conn, provider_profile_id)?.ok_or_else(|| {
        VibexError::validation(
            "provider_profile_not_found",
            "provider profile was not found",
        )
        .with_diagnostic("providerProfileId", provider_profile_id.as_str())
    })?;
    if profile.agent_id != *agent_id {
        return Err(VibexError::validation(
            "failover_profile_agent_mismatch",
            "failover candidate belongs to another agent",
        )
        .with_diagnostic("agentId", agent_id.as_str())
        .with_diagnostic("profileAgentId", profile.agent_id.as_str())
        .with_diagnostic("providerProfileId", provider_profile_id.as_str()));
    }
    Ok(profile)
}

fn visible_model_provider_profiles(
    conn: &vibex_db::DbConnection,
    profiles: Vec<ProviderProfile>,
) -> VibexResult<Vec<ProviderProfile>> {
    Ok(profiles
        .into_iter()
        .filter(|profile| !is_internal_provider_profile(conn, profile))
        .collect())
}

/// Whether a Profile is machinery rather than something a reader added.
///
/// Used by the list filters on both shapes: the legacy list drops these, and the
/// shared list asks the same question of the row each shared record projects from.
pub(crate) fn is_internal_profile_for_listing(profile: &ProviderProfile) -> bool {
    is_local_default_profile(&profile.id)
        || matches!(
            provider_option_value(&profile.provider_options, INTERNAL_PROFILE_ROLE_OPTION_KEY)
                .as_deref(),
            Some(INTERNAL_AGENT_RUNTIME_PROFILE_ROLE) | Some(GATEWAY_PROFILE_ROLE)
        )
}

fn is_internal_provider_profile(conn: &vibex_db::DbConnection, profile: &ProviderProfile) -> bool {
    is_local_default_profile(&profile.id)
        || matches!(
            provider_option_value(&profile.provider_options, INTERNAL_PROFILE_ROLE_OPTION_KEY)
                .as_deref(),
            Some(INTERNAL_AGENT_RUNTIME_PROFILE_ROLE) | Some(GATEWAY_PROFILE_ROLE)
        )
        || is_legacy_seeded_agent_runtime_profile(conn, profile)
}

fn is_legacy_seeded_agent_runtime_profile(
    conn: &vibex_db::DbConnection,
    profile: &ProviderProfile,
) -> bool {
    if profile.kind != ProviderKind::Acp
        || profile.status != ProviderProfileStatus::Enabled
        || profile.account_alias.is_some()
        || profile.base_url.is_some()
        || profile.default_model.is_some()
        || !profile.configured_models.is_empty()
        || !profile.secrets.is_empty()
        || profile.provider_options.entries.len() != 1
        || profile.provider_options.entries[0].key.trim() != ACP_CONFIG_OPTION_KEY
    {
        return false;
    }
    let Ok(definition) = require_agent_definition(conn, &profile.agent_id) else {
        return false;
    };
    profile.display_name == format!("{} ACP", definition.label)
        && acp_config_from_options(&profile.provider_options)
            .ok()
            .flatten()
            .is_some_and(|config| {
                default_acp_runtime_config_for_agent(conn, &profile.agent_id)
                    .is_ok_and(|default| same_acp_runtime_command(&config, &default))
            })
}

fn same_acp_runtime_command(left: &AcpProviderConfig, right: &AcpProviderConfig) -> bool {
    left.command == right.command && left.args == right.args
}

fn build_agent_model_provider_profiles(
    agent_id: AgentId,
    profiles: Vec<ProviderProfile>,
    default_profile_id: Option<&ProviderProfileId>,
    failover: &[AgentModelProviderFailoverEntry],
    display_order: &[AgentModelProviderDisplayOrderEntry],
) -> Vec<AgentModelProviderProfile> {
    let failover_by_profile = failover
        .iter()
        .map(|entry| (entry.provider_profile_id.clone(), entry))
        .collect::<HashMap<_, _>>();
    let display_order_by_profile = display_order
        .iter()
        .map(|entry| (entry.provider_profile_id.clone(), entry.order_index))
        .collect::<HashMap<_, _>>();
    let mut profiles = profiles
        .into_iter()
        .filter(|profile| profile.agent_id == agent_id)
        .map(|profile| {
            let failover_entry = failover_by_profile.get(&profile.id);
            let display_order_index = display_order_by_profile.get(&profile.id).copied();
            AgentModelProviderProfile {
                is_default: default_profile_id.is_some_and(|id| id == &profile.id),
                failover_order_index: failover_entry.map(|entry| entry.order_index),
                in_failover_queue: failover_entry.is_some_and(|entry| entry.enabled),
                display_order_index,
                profile,
            }
        })
        .collect::<Vec<_>>();
    profiles.sort_by_key(|entry| {
        (
            entry.display_order_index.is_none(),
            entry.display_order_index.unwrap_or(i64::MAX),
            std::cmp::Reverse(entry.profile.updated_at_ms),
            entry.profile.id.as_str().to_string(),
        )
    });
    profiles
}

fn global_default_scope() -> ProviderProfileDefaultScope {
    ProviderProfileDefaultScope {
        kind: ProviderDefaultScopeKind::Global,
        project_id: None,
        workspace_id: None,
    }
}

fn diagnostic_url(value: &str) -> String {
    value.to_string()
}

fn validate_agent_label(label: &str) -> VibexResult<()> {
    let label = label.trim();
    if label.is_empty() {
        return Err(VibexError::validation(
            "agent_label_empty",
            "agent label must not be empty",
        ));
    }
    if label.len() > 80 {
        return Err(VibexError::validation(
            "agent_label_too_long",
            "agent label must be 80 characters or fewer",
        ));
    }
    Ok(())
}

fn validate_default_scope(scope: &ProviderProfileDefaultScope) -> VibexResult<()> {
    match scope.kind {
        ProviderDefaultScopeKind::Global => Ok(()),
        ProviderDefaultScopeKind::Project if scope.project_id.is_some() => Ok(()),
        ProviderDefaultScopeKind::Workspace if scope.workspace_id.is_some() => Ok(()),
        ProviderDefaultScopeKind::Project => Err(VibexError::validation(
            "provider_default_project_missing",
            "project provider default requires projectId",
        )),
        ProviderDefaultScopeKind::Workspace => Err(VibexError::validation(
            "provider_default_workspace_missing",
            "workspace provider default requires workspaceId",
        )),
    }
}

fn is_local_default_profile(provider_profile_id: &ProviderProfileId) -> bool {
    [ProviderKind::Codex, ProviderKind::Claude, ProviderKind::Acp]
        .iter()
        .any(|kind| provider_profile_id.as_str() == kind.local_default_profile_id())
}

pub fn placeholder_secret(
    secret_kind: ProviderSecretKind,
    lookup_key: impl Into<String>,
    display_label: impl Into<String>,
) -> ProviderSecretReferenceCreateRequest {
    ProviderSecretReferenceCreateRequest {
        secret_kind,
        backend: ProviderSecretBackend::Placeholder,
        setup_state: ProviderSecretSetupState::Missing,
        lookup_key: lookup_key.into(),
        display_label: display_label.into(),
        redacted_hint: "not configured".to_string(),
    }
}

pub fn option_entry(key: impl Into<String>, value: impl Into<String>) -> ProviderBindingMetadata {
    ProviderBindingMetadata {
        key: key.into(),
        value: value.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::{Arc, Mutex, OnceLock};

    use tempfile::tempdir;

    #[test]
    #[ignore = "temp real-db verify"]
    fn temp_verify_real_db_list() {
        let Ok(db_path) = std::env::var("VIBEX_REAL_DB_COPY") else {
            return;
        };
        let service = ProviderConfigService::new(std::path::PathBuf::from(db_path));
        let listed = service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap();
        for agent in listed.agents {
            eprintln!(
                "LIST agent={} enabled={} install={:?}",
                agent.id, agent.enabled, agent.install_status
            );
        }
    }

    #[test]
    fn enabling_acp_catalog_agents_seeds_hidden_runtime_profiles() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        for agent_id in [
            "gemini",
            "glm-acp-agent",
            "copilot",
            "qwen-code",
            "goose",
            "opencode",
        ] {
            let snapshot = service
                .update_agent_config(AgentUpdateConfigRequest {
                    agent_id: AgentId::parse(agent_id).unwrap(),
                    added: Some(true),
                    enabled: Some(true),
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: None,
                    env: None,
                    params: None,
                    program_preference: None,
                })
                .unwrap_or_else(|err| panic!("enable {agent_id} failed: {err:?}"));
            assert!(snapshot.enabled, "{agent_id} should be enabled");

            let visible_profiles = service
                .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                    agent_id: AgentId::parse(agent_id).unwrap(),
                    include_disabled: true,
                })
                .unwrap();
            let listed = service
                .list_agents(AgentListRequest {
                    include_disabled: true,
                })
                .unwrap();
            let listed_agent = listed
                .agents
                .iter()
                .find(|agent| agent.id.as_str() == agent_id)
                .unwrap_or_else(|| panic!("{agent_id} missing from agent list"));
            assert!(
                listed_agent.enabled,
                "{agent_id} must be listed as enabled after the toggle"
            );

            assert!(
                visible_profiles.profiles.is_empty(),
                "{agent_id} runtime bootstrap must not appear as a model provider"
            );
            let seeded = service
                .list_runtime_profiles()
                .unwrap()
                .into_iter()
                .filter(|profile| {
                    profile.agent_id.as_str() == agent_id
                        && provider_option_value(
                            &profile.provider_options,
                            INTERNAL_PROFILE_ROLE_OPTION_KEY,
                        )
                        .as_deref()
                            == Some(INTERNAL_AGENT_RUNTIME_PROFILE_ROLE)
                })
                .collect::<Vec<_>>();
            assert_eq!(
                seeded.len(),
                1,
                "{agent_id} should have one internal runtime profile"
            );
            let profile = &seeded[0];
            assert_eq!(profile.kind, ProviderKind::Acp);
            assert_eq!(profile.status, ProviderProfileStatus::Enabled);
            assert!(
                service
                    .list_profiles()
                    .unwrap()
                    .iter()
                    .all(|visible| visible.id != profile.id),
                "{agent_id} runtime profile must stay out of the global model-provider list"
            );
            let config = service.get_acp_profile_config(profile.id.clone()).unwrap();
            assert!(
                !config.command.trim().is_empty(),
                "{agent_id} profile must have a command"
            );
            if agent_id == "glm-acp-agent" {
                assert_eq!(config.command, "npx");
                assert_eq!(config.args, ["-y", "glm-acp-agent@1.21.1"]);
            }
        }
    }

    /// The Config Center aggregates bindings across Agents, so the service
    /// exposes a deliberate "all" read. The filtered one keeps refusing an
    /// unfiltered request, which is what made the missing filter a real bug
    /// instead of a silent table scan.
    #[test]
    fn the_global_but_not_the_filtered_binding_read_answers_without_a_filter() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        for agent_id in ["claude", "codex"] {
            service
                .update_agent_config(AgentUpdateConfigRequest {
                    agent_id: AgentId::parse(agent_id).unwrap(),
                    added: Some(true),
                    enabled: Some(true),
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: None,
                    env: None,
                    params: None,
                    program_preference: None,
                })
                .unwrap();
        }

        let error = service
            .list_agent_model_provider_bindings(vibex_core::AgentModelProviderBindingListRequest {
                agent_id: None,
                model_provider_profile_id: None,
            })
            .unwrap_err();
        assert_eq!(error.code, "agent_model_provider_binding_filter_missing");

        let all = service
            .list_all_agent_model_provider_bindings()
            .expect("the global read must answer without a filter");
        // Each enabled Agent seeds its own runtime binding, so the aggregate
        // must hold at least what the per-Agent reads return between them.
        let mut per_agent = Vec::new();
        for agent_id in ["claude", "codex"] {
            per_agent.extend(
                service
                    .list_agent_model_provider_bindings(
                        vibex_core::AgentModelProviderBindingListRequest {
                            agent_id: Some(AgentId::parse(agent_id).unwrap()),
                            model_provider_profile_id: None,
                        },
                    )
                    .unwrap(),
            );
        }
        assert!(
            all.len() >= per_agent.len(),
            "the global read ({} rows) must cover every per-Agent row ({} rows)",
            all.len(),
            per_agent.len()
        );
        for agent_id in ["claude", "codex"] {
            assert!(
                all.iter()
                    .any(|binding| binding.agent_id.as_str() == agent_id),
                "{agent_id} must appear in the aggregate"
            );
        }
    }

    #[test]
    fn agent_definitions_and_acp_presets_stay_synchronized() {
        let definition_presets = builtin_agent_definitions()
            .into_iter()
            .map(|definition| {
                definition
                    .params
                    .get("preset")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| panic!("{} is missing an ACP preset", definition.id))
                    .to_string()
            })
            .collect::<std::collections::BTreeSet<_>>();
        let catalog_presets = bundled_acp_catalog_presets()
            .into_iter()
            .map(|preset| preset.preset_id)
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(
            definition_presets.len(),
            acp_agent_catalog_entries().len() + 4
        );
        assert_eq!(definition_presets, catalog_presets);
    }

    #[test]
    fn generic_acp_presets_preserve_commands_and_literal_environment() {
        let presets = bundled_acp_catalog_presets();
        for (preset_id, command, args) in [
            ("glm-acp-agent", "npx", &["-y", "glm-acp-agent@1.21.1"][..]),
            (
                "gemini",
                "npx",
                &["-y", "@google/gemini-cli@0.74.1", "--acp"][..],
            ),
            (
                "qwen-code",
                "npx",
                &["-y", "@qwen-code/qwen-code@0.32.0", "--acp"][..],
            ),
            ("cursor", "cursor-agent", &["acp"][..]),
            ("kimi-cli", "kimi", &["acp"][..]),
        ] {
            let config = &presets
                .iter()
                .find(|preset| preset.preset_id == preset_id)
                .unwrap_or_else(|| panic!("missing ACP preset {preset_id}"))
                .default_config;
            assert_eq!(config.command, command);
            assert_eq!(config.args, args);
            assert_eq!(config.process_strategy, AcpProcessStrategy::PerSession);
            assert_eq!(config.cwd_template.as_deref(), Some("{workspaceRoot}"));
        }

        let antigravity = presets
            .iter()
            .find(|preset| preset.preset_id == "antigravity")
            .unwrap();
        assert!(antigravity.default_config.terminal_tools);
        assert!(antigravity.default_config.terminal_auth);

        let auggie = presets
            .iter()
            .find(|preset| preset.preset_id == "auggie")
            .unwrap();
        assert_eq!(
            auggie
                .default_config
                .env
                .iter()
                .map(|reference| (reference.key.as_str(), reference.value.as_deref()))
                .collect::<Vec<_>>(),
            [("AUGMENT_DISABLE_AUTO_UPDATE", Some("1"))]
        );

        let factory = presets
            .iter()
            .find(|preset| preset.preset_id == "factory-droid")
            .unwrap();
        let factory_env = factory
            .default_config
            .env
            .iter()
            .map(|reference| {
                (
                    reference.key.as_str(),
                    reference.source,
                    reference.value.as_deref(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            factory_env,
            [
                (
                    "DROID_DISABLE_AUTO_UPDATE",
                    AcpProviderEnvSource::Literal,
                    Some("true")
                ),
                (
                    "FACTORY_DROID_AUTO_UPDATE_ENABLED",
                    AcpProviderEnvSource::Literal,
                    Some("false")
                ),
            ]
        );

        let vtcode = presets
            .iter()
            .find(|preset| preset.preset_id == "vtcode")
            .unwrap();
        assert_eq!(
            vtcode
                .default_config
                .env
                .iter()
                .map(|reference| (reference.key.as_str(), reference.value.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("VT_ACP_ENABLED", Some("1")),
                ("VT_ACP_ZED_ENABLED", Some("1")),
            ]
        );
    }
    use vibex_core::{
        AcpProcessStrategy, AcpProviderConfig, AcpProviderEnvSource,
        AcpProviderProfileCreateRequest, AgentAuthEnvironmentUpdateRequest,
        AgentAuthEnvironmentValue, AgentId, AgentInstallStatus, AgentListRequest,
        AgentModelProviderFailoverSetEntry, AgentModelProviderFailoverSetRequest,
        AgentModelProviderProfileCreateRequest, AgentModelProviderProfileListRequest,
        AgentModelProviderProfileUpdateRequest, AgentModelProviderSetDefaultRequest,
        AgentRefreshSnapshotRequest, AgentRuntimeStatus, AgentUpdateConfigRequest,
        HookCreateRequest, HookEventKind, HookInstallPreviewRequest, HookInstallState, HookStatus,
        McpSecretTarget, McpServerCreateRequest, McpServerDiscoverRequest, McpServerImportRequest,
        McpServerImportSelection, McpServerProviderMatrix, McpServerScopeKind,
        McpServerSecretReferenceCreateRequest, McpServerStatus, McpServerTransportKind,
        McpServerValidateRequest, McpServerValidationStatus, PromptCreateRequest, PromptKind,
        PromptScopeKind, PromptStatus, PromptValidateRequest, PromptValidationStatus,
        ProviderCapabilityProbeStatus, ProviderConfiguredModel, ProviderHealthProbeKind,
        ProviderHealthProbeResult, ProviderHealthStatus, ProviderInjectionPreviewRequest,
        ProviderOptions, ProviderProfileCreateRequest, ProviderProfileId,
        ProviderProfileUpdateRequest, ProviderRunCapabilityProbesRequest,
        ProviderRunHealthProbesRequest, ProviderUsageListRequest, ProviderUsageRecord,
        ProviderUsageUnit, ProviderUsageWindow, SkillCreateRequest, SkillDiscoverRequest,
        SkillImportRequest, SkillImportSelection, SkillProviderMatrix, SkillScopeKind,
        SkillSourceKind, SkillStatus, SkillValidateRequest, SkillValidationStatus,
    };
    use vibex_db::{ProviderHealthRepository, ProviderUsageRepository};

    use super::*;

    #[derive(Default)]
    struct RecordingProfileListener {
        calls: Mutex<Vec<(String, i64)>>,
        deleted_calls: Mutex<Vec<String>>,
        agent_config_calls: Mutex<Vec<String>>,
    }

    impl ProviderProfileChangeListener for RecordingProfileListener {
        fn on_provider_profile_saved(
            &self,
            provider_profile_id: &ProviderProfileId,
            profile_updated_at_ms: i64,
        ) {
            self.calls.lock().unwrap().push((
                provider_profile_id.as_str().to_string(),
                profile_updated_at_ms,
            ));
        }

        fn on_provider_profile_deleted(&self, provider_profile_id: &ProviderProfileId) {
            self.deleted_calls
                .lock()
                .unwrap()
                .push(provider_profile_id.as_str().to_string());
        }

        fn on_agent_config_updated(&self, agent_id: &AgentId) {
            self.agent_config_calls
                .lock()
                .unwrap()
                .push(agent_id.as_str().to_string());
        }
    }

    #[test]
    fn agent_config_listener_fires_on_program_preference_change_and_skips_order_only_edits() {
        let dir = tempdir().unwrap();
        let listener = Arc::new(RecordingProfileListener::default());
        let service = ProviderConfigService::new(dir.path().join("vibex.db"))
            .with_profile_change_listener(listener.clone());
        let opencode = AgentId::parse("opencode").unwrap();

        // Initial activation triggers one runtime-config notification.
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: opencode.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        assert_eq!(
            *listener.agent_config_calls.lock().unwrap(),
            vec!["opencode".to_string()]
        );

        // Pure presentation/order edits must not trigger runtime re-alignment.
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: opencode.clone(),
                added: None,
                enabled: None,
                label_override: Some("OpenCode Local".to_string()),
                description_override: None,
                order_index: Some(99),
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        assert_eq!(listener.agent_config_calls.lock().unwrap().len(), 1);

        // Switching between managed and local preference must notify listeners.
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: opencode.clone(),
                added: None,
                enabled: None,
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(AgentProgramPreference::PreferManaged),
            })
            .unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: opencode,
                added: None,
                enabled: None,
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(AgentProgramPreference::PreferUser),
            })
            .unwrap();
        assert_eq!(
            *listener.agent_config_calls.lock().unwrap(),
            vec![
                "opencode".to_string(),
                "opencode".to_string(),
                "opencode".to_string(),
            ]
        );
    }

    #[test]
    fn profile_listener_runs_after_successful_profile_mutations() {
        let dir = tempdir().unwrap();
        let listener = Arc::new(RecordingProfileListener::default());
        let second_listener = Arc::new(RecordingProfileListener::default());
        let service = ProviderConfigService::new(dir.path().join("vibex.db"))
            .with_profile_change_listener(listener.clone())
            .with_profile_change_listener(second_listener.clone());
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(AgentId::parse("opencode").unwrap()),
                display_name: "ACP test".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "opencode".to_string(),
                    args: Vec::new(),
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: AcpProcessStrategy::PerSession,
                    terminal_tools: false,
                    terminal_auth: false,
                    models: Vec::new(),
                    modes: Vec::new(),
                    features: Vec::new(),
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        assert_eq!(listener.calls.lock().unwrap().len(), 1);
        assert_eq!(second_listener.calls.lock().unwrap().len(), 1);

        let invalid = service.update_profile(ProviderProfileUpdateRequest {
            provider_profile_id: profile.id.clone(),
            display_name: Some("   ".to_string()),
            status: None,
            account_alias: None,
            base_url: None,
            default_model: None,
            small_model: None,
            large_model: None,
            configured_models: None,
            reasoning_effort: None,
            sandbox_defaults: None,
            network_defaults: None,
            permission_defaults: None,
            provider_options: None,
        });
        assert!(invalid.is_err());
        assert_eq!(listener.calls.lock().unwrap().len(), 1);
        assert_eq!(second_listener.calls.lock().unwrap().len(), 1);

        let updated = service
            .update_profile(ProviderProfileUpdateRequest {
                provider_profile_id: profile.id.clone(),
                display_name: None,
                status: None,
                account_alias: None,
                base_url: Some("https://api.example.test".to_string()),
                default_model: None,
                small_model: None,
                large_model: None,
                configured_models: None,
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
            })
            .unwrap();
        let calls = listener.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].0, updated.id.as_str());
        assert_eq!(calls[1].1, updated.updated_at_ms);
        let second_calls = second_listener.calls.lock().unwrap();
        assert_eq!(second_calls.len(), 2);
        assert_eq!(second_calls[1].0, updated.id.as_str());
        drop(calls);
        drop(second_calls);

        service
            .delete_profile(ProviderProfileDeleteRequest {
                provider_profile_id: profile.id.clone(),
            })
            .unwrap();
        assert_eq!(
            listener.deleted_calls.lock().unwrap().as_slice(),
            [profile.id.as_str()]
        );
        assert_eq!(
            second_listener.deleted_calls.lock().unwrap().as_slice(),
            [profile.id.as_str()]
        );
    }

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = std::env::var_os(key);
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            unsafe {
                if let Some(value) = self.previous.as_ref() {
                    std::env::set_var(self.key, value);
                } else {
                    std::env::remove_var(self.key);
                }
            }
        }
    }

    fn env_mutex() -> &'static Mutex<()> {
        static ENV_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();
        ENV_MUTEX.get_or_init(|| Mutex::new(()))
    }

    fn write_fake_executable(dir: &Path, name: &str) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = fake_executable_path(dir, name);
        #[cfg(windows)]
        fs::write(&path, "@echo off\r\nexit /b 0\r\n").unwrap();
        #[cfg(not(windows))]
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        make_executable(&path);
        path
    }

    fn write_fake_executable_with_version(dir: &Path, name: &str, version: &str) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = fake_executable_path(dir, name);
        #[cfg(windows)]
        fs::write(
            &path,
            format!("@echo off\r\necho {version}\r\nexit /b 0\r\n"),
        )
        .unwrap();
        #[cfg(not(windows))]
        fs::write(&path, format!("#!/bin/sh\nprintf '%s\\n' '{version}'\n")).unwrap();
        make_executable(&path);
        path
    }

    fn fake_executable_path(dir: &Path, name: &str) -> PathBuf {
        #[cfg(windows)]
        {
            dir.join(format!("{name}.cmd"))
        }
        #[cfg(not(windows))]
        {
            dir.join(name)
        }
    }

    fn literal_command_path(dir: &Path, name: &str) -> PathBuf {
        #[cfg(windows)]
        {
            dir.join(name)
        }
        #[cfg(not(windows))]
        {
            dir.join(name)
        }
    }

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[cfg(not(unix))]
    fn make_executable(_path: &Path) {}

    #[test]
    fn creates_profile_and_redacted_preview_without_plaintext_secret() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex work".to_string(),
                account_alias: Some("work".to_string()),
                base_url: Some("https://api.openai.invalid/v1".to_string()),
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: Some("medium".to_string()),
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![option_entry("reasoningEffort", "medium")],
                }),
                secret_references: vec![placeholder_secret(
                    ProviderSecretKind::ApiKey,
                    "OPENAI_API_KEY",
                    "OpenAI API key",
                )],
            })
            .unwrap();

        let preview = service
            .preview_injection(ProviderInjectionPreviewRequest {
                provider_profile_id: profile.id,
                project_id: None,
                workspace_id: None,
                session_id: None,
                persist: true,
            })
            .unwrap();

        assert_eq!(preview.profile.display_name, "Codex work");
        assert!(preview.env.iter().all(|field| field.secret));
        assert!(!format!("{preview:?}").contains("sk-"));
    }

    #[test]
    fn codex_runtime_config_allows_duplicate_cc_switch_metadata() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: Some(AgentId::parse("codex").unwrap()),
                kind: ProviderKind::Codex,
                display_name: "Imported Codex".to_string(),
                account_alias: Some("cc-switch-alpha".to_string()),
                base_url: Some("https://api.example.invalid/v1".to_string()),
                default_model: Some("gpt-5.5".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![
                        option_entry("nativeSource", "cc-switch"),
                        option_entry("nativeSource", "legacy-duplicate"),
                        option_entry("ccSwitchProviderId", "alpha"),
                        option_entry("ccSwitchProviderId", "alpha-copy"),
                        option_entry(CODEX_MODEL_PROVIDER_ID_OPTION_KEY, "active-alpha"),
                        option_entry(CODEX_NATIVE_MODEL_PROVIDER_OPTION_KEY, "legacy-alpha"),
                        option_entry(CODEX_NATIVE_MODEL_PROVIDER_OPTION_KEY, "legacy-beta"),
                        option_entry(CODEX_API_KEY_ENV_OPTION_KEY, "OPENAI_API_KEY"),
                        option_entry(CODEX_API_KEY_ENV_OPTION_KEY, "OPENAI_API_KEY"),
                        option_entry("wireApi", "responses"),
                        option_entry("wireApi", "responses"),
                    ],
                }),
                secret_references: Vec::new(),
            })
            .unwrap();

        let config = codex_runtime_config_from_profile(&profile, None).unwrap();

        assert_eq!(config.model_provider_id, "active-alpha");
        assert_eq!(config.api_key_env_key, "OPENAI_API_KEY");
        assert_eq!(config.wire_api.as_deref(), Some("responses"));
    }

    #[test]
    fn codex_runtime_config_rejects_conflicting_used_runtime_option() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: Some(AgentId::parse("codex").unwrap()),
                kind: ProviderKind::Codex,
                display_name: "Conflicting Codex".to_string(),
                account_alias: None,
                base_url: Some("https://api.example.invalid/v1".to_string()),
                default_model: Some("gpt-5.5".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![
                        option_entry(CODEX_MODEL_PROVIDER_ID_OPTION_KEY, "alpha"),
                        option_entry(CODEX_MODEL_PROVIDER_ID_OPTION_KEY, "beta"),
                    ],
                }),
                secret_references: Vec::new(),
            })
            .unwrap();

        let error = match codex_runtime_config_from_profile(&profile, None) {
            Ok(_) => panic!("expected conflicting runtime provider option to fail"),
            Err(error) => error,
        };

        assert_eq!(error.code, "provider_option_key_conflict");
    }

    #[test]
    fn editing_a_models_declared_capabilities_drops_its_runtime_option_snapshot() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let service = ProviderConfigService::new(db_path.clone());
        let agent_id = AgentId::parse("codex").unwrap();
        let model = ProviderConfiguredModel {
            id: "gpt-test".to_string(),
            display_name: None,
            enabled: true,
            wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
            capabilities: Default::default(),
        };
        let profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: agent_id.clone(),
                display_name: "Snapshot Invalidation".to_string(),
                account_alias: None,
                base_url: Some("https://api.example.invalid/v1".to_string()),
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![model.clone()],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let snapshot_model_ids = || {
            let conn = open_database(&db_path).unwrap();
            ProviderModelRuntimeOptionSnapshotRepository::list(&conn)
                .unwrap()
                .into_iter()
                .filter(|record| record.provider_profile_id == profile.id)
                .map(|record| record.model_id)
                .collect::<Vec<_>>()
        };
        let store_probe = || {
            let conn = open_database(&db_path).unwrap();
            ProviderModelRuntimeOptionSnapshotRepository::upsert_success(
                &conn,
                &vibex_db::ProviderModelRuntimeOptionSnapshotRecord {
                    provider_profile_id: profile.id.clone(),
                    model_id: "gpt-test".to_string(),
                    agent_id: agent_id.clone(),
                    adapter_identity: None,
                    session_config: Some(vibex_core::AgentSessionConfigProbe::default()),
                    last_success_at_ms: Some(1),
                    last_attempt_at_ms: 1,
                    last_error_code: None,
                },
            )
            .unwrap();
        };
        let update = |configured_models: Option<Vec<ProviderConfiguredModel>>| {
            service
                .update_agent_model_provider_profile(AgentModelProviderProfileUpdateRequest {
                    agent_id: agent_id.clone(),
                    provider_profile_id: profile.id.clone(),
                    display_name: Some("Snapshot Invalidation".to_string()),
                    status: None,
                    account_alias: None,
                    base_url: None,
                    default_model: None,
                    small_model: None,
                    large_model: None,
                    configured_models,
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                })
                .unwrap();
        };

        store_probe();
        assert_eq!(snapshot_model_ids(), ["gpt-test"]);

        // An edit that cannot change what a probe answers keeps the evidence:
        // re-probing every launch would be the cost of dropping it.
        update(None);
        assert_eq!(snapshot_model_ids(), ["gpt-test"]);

        // A changed declaration must drop it, or the run options keep
        // advertising the vocabulary the previous declaration projected.
        let mut declared = vibex_core::ProviderModelReasoningEfforts::new();
        declared.insert(vibex_core::ProviderReasoningEffortLevel::Off, None);
        declared.insert(
            vibex_core::ProviderReasoningEffortLevel::High,
            Some("high".to_string()),
        );
        update(Some(vec![ProviderConfiguredModel {
            capabilities: vibex_core::ProviderModelCapabilities {
                reasoning: Some(true),
                reasoning_efforts: Some(declared.clone()),
                ..Default::default()
            },
            ..model.clone()
        }]));
        assert!(snapshot_model_ids().is_empty());
        // The declaration itself has to survive the write: the projection reads
        // it back from the stored Profile, so a dropped table would silently
        // restore the Agent default.
        let stored = ProviderProfileRepository::get(&open_database(&db_path).unwrap(), &profile.id)
            .unwrap()
            .expect("the updated Profile must still exist");
        assert_eq!(
            stored.configured_models[0].capabilities.reasoning_efforts,
            Some(declared)
        );

        // The same for a wire-protocol change: the probe answer is per
        // interface, not just per id.
        store_probe();
        assert_eq!(snapshot_model_ids(), ["gpt-test"]);
        update(Some(vec![ProviderConfiguredModel {
            wire_api: None,
            ..model
        }]));
        assert!(snapshot_model_ids().is_empty());
    }

    #[test]
    fn codex_chat_is_rejected_with_one_stable_error_at_create_update_and_projection() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("codex").unwrap();
        let chat_model = ProviderConfiguredModel {
            id: "gpt-test".to_string(),
            display_name: None,
            enabled: true,
            wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
            capabilities: Default::default(),
        };

        let create_error = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: agent_id.clone(),
                display_name: "Rejected Codex Chat".to_string(),
                account_alias: None,
                base_url: Some("https://api.example.invalid/v1".to_string()),
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![chat_model.clone()],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap_err();
        assert_eq!(create_error.code, "agent_model_interface_unsupported");

        let profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: agent_id.clone(),
                display_name: "Valid Codex Responses".to_string(),
                account_alias: None,
                base_url: Some("https://api.example.invalid/v1".to_string()),
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![ProviderConfiguredModel {
                    wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                    ..chat_model.clone()
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();
        let update_error = service
            .update_agent_model_provider_profile(AgentModelProviderProfileUpdateRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
                display_name: None,
                status: None,
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Some(vec![chat_model]),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
            })
            .unwrap_err();
        assert_eq!(update_error.code, "agent_model_interface_unsupported");

        let mut projector_profile = profile;
        projector_profile.provider_options = ProviderOptions {
            schema_version: 1,
            entries: vec![option_entry("wireApi", "chat_completions")],
        };
        let projection_error = match codex_runtime_config_from_profile(&projector_profile, None) {
            Ok(_) => panic!("Codex Chat must not reach runtime projection"),
            Err(error) => error,
        };
        assert_eq!(projection_error.code, "agent_model_interface_unsupported");
    }

    #[test]
    fn custom_acp_agent_round_trips_through_the_dynamic_catalog() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let service = ProviderConfigService::new(&db_path);
        let agent_id = AgentId::parse("my-acp-agent").unwrap();

        let created = service
            .create_custom_agent(CustomAgentCreateRequest {
                agent_id: agent_id.clone(),
                label: "My ACP Agent".to_string(),
                description: Some("Locally configured ACP Agent".to_string()),
                command: AgentCommandConfig {
                    command: "my-acp-agent".to_string(),
                    args: vec!["--acp".to_string()],
                },
                env: [("EXAMPLE_MODE".to_string(), "safe".to_string())]
                    .into_iter()
                    .collect(),
            })
            .unwrap();
        assert_eq!(created.source_kind, vibex_core::AgentSourceKind::Custom);
        assert!(created.enabled);

        let reopened = ProviderConfigService::new(&db_path);
        let listed = reopened
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap();
        let custom = listed
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .unwrap();
        assert_eq!(custom.label, "My ACP Agent");
        assert_eq!(custom.command.as_ref().unwrap().args, ["--acp"]);
        assert!(reopened.get_agent_acp_runtime_config(&agent_id).is_ok());

        // Regression guard for #34: management snapshot and per-Agent provider
        // APIs must resolve persisted custom Agents instead of returning
        // `agent_not_found`.
        let model_profiles = reopened
            .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                agent_id: agent_id.clone(),
                include_disabled: true,
            })
            .expect("custom Agent must resolve when listing model provider profiles");
        assert!(model_profiles.profiles.is_empty());

        let global_scope = ProviderProfileDefaultScope {
            kind: ProviderDefaultScopeKind::Global,
            project_id: None,
            workspace_id: None,
        };
        let default_provider = reopened
            .get_agent_model_provider_default(AgentModelProviderDefaultRequest {
                scope: global_scope.clone(),
                agent_id: agent_id.clone(),
            })
            .expect("custom Agent must resolve when reading default model provider");
        assert!(default_provider.provider_profile_id.is_none());

        let default_source = reopened
            .get_agent_model_source_default(vibex_core::AgentModelSourceDefaultRequest {
                scope: global_scope,
                agent_id: agent_id.clone(),
            })
            .expect("custom Agent must resolve when reading default model source");
        assert!(default_source.source.is_none());

        let display_order = reopened
            .get_agent_model_provider_display_order(
                vibex_core::AgentModelProviderDisplayOrderListRequest {
                    agent_id: agent_id.clone(),
                },
            )
            .expect("custom Agent must resolve when reading provider display order");
        assert!(display_order.entries.is_empty());

        let failover = reopened
            .get_agent_model_provider_failover(AgentModelProviderFailoverListRequest {
                agent_id: agent_id.clone(),
            })
            .expect("custom Agent must resolve when reading failover queue");
        assert!(failover.entries.is_empty());

        // Seeded internal ACP profile must carry the custom Agent's env.
        let seeded_profile = reopened
            .list_runtime_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| profile.agent_id == agent_id && !is_local_default_profile(&profile.id))
            .expect("custom Agent should seed an internal ACP runtime profile");
        let launch_config = reopened
            .get_acp_profile_config_for_launch(seeded_profile.id.clone())
            .unwrap();
        assert_eq!(launch_config.command, "my-acp-agent");
        assert_eq!(launch_config.args, ["--acp"]);
        assert!(launch_config.env.iter().any(|entry| {
            entry.key == "EXAMPLE_MODE" && entry.value.as_deref() == Some("safe")
        }));

        reopened
            .delete_custom_agent(CustomAgentDeleteRequest {
                agent_id: agent_id.clone(),
            })
            .unwrap();
        assert!(
            !reopened
                .list_agent_catalog()
                .unwrap()
                .agents
                .iter()
                .any(|agent| agent.id == agent_id)
        );
        assert!(
            reopened
                .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                    agent_id: agent_id.clone(),
                    include_disabled: true,
                })
                .is_err(),
            "deleted custom Agent must no longer resolve"
        );

        // Recreating the same custom Agent ID with a different command/env must
        // seed a fresh internal ACP profile rather than reusing the deleted one.
        reopened
            .create_custom_agent(CustomAgentCreateRequest {
                agent_id: agent_id.clone(),
                label: "My ACP Agent v2".to_string(),
                description: None,
                command: AgentCommandConfig {
                    command: "my-acp-agent-v2".to_string(),
                    args: vec!["--stdio".to_string()],
                },
                env: [("EXAMPLE_MODE".to_string(), "fast".to_string())]
                    .into_iter()
                    .collect(),
            })
            .unwrap();
        let recreated_profile = reopened
            .list_runtime_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| profile.agent_id == agent_id && !is_local_default_profile(&profile.id))
            .expect("recreated custom Agent should have a fresh internal ACP profile");
        let recreated_launch = reopened
            .get_acp_profile_config_for_launch(recreated_profile.id)
            .unwrap();
        assert_eq!(recreated_launch.command, "my-acp-agent-v2");
        assert_eq!(recreated_launch.args, ["--stdio"]);
        assert!(recreated_launch.env.iter().any(|entry| {
            entry.key == "EXAMPLE_MODE" && entry.value.as_deref() == Some("fast")
        }));

        reopened
            .delete_custom_agent(CustomAgentDeleteRequest {
                agent_id: agent_id.clone(),
            })
            .unwrap();
        assert!(
            reopened
                .create_custom_agent(CustomAgentCreateRequest {
                    agent_id: AgentId::parse("claude").unwrap(),
                    label: "Collision".to_string(),
                    description: None,
                    command: AgentCommandConfig {
                        command: "collision".to_string(),
                        args: Vec::new()
                    },
                    env: Default::default(),
                })
                .is_err()
        );
    }

    #[test]
    fn agent_registry_merges_enablement_and_filters_disabled() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        write_fake_executable(&bin_dir, "claude-agent-acp");
        write_fake_executable(&bin_dir, "codex-acp");
        let _path_guard = EnvVarGuard::set("PATH", &bin_dir);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));

        let all = service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap();
        let claude = all
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == "claude")
            .unwrap();
        assert_eq!(claude.install_status, AgentInstallStatus::Installed);
        assert_eq!(claude.runtime_status, AgentRuntimeStatus::Ready);
        assert!(claude.discovered_at_ms.is_some());
        let codex = all
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == "codex")
            .unwrap();
        assert_eq!(codex.install_status, AgentInstallStatus::Installed);
        assert_eq!(codex.runtime_status, AgentRuntimeStatus::Ready);
        assert!(codex.discovered_at_ms.is_some());
        let opencode = all
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == "opencode")
            .unwrap();
        assert_eq!(opencode.label, "OpenCode");
        assert_eq!(opencode.runtime_kind, vibex_core::AgentRuntimeKind::Acp);
        assert!(!all.agents.iter().any(|agent| agent.id.as_str() == "acp"));

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: AgentId::parse("codex").unwrap(),
                added: None,
                enabled: Some(false),
                label_override: Some("Codex disabled".to_string()),
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let enabled = service
            .list_agents(AgentListRequest {
                include_disabled: false,
            })
            .unwrap();
        assert!(
            !enabled
                .agents
                .iter()
                .any(|agent| agent.id.as_str() == "codex")
        );

        let all = service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap();
        let codex = all
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == "codex")
            .unwrap();
        assert!(!codex.enabled);
        assert_eq!(codex.label, "Codex disabled");
    }

    #[test]
    fn resolves_manager_binary_outside_process_path() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let empty_path = dir.path().join("empty-path");
        fs::create_dir_all(&empty_path).unwrap();
        let volta_home = dir.path().join("volta");
        let executable = write_fake_executable(&volta_home.join("bin"), "vibex-agent-test");
        let _path_guard = EnvVarGuard::set("PATH", &empty_path);
        let _volta_guard = EnvVarGuard::set("VOLTA_HOME", &volta_home);

        let resolved = resolve_binary_path("vibex-agent-test").unwrap();

        assert_eq!(PathBuf::from(resolved), executable);
    }

    #[test]
    fn resolves_literal_binary_path_with_platform_extension() {
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        let executable = write_fake_executable(&bin_dir, "vibex-literal-agent");
        let command_path = literal_command_path(&bin_dir, "vibex-literal-agent");

        let resolved = resolve_binary_path(&command_path.to_string_lossy()).unwrap();

        assert_eq!(PathBuf::from(resolved), executable);
    }

    #[cfg(windows)]
    #[test]
    fn windows_skips_the_extensionless_npm_shell_script() {
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("npm");
        fs::create_dir_all(&bin_dir).unwrap();
        // npm writes a Git Bash script named `claude` beside `claude.cmd`.
        fs::write(bin_dir.join("vibex-shim-agent"), "#!/bin/sh\nexit 0\n").unwrap();
        let wrapper = bin_dir.join("vibex-shim-agent.cmd");
        fs::write(&wrapper, "@echo off\r\nexit /b 0\r\n").unwrap();

        let resolved =
            resolve_binary_path(&bin_dir.join("vibex-shim-agent").to_string_lossy()).unwrap();

        assert_eq!(PathBuf::from(resolved), wrapper);
    }

    #[test]
    fn agent_model_provider_profiles_default_and_failover_are_agent_scoped() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let claude_agent = AgentId::parse("claude").unwrap();
        let codex_agent = AgentId::parse("codex").unwrap();

        let claude_profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: claude_agent.clone(),
                display_name: "Claude custom".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("claude-custom".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();
        let codex_profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: codex_agent.clone(),
                display_name: "Codex custom".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let claude_profiles = service
            .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                agent_id: claude_agent.clone(),
                include_disabled: true,
            })
            .unwrap();
        assert!(
            claude_profiles
                .profiles
                .iter()
                .any(|entry| entry.profile.id == claude_profile.id)
        );
        assert!(
            !claude_profiles
                .profiles
                .iter()
                .any(|entry| entry.profile.id == codex_profile.id)
        );

        let default = service
            .set_agent_model_provider_default(AgentModelProviderSetDefaultRequest {
                scope: global_default_scope(),
                agent_id: claude_agent.clone(),
                provider_profile_id: claude_profile.id.clone(),
            })
            .unwrap();
        assert_eq!(
            default.provider_profile_id.as_ref(),
            Some(&claude_profile.id)
        );

        let error = service
            .set_agent_model_provider_failover(AgentModelProviderFailoverSetRequest {
                agent_id: claude_agent.clone(),
                entries: vec![AgentModelProviderFailoverSetEntry {
                    provider_profile_id: codex_profile.id.clone(),
                    enabled: true,
                }],
            })
            .unwrap_err();
        assert_eq!(error.code, "failover_profile_agent_mismatch");

        let failover = service
            .set_agent_model_provider_failover(AgentModelProviderFailoverSetRequest {
                agent_id: claude_agent,
                entries: vec![AgentModelProviderFailoverSetEntry {
                    provider_profile_id: claude_profile.id.clone(),
                    enabled: true,
                }],
            })
            .unwrap();
        assert_eq!(failover.entries.len(), 1);
        assert_eq!(failover.entries[0].provider_profile_id, claude_profile.id);
    }

    #[test]
    fn agent_model_provider_display_order_round_trips_without_mutating_failover() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("claude").unwrap();
        for display_name in ["Provider Alpha", "Provider Beta"] {
            service
                .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                    agent_id: agent_id.clone(),
                    display_name: display_name.to_string(),
                    account_alias: None,
                    base_url: None,
                    default_model: None,
                    small_model: None,
                    large_model: None,
                    configured_models: Vec::new(),
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                })
                .unwrap();
        }
        let mut expected_ids = service
            .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                agent_id: agent_id.clone(),
                include_disabled: true,
            })
            .unwrap()
            .profiles
            .into_iter()
            .map(|entry| entry.profile.id)
            .collect::<Vec<_>>();
        expected_ids.reverse();

        let response = service
            .set_agent_model_provider_display_order(
                vibex_core::AgentModelProviderDisplayOrderSetRequest {
                    agent_id: agent_id.clone(),
                    entries: expected_ids
                        .iter()
                        .cloned()
                        .map(|provider_profile_id| {
                            vibex_core::AgentModelProviderDisplayOrderSetEntry {
                                provider_profile_id,
                            }
                        })
                        .collect(),
                },
            )
            .unwrap();
        assert_eq!(response.entries.len(), expected_ids.len());
        assert_eq!(
            response
                .entries
                .iter()
                .map(|entry| entry.provider_profile_id.clone())
                .collect::<Vec<_>>(),
            expected_ids
        );
        assert_eq!(
            service
                .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                    agent_id: agent_id.clone(),
                    include_disabled: true,
                })
                .unwrap()
                .profiles
                .into_iter()
                .map(|entry| entry.profile.id)
                .collect::<Vec<_>>(),
            expected_ids
        );
        assert!(
            service
                .get_agent_model_provider_failover(AgentModelProviderFailoverListRequest {
                    agent_id: agent_id.clone(),
                })
                .unwrap()
                .entries
                .is_empty()
        );

        let error = service
            .set_agent_model_provider_display_order(
                vibex_core::AgentModelProviderDisplayOrderSetRequest {
                    agent_id,
                    entries: expected_ids
                        .into_iter()
                        .skip(1)
                        .map(|provider_profile_id| {
                            vibex_core::AgentModelProviderDisplayOrderSetEntry {
                                provider_profile_id,
                            }
                        })
                        .collect(),
                },
            )
            .unwrap_err();
        assert_eq!(error.code, "provider_display_order_incomplete");
    }

    #[test]
    fn acp_agent_model_provider_profiles_inherit_and_preserve_runtime_config() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let created = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: agent_id.clone(),
                display_name: "OpenCode relay".to_string(),
                account_alias: None,
                base_url: Some("https://relay.example.invalid/v1".to_string()),
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![ProviderConfiguredModel {
                    id: "gpt-test".to_string(),
                    display_name: Some("GPT Test".to_string()),
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::AnthropicMessages),
                    capabilities: Default::default(),
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![
                        option_entry(CODEX_MODEL_PROVIDER_ID_OPTION_KEY, "relay"),
                        option_entry("wireApi", "responses"),
                    ],
                }),
                secret_references: Vec::new(),
            })
            .unwrap();

        assert_eq!(created.kind, ProviderKind::Acp);
        assert_eq!(
            created.configured_models[0].wire_api,
            Some(vibex_core::ProviderModelWireApi::AnthropicMessages)
        );
        assert_eq!(
            provider_option_value(
                &created.provider_options,
                CODEX_MODEL_PROVIDER_ID_OPTION_KEY
            )
            .as_deref(),
            Some("relay")
        );
        let inherited = service.get_acp_profile_config(created.id.clone()).unwrap();
        assert!(!inherited.command.trim().is_empty());
        assert!(inherited.args.iter().any(|arg| arg == "acp"));
        assert_eq!(inherited.models, vec!["gpt-test"]);

        let updated = service
            .update_agent_model_provider_profile(AgentModelProviderProfileUpdateRequest {
                agent_id,
                provider_profile_id: created.id.clone(),
                display_name: Some("OpenCode relay updated".to_string()),
                status: None,
                account_alias: None,
                base_url: Some("https://relay-2.example.invalid/v1".to_string()),
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: None,
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![option_entry(
                        CODEX_MODEL_PROVIDER_ID_OPTION_KEY,
                        "relay-updated",
                    )],
                }),
            })
            .unwrap();

        assert_eq!(
            provider_option_value(
                &updated.provider_options,
                CODEX_MODEL_PROVIDER_ID_OPTION_KEY
            )
            .as_deref(),
            Some("relay-updated")
        );
        assert_eq!(
            service.get_acp_profile_config(updated.id).unwrap().command,
            inherited.command
        );
        assert_eq!(
            updated.configured_models[0].wire_api,
            Some(vibex_core::ProviderModelWireApi::AnthropicMessages)
        );
    }

    #[test]
    fn managed_acp_reconciliation_preserves_existing_codex_profile_identity_and_defaults() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("codex").unwrap();
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                kind: ProviderKind::Codex,
                display_name: "Imported Codex relay".to_string(),
                account_alias: Some("work".to_string()),
                base_url: Some("https://relay.example.invalid/v1".to_string()),
                default_model: Some("gpt-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![ProviderConfiguredModel {
                    id: "gpt-test".to_string(),
                    display_name: Some("GPT Test".to_string()),
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![
                        option_entry(CODEX_MODEL_PROVIDER_ID_OPTION_KEY, "relay"),
                        option_entry("wireApi", "responses"),
                    ],
                }),
                secret_references: vec![placeholder_secret(
                    ProviderSecretKind::ApiKey,
                    "OPENAI_API_KEY",
                    "OPENAI_API_KEY",
                )],
            })
            .unwrap();
        service
            .set_agent_model_provider_default(AgentModelProviderSetDefaultRequest {
                scope: global_default_scope(),
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
            })
            .unwrap();

        let reconciled = service
            .reconcile_agent_acp_runtime(
                agent_id.clone(),
                AgentCommandConfig {
                    command: "/usr/bin/node".to_string(),
                    args: vec!["/managed/codex-acp.js".to_string()],
                },
            )
            .unwrap();

        assert_eq!(reconciled, 1);
        let migrated = service.get_profile(&profile.id).unwrap().unwrap();
        assert_eq!(migrated.id, profile.id);
        assert_eq!(migrated.kind, ProviderKind::Acp);
        assert_eq!(migrated.default_model.as_deref(), Some("gpt-test"));
        assert_eq!(migrated.configured_models, profile.configured_models);
        assert_eq!(migrated.secrets, profile.secrets);
        assert_eq!(
            provider_option_value(
                &migrated.provider_options,
                CODEX_MODEL_PROVIDER_ID_OPTION_KEY
            )
            .as_deref(),
            Some("relay")
        );
        let runtime = service.get_acp_profile_config(profile.id.clone()).unwrap();
        assert_eq!(runtime.command, "/usr/bin/node");
        assert_eq!(runtime.args, vec!["/managed/codex-acp.js"]);
        assert_eq!(runtime.models, vec!["gpt-test"]);
        assert_eq!(
            runtime.modes,
            vec!["read-only", "agent", "agent-full-access"]
        );
        let default = service
            .get_agent_model_provider_default(AgentModelProviderDefaultRequest {
                scope: global_default_scope(),
                agent_id,
            })
            .unwrap();
        assert_eq!(default.provider_profile_id.as_ref(), Some(&profile.id));
        assert_eq!(
            service
                .reconcile_agent_acp_runtime(
                    AgentId::parse("codex").unwrap(),
                    AgentCommandConfig {
                        command: "/usr/bin/node".to_string(),
                        args: vec!["/managed/codex-acp.js".to_string()],
                    },
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn managed_acp_reconciliation_preserves_imported_claude_environment() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("claude").unwrap();
        let config = AcpProviderConfig {
            command: "claude-agent-acp".to_string(),
            args: Vec::new(),
            env: vec![AcpProviderEnvReference {
                key: "ANTHROPIC_MODEL".to_string(),
                source: AcpProviderEnvSource::Literal,
                value: Some("claude-opus-5[1m]".to_string()),
                secret_lookup_key: None,
                redacted_hint: "imported from cc-switch".to_string(),
            }],
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: vec!["claude-fable-5[1m]".to_string()],
            modes: Vec::new(),
            features: Vec::new(),
            disabled_tools: Vec::new(),
        };
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                kind: ProviderKind::Claude,
                display_name: "Imported Claude".to_string(),
                account_alias: Some("work".to_string()),
                base_url: Some("https://claude.example.invalid".to_string()),
                default_model: Some("claude-fable-5[1m]".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![ProviderConfiguredModel {
                    id: "claude-fable-5[1m]".to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(acp_config_to_options(&config).unwrap()),
                secret_references: Vec::new(),
            })
            .unwrap();

        service
            .reconcile_agent_acp_runtime(
                agent_id,
                AgentCommandConfig {
                    command: "/managed/claude-agent-acp".to_string(),
                    args: vec!["/managed/adapter.js".to_string()],
                },
            )
            .unwrap();

        let migrated = service.get_profile(&profile.id).unwrap().unwrap();
        assert_eq!(migrated.kind, ProviderKind::Acp);
        let runtime = service.get_acp_profile_config(profile.id).unwrap();
        assert!(runtime.env.iter().any(|reference| {
            reference.key == "ANTHROPIC_MODEL"
                && reference.value.as_deref() == Some("claude-opus-5[1m]")
        }));
        assert_eq!(runtime.command, "/managed/claude-agent-acp");
        assert_eq!(runtime.args, vec!["/managed/adapter.js"]);
    }

    #[test]
    fn agent_model_provider_secret_value_round_trips_plaintext_locally() {
        let dir = tempdir().unwrap();
        let listener = Arc::new(RecordingProfileListener::default());
        let service = ProviderConfigService::new(dir.path().join("vibex.db"))
            .with_profile_change_listener(listener.clone());
        let agent_id = AgentId::parse("codex").unwrap();
        let api_base_url =
            spawn_http_probe_server("/v1/responses", r#"{"id":"response_test","output":[]}"#);
        let profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: agent_id.clone(),
                display_name: "Codex visible key".to_string(),
                account_alias: None,
                base_url: Some(format!("{api_base_url}/v1")),
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let initial = service
            .get_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueRequest {
                    agent_id: agent_id.clone(),
                    provider_profile_id: profile.id.clone(),
                },
            )
            .unwrap();
        assert_eq!(initial.value, None);
        assert_eq!(initial.setup_state, ProviderSecretSetupState::Missing);

        let updated = service
            .update_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueUpdateRequest {
                    agent_id: agent_id.clone(),
                    provider_profile_id: profile.id.clone(),
                    value: Some("sk-visible-local".to_string()),
                    clear: false,
                },
            )
            .unwrap();
        assert_eq!(updated.value.as_deref(), Some("sk-visible-local"));
        assert_eq!(updated.setup_state, ProviderSecretSetupState::Available);
        assert_eq!(updated.backend, ProviderSecretBackend::OsKeychain);
        assert_eq!(listener.calls.lock().unwrap().len(), 2);

        let untouched = service
            .update_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueUpdateRequest {
                    agent_id: agent_id.clone(),
                    provider_profile_id: profile.id.clone(),
                    value: Some("   ".to_string()),
                    clear: false,
                },
            )
            .unwrap();
        assert_eq!(untouched.value.as_deref(), Some("sk-visible-local"));
        assert_eq!(untouched.setup_state, ProviderSecretSetupState::Available);
        assert_eq!(listener.calls.lock().unwrap().len(), 2);

        let test_result = service
            .test_agent_model_provider_profile(AgentModelProviderProfileTestRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
            })
            .unwrap();
        assert_eq!(
            test_result.status,
            AgentModelProviderTestStatus::Pass,
            "{test_result:#?}"
        );
        assert_eq!(
            test_result.code,
            "agent_model_provider_simple_prompt_probe_passed"
        );

        let cleared = service
            .update_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueUpdateRequest {
                    agent_id,
                    provider_profile_id: profile.id,
                    value: None,
                    clear: true,
                },
            )
            .unwrap();
        assert_eq!(cleared.value, None);
        assert_eq!(cleared.setup_state, ProviderSecretSetupState::Missing);
        assert_eq!(listener.calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn google_and_bedrock_acp_profiles_send_protocol_correct_prompt_requests() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));

        let (google_base_url, google_request) = spawn_recording_http_probe_server();
        let google_agent = AgentId::parse("gemini").unwrap();
        let google_profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: google_agent.clone(),
                display_name: "Google compatible".to_string(),
                account_alias: None,
                base_url: Some("http://127.0.0.1:1".to_string()),
                default_model: Some("gemini-test".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![ProviderConfiguredModel {
                    id: "gemini-test".to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::GoogleGenerativeAi),
                    capabilities: Default::default(),
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![option_entry(
                        vibex_core::ProviderModelWireApi::GoogleGenerativeAi
                            .protocol_base_url_option_key(),
                        google_base_url,
                    )],
                }),
                secret_references: Vec::new(),
            })
            .unwrap();
        service
            .update_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueUpdateRequest {
                    agent_id: google_agent.clone(),
                    provider_profile_id: google_profile.id.clone(),
                    value: Some("google-secret".to_string()),
                    clear: false,
                },
            )
            .unwrap();
        let result = service
            .test_agent_model_provider_profile(AgentModelProviderProfileTestRequest {
                agent_id: google_agent.clone(),
                provider_profile_id: google_profile.id.clone(),
            })
            .unwrap();
        assert_eq!(
            result.status,
            AgentModelProviderTestStatus::Pass,
            "{result:#?}"
        );
        let request = google_request
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /v1beta/models/gemini-test:generateContent HTTP/1.1"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("x-goog-api-key: google-secret")
        );
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["contents"][0]["parts"][0]["text"], "ping");
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 1);

        let (bedrock_base_url, bedrock_request) = spawn_recording_http_probe_server();
        let bedrock_agent = AgentId::parse("opencode").unwrap();
        let bedrock_profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: bedrock_agent.clone(),
                display_name: "Bedrock compatible".to_string(),
                account_alias: None,
                base_url: Some("http://127.0.0.1:1".to_string()),
                default_model: Some("anthropic.claude-v1".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![ProviderConfiguredModel {
                    id: "anthropic.claude-v1".to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::AwsBedrockConverse),
                    capabilities: Default::default(),
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![option_entry(
                        vibex_core::ProviderModelWireApi::AwsBedrockConverse
                            .protocol_base_url_option_key(),
                        bedrock_base_url,
                    )],
                }),
                secret_references: Vec::new(),
            })
            .unwrap();
        service
            .update_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueUpdateRequest {
                    agent_id: bedrock_agent.clone(),
                    provider_profile_id: bedrock_profile.id.clone(),
                    value: Some("bedrock-secret".to_string()),
                    clear: false,
                },
            )
            .unwrap();
        let result = service
            .test_agent_model_provider_profile(AgentModelProviderProfileTestRequest {
                agent_id: bedrock_agent,
                provider_profile_id: bedrock_profile.id,
            })
            .unwrap();
        assert_eq!(
            result.status,
            AgentModelProviderTestStatus::Pass,
            "{result:#?}"
        );
        let request = bedrock_request
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /model/anthropic.claude-v1/converse HTTP/1.1"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("authorization: bearer bedrock-secret")
        );
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["messages"][0]["content"][0]["text"], "ping");
        assert_eq!(body["inferenceConfig"]["maxTokens"], 1);
    }

    #[test]
    fn agent_auth_environment_preserves_blank_values_and_requires_explicit_clear() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "Auth profile".to_string(),
                account_alias: None,
                preset_id: Some("opencode".to_string()),
                config: None,
            })
            .unwrap();

        let saved = service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
                method_id: "api-key".to_string(),
                values: vec![AgentAuthEnvironmentValue {
                    name: "OPENCODE_API_KEY".to_string(),
                    value: Some("secret-value".to_string()),
                    secret: true,
                    optional: false,
                    clear: false,
                }],
            })
            .unwrap();
        let saved_config = service.get_acp_profile_config(saved.id.clone()).unwrap();
        let saved_reference = saved_config
            .env
            .iter()
            .find(|reference| reference.key == "OPENCODE_API_KEY")
            .unwrap();
        assert_eq!(
            saved_reference.source,
            AcpProviderEnvSource::SecretReference
        );
        let lookup_key = saved_reference.secret_lookup_key.clone().unwrap();
        assert_eq!(saved.secrets.len(), 1);
        assert!(!format!("{saved:?}").contains("secret-value"));

        let preserved = service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: saved.id.clone(),
                method_id: "api-key".to_string(),
                values: vec![AgentAuthEnvironmentValue {
                    name: "OPENCODE_API_KEY".to_string(),
                    value: Some("   ".to_string()),
                    secret: true,
                    optional: false,
                    clear: false,
                }],
            })
            .unwrap();
        let preserved_config = service
            .get_acp_profile_config(preserved.id.clone())
            .unwrap();
        assert_eq!(
            preserved_config
                .env
                .iter()
                .find(|reference| reference.key == "OPENCODE_API_KEY")
                .and_then(|reference| reference.secret_lookup_key.as_deref()),
            Some(lookup_key.as_str())
        );

        let cleared = service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id,
                provider_profile_id: preserved.id.clone(),
                method_id: "api-key".to_string(),
                values: vec![AgentAuthEnvironmentValue {
                    name: "OPENCODE_API_KEY".to_string(),
                    value: None,
                    secret: true,
                    optional: false,
                    clear: true,
                }],
            })
            .unwrap();
        assert!(
            service
                .get_acp_profile_config(cleared.id.clone())
                .unwrap()
                .env
                .iter()
                .all(|reference| reference.key != "OPENCODE_API_KEY")
        );
        assert!(cleared.secrets.is_empty());
    }

    #[test]
    fn agent_auth_environment_preserves_and_clears_projected_profile_secrets() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("codex").unwrap();
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "Projected auth profile".to_string(),
                account_alias: None,
                preset_id: Some("codex-acp".to_string()),
                config: None,
            })
            .unwrap();
        service
            .update_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueUpdateRequest {
                    agent_id: agent_id.clone(),
                    provider_profile_id: profile.id.clone(),
                    value: Some("projected-secret".to_string()),
                    clear: false,
                },
            )
            .unwrap();

        let preserved = service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
                method_id: "api-key".to_string(),
                values: vec![AgentAuthEnvironmentValue {
                    name: "CODEX_API_KEY".to_string(),
                    value: None,
                    secret: true,
                    optional: false,
                    clear: false,
                }],
            })
            .unwrap();
        assert!(
            service
                .get_acp_profile_config(preserved.id.clone())
                .unwrap()
                .env
                .iter()
                .all(|reference| reference.key != "CODEX_API_KEY")
        );
        assert_eq!(
            service
                .get_agent_model_provider_profile_secret_value(
                    AgentModelProviderProfileSecretValueRequest {
                        agent_id: agent_id.clone(),
                        provider_profile_id: profile.id.clone(),
                    }
                )
                .unwrap()
                .value
                .as_deref(),
            Some("projected-secret")
        );

        service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
                method_id: "api-key".to_string(),
                values: vec![AgentAuthEnvironmentValue {
                    name: "CODEX_API_KEY".to_string(),
                    value: None,
                    secret: true,
                    optional: false,
                    clear: true,
                }],
            })
            .unwrap();
        let cleared = service
            .get_agent_model_provider_profile_secret_value(
                AgentModelProviderProfileSecretValueRequest {
                    agent_id,
                    provider_profile_id: profile.id,
                },
            )
            .unwrap();
        assert_eq!(cleared.value, None);
        assert_eq!(cleared.setup_state, ProviderSecretSetupState::Missing);
    }

    #[test]
    fn agent_auth_environment_rolls_back_keychain_writes_when_database_commit_fails() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "Transactional auth profile".to_string(),
                account_alias: None,
                preset_id: Some("opencode".to_string()),
                config: None,
            })
            .unwrap();
        service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id: agent_id.clone(),
                provider_profile_id: profile.id.clone(),
                method_id: "api-key".to_string(),
                values: vec![AgentAuthEnvironmentValue {
                    name: "OPENCODE_API_KEY".to_string(),
                    value: Some("original-secret".to_string()),
                    secret: true,
                    optional: false,
                    clear: false,
                }],
            })
            .unwrap();
        let config = service.get_acp_profile_config(profile.id.clone()).unwrap();
        let original_lookup = config
            .env
            .iter()
            .find(|reference| reference.key == "OPENCODE_API_KEY")
            .and_then(|reference| reference.secret_lookup_key.clone())
            .unwrap();
        let new_lookup = format!("vibex-agent-auth-{}-SECOND_API_TOKEN", profile.id.as_str());
        {
            let conn = open_database(service.database_path()).unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_agent_auth_profile_update \
                 BEFORE UPDATE ON provider_profiles \
                 BEGIN SELECT RAISE(FAIL, 'forced agent auth persistence failure'); END;",
            )
            .unwrap();
        }

        service
            .update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest {
                agent_id,
                provider_profile_id: profile.id,
                method_id: "api-key".to_string(),
                values: vec![
                    AgentAuthEnvironmentValue {
                        name: "OPENCODE_API_KEY".to_string(),
                        value: Some("replacement-secret".to_string()),
                        secret: true,
                        optional: false,
                        clear: false,
                    },
                    AgentAuthEnvironmentValue {
                        name: "SECOND_API_TOKEN".to_string(),
                        value: Some("new-secret".to_string()),
                        secret: true,
                        optional: false,
                        clear: false,
                    },
                ],
            })
            .unwrap_err();

        assert_eq!(
            secrets::resolve_provider_secret_reference(
                ProviderSecretBackend::OsKeychain,
                ProviderSecretSetupState::Available,
                &original_lookup,
            )
            .unwrap()
            .as_deref(),
            Some("original-secret")
        );
        assert_eq!(
            secrets::resolve_provider_secret_reference(
                ProviderSecretBackend::OsKeychain,
                ProviderSecretSetupState::Available,
                &new_lookup,
            )
            .unwrap(),
            None
        );
        secrets::delete_provider_secret(&original_lookup).unwrap();
    }

    fn spawn_http_probe_server(expected_path: &'static str, response_body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut buffer = [0_u8; 4096];
            let bytes_read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..bytes_read]);
            let path_marker = format!(" {expected_path} ");
            let (status, body) = if request.contains(&path_marker) {
                ("200 OK", response_body)
            } else {
                ("404 Not Found", r#"{"error":"unexpected path"}"#)
            };
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
        });
        format!("http://{address}")
    }

    fn spawn_recording_http_probe_server() -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                let bytes_read = stream.read(&mut buffer).unwrap_or(0);
                if bytes_read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..bytes_read]);
                let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n")
                else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&request[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if request.len() >= header_end + 4 + content_length {
                    break;
                }
            }
            sender.send(String::from_utf8(request).unwrap()).unwrap();
            let body = r#"{"ok":true}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
        });
        (format!("http://{address}"), receiver)
    }

    #[test]
    fn agent_refresh_probes_added_disabled_agent_without_runtime_spawn() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        write_fake_executable(&bin_dir, "opencode");
        let _path_guard = EnvVarGuard::set("PATH", &bin_dir);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: AgentId::parse("opencode").unwrap(),
                added: Some(true),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        let refreshed = service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: AgentId::parse("opencode").unwrap(),
                cwd_scope: None,
            })
            .unwrap();
        assert_eq!(
            refreshed.agent.install_status,
            AgentInstallStatus::Installed
        );
        assert_eq!(refreshed.agent.runtime_status, AgentRuntimeStatus::Disabled);
        assert!(
            refreshed
                .agent
                .diagnostics
                .iter()
                .any(|entry| entry.value == "low_cost_no_runtime_spawn")
        );

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: AgentId::parse("opencode").unwrap(),
                added: Some(false),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        let removed = service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: AgentId::parse("opencode").unwrap(),
                cwd_scope: None,
            })
            .unwrap();
        assert_eq!(removed.agent.install_status, AgentInstallStatus::Disabled);
        assert!(
            removed
                .agent
                .diagnostics
                .iter()
                .any(|entry| entry.value == "removed agents are not probed")
        );
    }

    /// A seeded ACP Profile must not decide whether a refresh succeeds.
    ///
    /// Enabling a catalog Agent writes an internal launch Profile with no
    /// Models. The version refresh reconciles every ACP Profile of that Agent,
    /// so projecting that scaffold used to fail the whole call — and with it
    /// `assemble_management_snapshot`, which the Config Center surfaces as one
    /// error for whatever the reader was actually doing (a Prompt save, an
    /// Agent toggle, a plain refresh).
    #[test]
    fn version_refresh_tolerates_an_unprojectable_seeded_profile() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("cline").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let seeded = service
            .list_runtime_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| profile.agent_id == agent_id)
            .expect("enabling Cline should seed an internal launch profile");
        assert!(
            seeded.configured_models.is_empty(),
            "the seeded profile carries no Models"
        );

        // Put the seeded binding into a state the projector used to refuse:
        // Cline's Model-less scaffold made `cline_overlay` return
        // `agent_projection_cline_provider_unsupported`.
        let conn = service.open_connection().unwrap();
        let binding =
            vibex_db::AgentModelProviderBindingRepository::get_by_legacy_profile(&conn, &seeded.id)
                .unwrap()
                .expect("the seeded profile has a projection binding");
        let mut broken = binding.clone();
        broken.configured_models = vec![vibex_core::AgentConfiguredModelBinding {
            id: vibex_core::AgentConfiguredModelBindingId::new(),
            provider_model_id: "unsupported-model".to_string(),
            agent_model_id: "unsupported-model".to_string(),
            wire_protocol_id: vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
            sdk_adapter_id: None,
            deployment: None,
            enabled: true,
            process_scoped: false,
        }];
        // The repository owns the single-step revision contract.
        broken.revision = binding.revision.saturating_add(1);
        broken.updated_at_ms = binding.updated_at_ms.saturating_add(1);
        vibex_db::AgentModelProviderBindingRepository::update(&conn, &broken, binding.revision)
            .unwrap();
        drop(conn);

        // The refresh records the detected identity even though that binding
        // cannot be projected; it must not return an error.
        service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: agent_id.clone(),
                cwd_scope: None,
            })
            .expect("one unprojectable binding must not fail the refresh");

        // A second pass over an unchanged tree still succeeds, which is what
        // the Config Center does on every load while the Agent's version cache
        // is stale.
        service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id,
                cwd_scope: None,
            })
            .expect("repeated refresh stays successful");
    }

    #[test]
    fn explicit_opencode_refresh_detects_cli_version_for_provider_projection() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        write_fake_executable_with_version(&bin_dir, "opencode", "1.18.11");
        let _path_guard = EnvVarGuard::set("PATH", &bin_dir);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        assert!(service.refresh_detected_agent_versions().unwrap() >= 1);
        let refreshed = service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap()
            .agents
            .into_iter()
            .find(|agent| agent.id == agent_id)
            .unwrap();
        assert!(
            refreshed
                .diagnostics
                .iter()
                .any(|entry| { entry.key == "version" && entry.value == "1.18.11" })
        );

        let runtime = service
            .list_agent_runtime_profiles(&agent_id)
            .unwrap()
            .into_iter()
            .next()
            .expect("enabled OpenCode should have a default ACP runtime");
        assert_eq!(
            runtime.version_identity.agent_version.as_deref(),
            Some("1.18.11")
        );
        let capability = service
            .agent_provider_projection_capability(
                vibex_core::AgentProviderProjectionCapabilityRequest {
                    runtime_profile_id: runtime.id,
                    binding_id: None,
                },
            )
            .unwrap();
        assert_eq!(
            capability.match_kind,
            vibex_core::ProjectionDescriptorMatch::SemverRange
        );
        assert!(
            capability
                .form_controls
                .contains(&vibex_core::AgentProjectionFormControl::ApiKey)
        );

        service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap();
        assert_eq!(
            service.list_agent_runtime_profiles(&agent_id).unwrap()[0]
                .version_identity
                .agent_version
                .as_deref(),
            Some("1.18.11")
        );

        write_fake_executable(&bin_dir, "opencode");
        let refreshed = service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: agent_id.clone(),
                cwd_scope: None,
            })
            .unwrap();
        assert!(refreshed.agent.diagnostics.iter().any(|entry| {
            entry.key == "versionProbe" && entry.value == "agent_version_probe_output_invalid"
        }));
        let runtime = service
            .list_agent_runtime_profiles(&agent_id)
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(runtime.version_identity.agent_version, None);
        let capability = service
            .agent_provider_projection_capability(
                vibex_core::AgentProviderProjectionCapabilityRequest {
                    runtime_profile_id: runtime.id,
                    binding_id: None,
                },
            )
            .unwrap();
        assert_eq!(
            capability.match_kind,
            vibex_core::ProjectionDescriptorMatch::Conservative
        );
        assert!(
            !capability
                .form_controls
                .contains(&vibex_core::AgentProjectionFormControl::ApiKey)
        );
    }

    #[test]
    fn repeated_detected_agent_refresh_is_silent_when_projection_is_unchanged() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        write_fake_executable_with_version(&bin_dir, "opencode", "1.18.11");
        let _path_guard = EnvVarGuard::set("PATH", &bin_dir);
        let listener = Arc::new(RecordingProfileListener::default());
        let service = ProviderConfigService::new(dir.path().join("vibex.db"))
            .with_profile_change_listener(listener.clone());
        let agent_id = AgentId::parse("opencode").unwrap();

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id),
                display_name: "OpenCode ACP".to_string(),
                account_alias: None,
                preset_id: Some("opencode".to_string()),
                config: None,
            })
            .unwrap();
        let profile_mutation_calls = listener.calls.lock().unwrap().len();

        service.refresh_detected_agent_versions().unwrap();
        let calls_after_first_refresh = listener.calls.lock().unwrap().len();
        assert!(
            calls_after_first_refresh > profile_mutation_calls,
            "the first detected version must invalidate the changed projection"
        );

        service.refresh_detected_agent_versions().unwrap();
        assert_eq!(
            listener.calls.lock().unwrap().len(),
            calls_after_first_refresh,
            "an idempotent version refresh must not publish ProfilesChanged"
        );
    }

    #[test]
    fn fresh_detected_agent_version_cache_is_reused_until_ttl() {
        let agent_id = AgentId::parse("opencode").unwrap();
        let discovery = AgentDiscoveryRecord {
            discovery_record_id: "discovery_cache".to_string(),
            agent_id,
            cwd_scope: DEFAULT_AGENT_CWD_SCOPE.to_string(),
            install_status: AgentInstallStatus::Installed,
            config_status: AgentConfigStatus::Configured,
            runtime_status: AgentRuntimeStatus::Ready,
            binary_path: Some("/bin/opencode".to_string()),
            version: Some("1.18.11".to_string()),
            native_config_paths: Vec::new(),
            models: Vec::new(),
            modes: vec!["default".to_string()],
            diagnostics: Vec::new(),
            discovered_at_ms: 10_000,
        };

        assert!(agent_version_cache_is_fresh(
            &discovery,
            10_000 + AGENT_VERSION_CACHE_TTL_MS - 1
        ));
        assert!(!agent_version_cache_is_fresh(
            &discovery,
            10_000 + AGENT_VERSION_CACHE_TTL_MS
        ));
        assert!(!agent_version_cache_is_fresh(
            &AgentDiscoveryRecord {
                version: None,
                ..discovery
            },
            10_000 + 1
        ));
    }

    #[test]
    fn typed_catalog_system_agents_have_trusted_version_probe_binaries() {
        let expected = [
            ("codewhale", "codewhale"),
            ("crow-cli", "crow-cli"),
            ("goose", "goose"),
            ("grok", "grok"),
            ("hermes", "hermes"),
            ("kilo", "kilo"),
            ("kimi", "kimi"),
            ("mistral-vibe", "vibe-acp"),
            ("poolside", "pool"),
            ("stakpak", "stakpak"),
            ("vtcode", "vtcode"),
        ];

        for (agent_id, binary_name) in expected {
            assert_eq!(
                trusted_version_probe_binary_names(agent_id),
                Some(&[binary_name][..]),
                "{agent_id} must only probe its code-owned executable name"
            );
        }
        for pinned_agent in ["copilot", "dirac", "factory-droid", "pi", "qwen-code"] {
            assert_eq!(trusted_version_probe_binary_names(pinned_agent), None);
        }
    }

    #[test]
    fn agent_refresh_distinguishes_native_cli_from_acp_runtime() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        write_fake_executable(&bin_dir, "claude");
        write_fake_executable(&bin_dir, "codex");
        write_fake_executable(&bin_dir, "agy");
        let _path_guard = EnvVarGuard::set("PATH", &bin_dir);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: AgentId::parse("antigravity").unwrap(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        // Antigravity 1.5.x's unified `agy` CLI natively serves `agy acp`.
        let agy_refreshed = service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: AgentId::parse("antigravity").unwrap(),
                cwd_scope: None,
            })
            .unwrap();
        assert_eq!(
            agy_refreshed.agent.install_status,
            AgentInstallStatus::Installed
        );
        assert_eq!(
            agy_refreshed.agent.runtime_status,
            AgentRuntimeStatus::Ready
        );
        assert!(
            agy_refreshed
                .agent
                .diagnostics
                .iter()
                .any(|entry| entry.key == "binaryPath")
        );
        assert!(
            !agy_refreshed
                .agent
                .diagnostics
                .iter()
                .any(|entry| entry.value == "acp_runtime_command_missing")
        );

        for agent_id in ["claude", "codex"] {
            let refreshed = service
                .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                    agent_id: AgentId::parse(agent_id).unwrap(),
                    cwd_scope: None,
                })
                .unwrap();
            assert_eq!(
                refreshed.agent.install_status,
                AgentInstallStatus::Installed
            );
            assert_eq!(
                refreshed.agent.runtime_status,
                AgentRuntimeStatus::Unavailable
            );
            assert!(
                refreshed
                    .agent
                    .diagnostics
                    .iter()
                    .any(|entry| entry.key == "binaryPath")
            );
            assert!(
                refreshed
                    .agent
                    .diagnostics
                    .iter()
                    .any(|entry| entry.value == "acp_runtime_command_missing")
            );
        }

        write_fake_executable(&bin_dir, "codex-acp");
        let refreshed = service
            .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                agent_id: AgentId::parse("codex").unwrap(),
                cwd_scope: None,
            })
            .unwrap();
        assert_eq!(
            refreshed.agent.install_status,
            AgentInstallStatus::Installed
        );
        assert_eq!(refreshed.agent.runtime_status, AgentRuntimeStatus::Ready);
        assert!(
            refreshed
                .agent
                .diagnostics
                .iter()
                .any(|entry| entry.key == "runtimeBinaryPath")
        );
    }

    #[test]
    fn acp_catalog_profile_config_and_preview_are_typed_and_redacted() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let catalog = service.list_acp_catalog_presets().unwrap();
        assert!(
            catalog
                .presets
                .iter()
                .any(|preset| preset.preset_id == "opencode")
        );

        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: None,
                display_name: "OpenCode ACP".to_string(),
                account_alias: Some("local opencode".to_string()),
                preset_id: Some("opencode".to_string()),
                config: None,
            })
            .unwrap();
        assert_eq!(profile.kind, ProviderKind::Acp);
        assert!(profile.default_model.is_none());

        let mut config = service.get_acp_profile_config(profile.id.clone()).unwrap();
        assert_eq!(config.process_strategy, AcpProcessStrategy::PerSession);
        config.env.push(AcpProviderEnvReference {
            key: "OPENCODE_AUTH_TOKEN".to_string(),
            source: AcpProviderEnvSource::SecretReference,
            value: None,
            secret_lookup_key: Some("OPENCODE_AUTH_TOKEN".to_string()),
            redacted_hint: "configured in environment".to_string(),
        });
        config.features.push("session_resume".to_string());
        let updated = service
            .update_acp_profile_config(AcpProviderProfileUpdateRequest {
                provider_profile_id: profile.id.clone(),
                config,
            })
            .unwrap();

        let preview = service
            .preview_injection(ProviderInjectionPreviewRequest {
                provider_profile_id: updated.id,
                project_id: None,
                workspace_id: None,
                session_id: None,
                persist: false,
            })
            .unwrap();
        assert!(
            preview
                .cli_args
                .iter()
                .any(|field| { field.key == "command" && field.value == "/usr/bin/opencode" })
        );
        assert!(
            preview
                .cli_args
                .iter()
                .any(|field| field.key == "arg[0]" && field.value == "acp")
        );
        assert!(
            preview
                .sdk_options
                .iter()
                .any(|field| field.key == "cwdTemplate" && field.value == "{workspaceRoot}")
        );
        assert!(
            preview
                .sdk_options
                .iter()
                .any(|field| field.key == "processStrategy" && field.value == "per_session")
        );
        assert!(
            preview
                .env
                .iter()
                .any(|field| field.key == "OPENCODE_AUTH_TOKEN" && field.secret)
        );
        assert!(!format!("{preview:?}").contains("super-secret"));
        assert!(
            !preview
                .sdk_options
                .iter()
                .any(|field| field.key == ACP_CONFIG_OPTION_KEY)
        );
    }

    #[test]
    fn agent_acp_runtime_config_uses_agent_environment_without_a_provider_profile() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: Some(AgentCommandConfig {
                    command: "/bin/opencode-fixture".to_string(),
                    args: vec!["acp".to_string()],
                }),
                env: Some(std::collections::BTreeMap::from([(
                    "OPENCODE_CONFIG_DIR".to_string(),
                    "/tmp/opencode-fixture".to_string(),
                )])),
                params: None,
                program_preference: None,
            })
            .unwrap();

        let config = service.get_agent_acp_runtime_config(&agent_id).unwrap();
        assert_eq!(config.command, "/bin/opencode-fixture");
        assert_eq!(config.args, vec!["acp"]);
        let env = config
            .env
            .iter()
            .find(|reference| reference.key == "OPENCODE_CONFIG_DIR")
            .unwrap();
        assert_eq!(env.source, AcpProviderEnvSource::Literal);
        assert_eq!(env.value.as_deref(), Some("/tmp/opencode-fixture"));
        assert!(env.secret_lookup_key.is_none());
    }

    #[test]
    fn removing_agent_deletes_runtime_and_auth_snapshots() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        let conn = service.open_connection().unwrap();
        AgentRuntimeOptionSnapshotRepository::upsert_success(
            &conn,
            &vibex_db::AgentRuntimeOptionSnapshotRecord {
                agent_id: agent_id.clone(),
                adapter_identity: None,
                session_config: Some(vibex_core::AgentSessionConfigProbe::default()),
                last_success_at_ms: Some(100),
                last_attempt_at_ms: 100,
                last_error_code: None,
            },
        )
        .unwrap();
        vibex_db::AgentAuthCatalogSnapshotRepository::upsert(
            &conn,
            &vibex_db::AgentAuthCatalogSnapshotRecord {
                agent_id: agent_id.clone(),
                provider_profile_id: None,
                catalog: vibex_core::AgentAuthCatalog {
                    agent_id: agent_id.clone(),
                    methods: Vec::new(),
                    supports_logout: false,
                    status: vibex_core::AgentAuthStatus::Unknown,
                    refreshed_at_ms: 100,
                },
                refreshed_at_ms: 100,
            },
        )
        .unwrap();
        drop(conn);

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(false),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        assert!(
            AgentRuntimeOptionSnapshotRepository::list(&conn)
                .unwrap()
                .into_iter()
                .all(|snapshot| snapshot.agent_id != agent_id)
        );
        assert!(
            vibex_db::AgentAuthCatalogSnapshotRepository::get(&conn, &agent_id, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn managed_runtime_version_requires_the_selected_command() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("claude").unwrap();
        let command = AgentCommandConfig {
            command: "/managed/node".to_string(),
            args: vec!["/managed/claude-agent-acp.js".to_string()],
        };
        let conn = service.open_connection().unwrap();
        vibex_db::AgentManagedInstallationRepository::upsert(
            &conn,
            &vibex_db::AgentManagedInstallationRecord {
                agent_id: agent_id.clone(),
                registry_agent_id: "claude-acp".to_string(),
                state: vibex_core::AgentManagedInstallState {
                    managed: true,
                    status: vibex_core::AgentManagedInstallStatus::Installed,
                    distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Npm),
                    installed_version: Some("0.65.0".to_string()),
                    available_version: Some("0.65.0".to_string()),
                    last_error_code: None,
                    last_error_message: None,
                    updated_at_ms: Some(100),
                    progress: None,
                },
                command: Some(command.clone()),
                install_root: Some("/managed/claude".to_string()),
                updated_at_ms: 100,
            },
        )
        .unwrap();
        drop(conn);

        assert_eq!(
            service
                .managed_agent_runtime_version(&agent_id, &command)
                .unwrap()
                .as_deref(),
            Some("0.65.0")
        );
        assert!(
            service
                .managed_agent_runtime_version(
                    &agent_id,
                    &AgentCommandConfig {
                        command: "claude-agent-acp".to_string(),
                        args: Vec::new(),
                    }
                )
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn acp_capability_probe_projects_typed_config_without_provider_process() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: None,
                display_name: "OpenCode ACP".to_string(),
                account_alias: Some("local opencode".to_string()),
                preset_id: Some("opencode".to_string()),
                config: None,
            })
            .unwrap();

        let result = service
            .run_capability_probes(ProviderRunCapabilityProbesRequest {
                provider_profile_ids: Some(vec![profile.id.clone()]),
                force_refresh: true,
            })
            .unwrap();

        assert_eq!(result.results.len(), 1);
        let probe = &result.results[0];
        assert_eq!(probe.status, ProviderCapabilityProbeStatus::Pass);
        assert_eq!(probe.source, "acp_profile_config");
        // Provider-free projection cannot claim a model list when the preset
        // intentionally carries no synthetic placeholder models.
        assert!(!probe.capabilities.model_list);
        assert!(probe.capabilities.dynamic_modes);
        assert!(probe.capabilities.tool_invocations);
        assert!(probe.capabilities.permission_requests);
        assert!(probe.capabilities.slash_commands);
        assert!(probe.capabilities.skills);
        // The generic ACP runtime implements session/cancel, so bundled
        // presets now grant the interrupt capability.
        assert!(probe.capabilities.interrupt);
        assert!(
            probe
                .diagnostics
                .iter()
                .any(|entry| entry.key == "rawProviderPayloadStored" && entry.value == "false")
        );

        let summaries = service.list_capability_summaries().unwrap();
        let summary = summaries
            .iter()
            .find(|summary| summary.profile.id == profile.id)
            .unwrap();
        assert_eq!(summary.status, ProviderCapabilityProbeStatus::Pass);
        assert!(summary.fresh);
        assert_eq!(summary.capability_source, "acp_profile_config");
        assert!(summary.effective_capabilities.tool_invocations);
        assert!(summary.effective_capabilities.slash_commands);
        assert!(summary.effective_capabilities.skills);
    }

    #[test]
    fn acp_validation_rejects_missing_command_secret_literals_and_duplicate_options() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));

        let missing_config = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Acp,
                display_name: "Broken ACP".to_string(),
                account_alias: None,
                base_url: None,
                default_model: None,
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap_err();
        assert_eq!(missing_config.code, "acp_config_missing");

        let secret_literal = AcpProviderConfig {
            command: "/usr/bin/opencode".to_string(),
            args: vec!["acp".to_string()],
            env: vec![AcpProviderEnvReference {
                key: "OPENCODE_AUTH_TOKEN".to_string(),
                source: AcpProviderEnvSource::Literal,
                value: Some("super-secret".to_string()),
                secret_lookup_key: None,
                redacted_hint: "redacted".to_string(),
            }],
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: vec!["opencode-default".to_string()],
            modes: vec!["default".to_string()],
            features: Vec::new(),
            disabled_tools: Vec::new(),
        };
        let error = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: None,
                display_name: "Unsafe ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(secret_literal),
            })
            .unwrap_err();
        assert_eq!(error.code, "acp_env_literal_secret_rejected");

        let duplicate_options = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Acp,
                display_name: "Duplicate ACP".to_string(),
                account_alias: None,
                base_url: None,
                default_model: None,
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![
                        option_entry(ACP_CONFIG_OPTION_KEY, "{}"),
                        option_entry(ACP_CONFIG_OPTION_KEY, "{}"),
                    ],
                }),
                secret_references: Vec::new(),
            })
            .unwrap_err();
        assert_eq!(duplicate_options.code, "provider_option_key_duplicate");
    }

    #[test]
    fn mcp_validation_is_deterministic_and_preview_includes_enabled_servers() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex MCP target".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let invalid = service
            .validate_mcp_server(McpServerValidateRequest {
                mcp_server_id: None,
                candidate: Some(McpServerCreateRequest {
                    display_name: "Broken stdio".to_string(),
                    transport_kind: McpServerTransportKind::Stdio,
                    status: McpServerStatus::Enabled,
                    scope_kind: McpServerScopeKind::Global,
                    project_id: None,
                    workspace_id: None,
                    command: None,
                    args: Vec::new(),
                    env: Vec::new(),
                    url: None,
                    headers: Vec::new(),
                    description: None,
                    tags: Vec::new(),
                    secret_references: Vec::new(),
                    provider_matrix: Vec::new(),
                }),
            })
            .unwrap();
        assert_eq!(invalid.status, McpServerValidationStatus::Fail);
        assert_eq!(invalid.code, "mcp_server_stdio_command_missing");

        let server = service
            .create_mcp_server(McpServerCreateRequest {
                display_name: "Filesystem tools".to_string(),
                transport_kind: McpServerTransportKind::Stdio,
                status: McpServerStatus::Enabled,
                scope_kind: McpServerScopeKind::Workspace,
                project_id: None,
                workspace_id: None,
                command: Some("mcp-filesystem".to_string()),
                args: vec!["--root".to_string(), "/tmp/workspace".to_string()],
                env: Vec::new(),
                url: None,
                headers: Vec::new(),
                description: None,
                tags: vec!["filesystem".to_string()],
                secret_references: vec![McpServerSecretReferenceCreateRequest {
                    secret_kind: ProviderSecretKind::Environment,
                    backend: ProviderSecretBackend::Placeholder,
                    setup_state: ProviderSecretSetupState::Missing,
                    lookup_key: "MCP_TOKEN".to_string(),
                    display_label: "MCP token".to_string(),
                    redacted_hint: "not configured".to_string(),
                    target: McpSecretTarget::Environment,
                }],
                provider_matrix: vec![McpServerProviderMatrix {
                    provider_kind: ProviderKind::Codex,
                    enabled: true,
                    updated_at_ms: unix_timestamp_ms(),
                }],
            })
            .unwrap();
        let valid = service
            .validate_mcp_server(McpServerValidateRequest {
                mcp_server_id: Some(server.id),
                candidate: None,
            })
            .unwrap();
        assert_eq!(valid.status, McpServerValidationStatus::Pass);
        assert!(
            valid
                .diagnostics
                .iter()
                .any(|entry| entry.key == "noProcessOrNetwork")
        );

        let preview = service
            .preview_injection(ProviderInjectionPreviewRequest {
                provider_profile_id: profile.id,
                project_id: None,
                workspace_id: None,
                session_id: None,
                persist: false,
            })
            .unwrap();
        assert!(
            preview
                .mcp_servers
                .iter()
                .any(|entry| entry.contains("Filesystem tools (stdio) -> codex"))
        );
        assert!(!format!("{preview:?}").contains("secret-token"));
    }

    /// An update carries the environment and headers the caller sent.
    ///
    /// An editor writes the whole record back, so a patch that dropped these
    /// two fields would report a save and leave the server launching without
    /// them. A caller that omits them still leaves what is stored alone.
    #[test]
    fn mcp_server_update_persists_environment_and_headers() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let server = service
            .create_mcp_server(McpServerCreateRequest {
                display_name: "Trace tools".to_string(),
                transport_kind: McpServerTransportKind::Stdio,
                status: McpServerStatus::Enabled,
                scope_kind: McpServerScopeKind::User,
                project_id: None,
                workspace_id: None,
                command: Some("mcp-trace".to_string()),
                args: Vec::new(),
                env: vec![McpServerEnvEntry {
                    name: "TRACE_LEVEL".to_string(),
                    value: "info".to_string(),
                }],
                url: None,
                headers: Vec::new(),
                description: None,
                tags: Vec::new(),
                secret_references: Vec::new(),
                provider_matrix: Vec::new(),
            })
            .unwrap();

        let updated = service
            .update_mcp_server(McpServerUpdateRequest {
                mcp_server_id: server.id.clone(),
                display_name: None,
                transport_kind: None,
                status: None,
                scope_kind: None,
                project_id: None,
                workspace_id: None,
                command: None,
                args: None,
                env: Some(vec![McpServerEnvEntry {
                    name: "TOKEN".to_string(),
                    value: "abc=def".to_string(),
                }]),
                url: None,
                headers: Some(vec![McpServerHeaderEntry {
                    name: "X-Trace".to_string(),
                    value: "on".to_string(),
                }]),
                description: None,
                tags: None,
            })
            .unwrap();
        assert_eq!(
            updated.env,
            vec![McpServerEnvEntry {
                name: "TOKEN".to_string(),
                value: "abc=def".to_string(),
            }]
        );
        assert_eq!(
            updated.headers,
            vec![McpServerHeaderEntry {
                name: "X-Trace".to_string(),
                value: "on".to_string(),
            }]
        );

        let renamed = service
            .update_mcp_server(McpServerUpdateRequest {
                mcp_server_id: server.id.clone(),
                display_name: Some("Renamed trace tools".to_string()),
                transport_kind: None,
                status: None,
                scope_kind: None,
                project_id: None,
                workspace_id: None,
                command: None,
                args: None,
                env: None,
                url: None,
                headers: None,
                description: None,
                tags: None,
            })
            .unwrap();
        assert_eq!(renamed.display_name, "Renamed trace tools");
        assert_eq!(renamed.env, updated.env);
        assert_eq!(renamed.headers, updated.headers);
    }

    #[test]
    fn update_mcp_server_refreshes_native_mcp_file_headers() {
        let dir = tempdir().unwrap();
        let cursor_home = dir.path().join("cursor-home");
        fs::create_dir_all(&cursor_home).unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let cursor_agent = AgentId::parse("cursor").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: cursor_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "configDir": cursor_home })),
                program_preference: None,
            })
            .unwrap();

        let server = service
            .create_mcp_server(McpServerCreateRequest {
                display_name: "Remote Auth".to_string(),
                transport_kind: McpServerTransportKind::Http,
                status: McpServerStatus::Enabled,
                scope_kind: McpServerScopeKind::User,
                project_id: None,
                workspace_id: None,
                command: None,
                args: Vec::new(),
                env: Vec::new(),
                url: Some("https://mcp.example.test/mcp".to_string()),
                headers: vec![McpServerHeaderEntry {
                    name: "Authorization".to_string(),
                    value: "Bearer initial-token".to_string(),
                }],
                description: None,
                tags: Vec::new(),
                secret_references: Vec::new(),
                provider_matrix: Vec::new(),
            })
            .unwrap();
        service
            .set_mcp_server_agent_matrix(McpServerSetAgentMatrixRequest {
                mcp_server_id: server.id.clone(),
                agent_matrix: vec![McpServerAgentMatrix {
                    agent_id: cursor_agent,
                    enabled: true,
                    source_kind: ResourceAgentMatrixSourceKind::Manual,
                    updated_at_ms: unix_timestamp_ms(),
                }],
            })
            .unwrap();

        let mcp_json = cursor_home.join("mcp.json");
        let initial: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&mcp_json).unwrap()).unwrap();
        assert_eq!(
            initial["mcpServers"]["Remote Auth"]["headers"]["Authorization"],
            "Bearer initial-token"
        );

        service
            .update_mcp_server(McpServerUpdateRequest {
                mcp_server_id: server.id,
                display_name: None,
                transport_kind: None,
                status: None,
                scope_kind: None,
                project_id: None,
                workspace_id: None,
                command: None,
                args: None,
                env: None,
                url: None,
                headers: Some(vec![McpServerHeaderEntry {
                    name: "Authorization".to_string(),
                    value: "Bearer updated-token".to_string(),
                }]),
                description: None,
                tags: None,
            })
            .unwrap();

        let refreshed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&mcp_json).unwrap()).unwrap();
        assert_eq!(
            refreshed["mcpServers"]["Remote Auth"]["headers"]["Authorization"],
            "Bearer updated-token"
        );
    }

    #[test]
    fn mcp_discovery_import_is_read_only_and_enables_source_agent() {
        let _env_lock = env_mutex().lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        let codex_home = dir.path().join("codex-home");
        fs::create_dir_all(&codex_home).unwrap();
        let native_config = r#"
[mcp_servers.workspace]
command = "mcp-workspace"
args = ["--root", "/tmp/workspace"]
"#;
        fs::write(codex_home.join("config.toml"), native_config).unwrap();
        let _guard = EnvVarGuard::set("CODEX_HOME", &codex_home);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let codex_agent = AgentId::parse("codex").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": codex_home })),
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let source_path = codex_home.join("config.toml").display().to_string();
        let discovery = discovered
            .discoveries
            .into_iter()
            .find(|discovery| discovery.source_path == source_path)
            .expect("configured Codex MCP source should be discovered");
        assert_eq!(discovery.source_agent_id, codex_agent);
        let result = service
            .import_mcp_servers(McpServerImportRequest {
                selections: vec![McpServerImportSelection {
                    discovery_id: discovery.discovery_id,
                    source_agent_id: codex_agent.clone(),
                    candidate: discovery.candidate.unwrap(),
                    enable_agent_ids: Vec::new(),
                }],
            })
            .unwrap();

        assert_eq!(
            fs::read_to_string(codex_home.join("config.toml")).unwrap(),
            native_config
        );
        assert_eq!(result.created_count, 1);
        let imported = result.imported.first().unwrap();
        assert_eq!(imported.agent_matrix.len(), 1);
        assert_eq!(imported.agent_matrix[0].agent_id, codex_agent);
        assert!(imported.agent_matrix[0].enabled);
    }

    #[test]
    fn mcp_import_existing_server_only_enables_source_agent() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let claude_agent = AgentId::parse("claude").unwrap();
        let codex_agent = AgentId::parse("codex").unwrap();
        let existing = service
            .create_mcp_server(McpServerCreateRequest {
                display_name: "Workspace MCP".to_string(),
                transport_kind: McpServerTransportKind::Stdio,
                status: McpServerStatus::Enabled,
                scope_kind: McpServerScopeKind::User,
                project_id: None,
                workspace_id: None,
                command: Some("mcp-workspace".to_string()),
                args: vec!["--old".to_string()],
                env: Vec::new(),
                url: None,
                headers: Vec::new(),
                description: Some("User curated description".to_string()),
                tags: vec!["curated".to_string()],
                secret_references: Vec::new(),
                provider_matrix: Vec::new(),
            })
            .unwrap();
        service
            .set_mcp_server_agent_matrix(McpServerSetAgentMatrixRequest {
                mcp_server_id: existing.id.clone(),
                agent_matrix: vec![McpServerAgentMatrix {
                    agent_id: claude_agent.clone(),
                    enabled: true,
                    source_kind: ResourceAgentMatrixSourceKind::Manual,
                    updated_at_ms: unix_timestamp_ms(),
                }],
            })
            .unwrap();

        let result = service
            .import_mcp_servers(McpServerImportRequest {
                selections: vec![McpServerImportSelection {
                    discovery_id: "mcp:test".to_string(),
                    source_agent_id: codex_agent.clone(),
                    candidate: McpServerCreateRequest {
                        display_name: "Workspace MCP".to_string(),
                        transport_kind: McpServerTransportKind::Stdio,
                        status: McpServerStatus::Enabled,
                        scope_kind: McpServerScopeKind::User,
                        project_id: None,
                        workspace_id: None,
                        command: Some("mcp-workspace".to_string()),
                        args: vec!["--new".to_string()],
                        env: Vec::new(),
                        url: None,
                        headers: Vec::new(),
                        description: Some("Imported description".to_string()),
                        tags: vec!["imported".to_string()],
                        secret_references: Vec::new(),
                        provider_matrix: Vec::new(),
                    },
                    enable_agent_ids: Vec::new(),
                }],
            })
            .unwrap();

        assert_eq!(result.created_count, 0);
        assert_eq!(result.updated_count, 1);
        let imported = result.imported.first().unwrap();
        assert_eq!(
            imported.description.as_deref(),
            Some("User curated description")
        );
        assert_eq!(imported.args, vec!["--old".to_string()]);
        assert!(
            imported
                .agent_matrix
                .iter()
                .any(|entry| entry.agent_id == claude_agent && entry.enabled)
        );
        assert!(
            imported
                .agent_matrix
                .iter()
                .any(|entry| entry.agent_id == codex_agent && entry.enabled)
        );
    }

    #[test]
    fn market_install_only_enables_agents_that_can_receive_mcp() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let claude = AgentId::parse("claude").unwrap();
        let pi = AgentId::parse("pi").unwrap();
        let result = service
            .install_mcp_market_entry(vibex_core::McpMarketInstallRequest {
                entry_id: "mcp-server/test".to_string(),
                agent_ids: vec![claude.clone(), pi.clone()],
                env_values: Vec::new(),
                candidate: McpServerCreateRequest {
                    display_name: "Market Files".to_string(),
                    transport_kind: McpServerTransportKind::Stdio,
                    status: McpServerStatus::Enabled,
                    scope_kind: McpServerScopeKind::User,
                    project_id: None,
                    workspace_id: None,
                    command: Some("mcp-files".to_string()),
                    args: vec!["--root".to_string()],
                    env: Vec::new(),
                    url: None,
                    headers: Vec::new(),
                    description: Some("From the market".to_string()),
                    tags: vec!["market".to_string()],
                    secret_references: Vec::new(),
                    provider_matrix: Vec::new(),
                },
            })
            .unwrap();

        // A wire Agent is enabled; an Agent with no delivery path is refused
        // instead of being reported as installed.
        assert_eq!(result.enabled_agent_ids, vec![claude.clone()]);
        assert_eq!(result.skipped_agent_ids, vec![pi]);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "marketInstallAgentUnsupported")
        );
        assert!(
            result
                .server
                .agent_matrix
                .iter()
                .any(|entry| entry.agent_id == claude && entry.enabled)
        );
    }

    #[test]
    fn market_install_persists_and_refreshes_its_source_entry() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let claude = AgentId::parse("claude").unwrap();
        let request = |entry_id: &str, icon_url: Option<&str>| {
            let mut tags = vec!["market".to_string(), "team-tools".to_string()];
            if let Some(icon_url) = icon_url {
                tags.push(format!("market-icon:{icon_url}"));
            }
            vibex_core::McpMarketInstallRequest {
                entry_id: entry_id.to_string(),
                agent_ids: vec![claude.clone()],
                env_values: Vec::new(),
                candidate: McpServerCreateRequest {
                    display_name: "Market Files".to_string(),
                    transport_kind: McpServerTransportKind::Stdio,
                    status: McpServerStatus::Enabled,
                    scope_kind: McpServerScopeKind::User,
                    project_id: None,
                    workspace_id: None,
                    command: Some("mcp-files".to_string()),
                    args: Vec::new(),
                    env: Vec::new(),
                    url: None,
                    headers: Vec::new(),
                    description: Some("From the market".to_string()),
                    tags,
                    secret_references: Vec::new(),
                    provider_matrix: Vec::new(),
                },
            }
        };

        let first = service
            .install_mcp_market_entry(request(
                "io.example/files-v1",
                Some("https://cdn.example/files-v1.png"),
            ))
            .unwrap();
        assert!(first.created);
        assert_eq!(
            first.server.tags,
            vec![
                "team-tools".to_string(),
                "market".to_string(),
                "market:io.example/files-v1".to_string(),
                "market-icon:https://cdn.example/files-v1.png".to_string(),
            ]
        );

        let second = service
            .install_mcp_market_entry(request(
                "io.example/files-v2",
                Some("https://cdn.example/files-v2.png"),
            ))
            .unwrap();
        assert!(!second.created);
        assert_eq!(second.server.id, first.server.id);
        assert_eq!(
            second.server.tags,
            vec![
                "team-tools".to_string(),
                "market".to_string(),
                "market:io.example/files-v2".to_string(),
                "market-icon:https://cdn.example/files-v2.png".to_string(),
            ]
        );

        let third = service
            .install_mcp_market_entry(request("io.example/files-v3", None))
            .unwrap();
        assert!(!third.created);
        assert_eq!(
            third.server.tags,
            vec![
                "team-tools".to_string(),
                "market".to_string(),
                "market:io.example/files-v3".to_string(),
            ]
        );
    }

    #[test]
    fn mcp_discovery_scans_added_agents_and_skips_removed_agents() {
        let dir = tempdir().unwrap();
        let codex_home = dir.path().join("codex-disabled-home");
        fs::create_dir_all(&codex_home).unwrap();
        fs::write(
            codex_home.join("config.toml"),
            r#"
[mcp_servers.disabled]
command = "mcp-disabled"
"#,
        )
        .unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let codex_agent = AgentId::parse("codex").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent.clone(),
                added: Some(true),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": codex_home })),
                program_preference: None,
            })
            .unwrap();

        let all_agents = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let source_path = codex_home.join("config.toml").display().to_string();
        assert!(
            all_agents
                .discoveries
                .iter()
                .any(|discovery| discovery.source_path == source_path)
        );

        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent.clone(),
                added: Some(false),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": codex_home })),
                program_preference: None,
            })
            .unwrap();
        let removed_agents = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        assert!(
            !removed_agents
                .discoveries
                .iter()
                .any(|discovery| discovery.source_path == source_path)
        );
    }

    #[test]
    fn mcp_discovery_reads_opencode_mcp_container() {
        let dir = tempdir().unwrap();
        let opencode_home = dir.path().join("opencode-home");
        fs::create_dir_all(&opencode_home).unwrap();
        fs::write(
            opencode_home.join("opencode.json"),
            r#"
{
  "mcp": {
    "deepwiki": {
      "type": "remote",
      "url": "https://mcp.deepwiki.com/mcp",
      "enabled": true
    }
  }
}
"#,
        )
        .unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let opencode_agent = AgentId::parse("opencode").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: opencode_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": opencode_home })),
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let discovery = discovered
            .discoveries
            .into_iter()
            .find(|discovery| {
                discovery
                    .candidate
                    .as_ref()
                    .is_some_and(|candidate| candidate.display_name == "deepwiki")
            })
            .expect("OpenCode mcp container should be discovered");
        let candidate = discovery.candidate.unwrap();
        assert_eq!(candidate.transport_kind, McpServerTransportKind::Http);
        assert_eq!(
            candidate.url.as_deref(),
            Some("https://mcp.deepwiki.com/mcp")
        );
    }

    #[test]
    fn mcp_discovery_reads_added_gemini_default_home() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let gemini_home = dir.path().join("gemini-home");
        fs::create_dir_all(&gemini_home).unwrap();
        fs::write(
            gemini_home.join("settings.json"),
            r#"
{
  "mcpServers": {
    "gemini-http": {
      "httpUrl": "https://example.invalid/mcp"
    },
    "gemini-stdio": {
      "command": "uvx",
      "args": ["mcp-server-fetch"]
    }
  }
}
"#,
        )
        .unwrap();
        let _gemini_guard = EnvVarGuard::set("GEMINI_HOME", &gemini_home);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let gemini_agent = AgentId::parse("gemini").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: gemini_agent,
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let candidates = discovered
            .discoveries
            .iter()
            .filter_map(|discovery| discovery.candidate.as_ref())
            .collect::<Vec<_>>();
        let http = candidates
            .iter()
            .find(|candidate| candidate.display_name == "gemini-http")
            .expect("Gemini HTTP MCP should be discovered from default home");
        assert_eq!(http.transport_kind, McpServerTransportKind::Http);
        assert_eq!(http.url.as_deref(), Some("https://example.invalid/mcp"));
        let stdio = candidates
            .iter()
            .find(|candidate| candidate.display_name == "gemini-stdio")
            .expect("Gemini stdio MCP should be discovered from default home");
        assert_eq!(stdio.transport_kind, McpServerTransportKind::Stdio);
        assert_eq!(stdio.command.as_deref(), Some("uvx"));
        assert_eq!(stdio.args, vec!["mcp-server-fetch".to_string()]);
    }

    #[test]
    fn mcp_discovery_reads_agent_env_config_home() {
        let dir = tempdir().unwrap();
        let xdg_home = dir.path().join("xdg-config");
        let goose_home = xdg_home.join("goose");
        fs::create_dir_all(&goose_home).unwrap();
        fs::write(
            goose_home.join("config.json"),
            r#"
{
  "mcpServers": {
    "goose-env-home": {
      "command": "node",
      "args": ["server.js"]
    }
  }
}
"#,
        )
        .unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let goose_agent = AgentId::parse("goose").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: goose_agent,
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: Some(std::collections::BTreeMap::from([(
                    "XDG_CONFIG_HOME".to_string(),
                    xdg_home.display().to_string(),
                )])),
                params: None,
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let candidate = discovered
            .discoveries
            .iter()
            .filter_map(|discovery| discovery.candidate.as_ref())
            .find(|candidate| candidate.display_name == "goose-env-home")
            .expect("MCP should be discovered from agent env config home");
        assert_eq!(candidate.transport_kind, McpServerTransportKind::Stdio);
        assert_eq!(candidate.command.as_deref(), Some("node"));
        assert_eq!(candidate.args, vec!["server.js".to_string()]);
    }

    #[test]
    fn mcp_discovery_reads_json_mcp_servers_nested_container() {
        let dir = tempdir().unwrap();
        let config_home = dir.path().join("config-home");
        fs::create_dir_all(&config_home).unwrap();
        fs::write(
            config_home.join("settings.json"),
            r#"
{
  "mcp": {
    "servers": {
      "nested-server": {
        "command": "nested-mcp",
        "args": ["--ok"]
      }
    }
  }
}
"#,
        )
        .unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let codex_agent = AgentId::parse("codex").unwrap();
        let config_path = config_home.join("settings.json");
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent,
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigPath": config_path })),
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let candidate = discovered
            .discoveries
            .iter()
            .filter_map(|discovery| discovery.candidate.as_ref())
            .find(|candidate| candidate.display_name == "nested-server")
            .expect("nested mcp.servers container should be discovered");
        assert_eq!(candidate.transport_kind, McpServerTransportKind::Stdio);
        assert_eq!(candidate.command.as_deref(), Some("nested-mcp"));
        assert_eq!(candidate.args, vec!["--ok".to_string()]);
    }

    #[test]
    fn mcp_discovery_reads_yaml_from_added_agent_home() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let goose_home = dir.path().join("goose-home");
        fs::create_dir_all(&goose_home).unwrap();
        fs::write(
            goose_home.join("config.yaml"),
            r#"
mcp_servers:
  goose-stdio:
    command: uvx
    args:
      - mcp-server-fetch
  goose-http:
    url: https://example.invalid/hermes/mcp
    headers:
      Authorization: Bearer should-not-be-stored
"#,
        )
        .unwrap();
        let _goose_guard = EnvVarGuard::set("GOOSE_HOME", &goose_home);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let goose_agent = AgentId::parse("goose").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: goose_agent,
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let candidates = discovered
            .discoveries
            .iter()
            .filter_map(|discovery| discovery.candidate.as_ref())
            .collect::<Vec<_>>();
        let stdio = candidates
            .iter()
            .find(|candidate| candidate.display_name == "goose-stdio")
            .expect("YAML stdio MCP should be discovered from added agent home");
        assert_eq!(stdio.transport_kind, McpServerTransportKind::Stdio);
        assert_eq!(stdio.command.as_deref(), Some("uvx"));
        let http = candidates
            .iter()
            .find(|candidate| candidate.display_name == "goose-http")
            .expect("YAML HTTP MCP should be discovered from added agent home");
        assert_eq!(http.transport_kind, McpServerTransportKind::Http);
        assert_eq!(
            http.url.as_deref(),
            Some("https://example.invalid/hermes/mcp")
        );
        assert_eq!(http.secret_references.len(), 1);
        assert_eq!(http.secret_references[0].lookup_key, "Authorization");
        assert!(!format!("{http:?}").contains("should-not-be-stored"));
    }

    #[test]
    fn mcp_discovery_imports_header_mcp_without_plaintext_secret() {
        let dir = tempdir().unwrap();
        let codex_home = dir.path().join("codex-header-home");
        fs::create_dir_all(&codex_home).unwrap();
        let source_path = codex_home.join("config.toml");
        fs::write(
            &source_path,
            r#"
[mcp_servers.stitch]
type = "http"
url = "https://stitch.googleapis.com/mcp"

[mcp_servers.stitch.http_headers]
Authorization = "Bearer should-not-be-stored"
"#,
        )
        .unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let codex_agent = AgentId::parse("codex").unwrap();
        let expected_source_path = source_path.display().to_string();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": codex_home })),
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: None,
            })
            .unwrap();
        let discovery = discovered
            .discoveries
            .into_iter()
            .find(|discovery| {
                discovery.source_path == expected_source_path
                    && discovery
                        .candidate
                        .as_ref()
                        .is_some_and(|candidate| candidate.display_name == "stitch")
            })
            .expect("header-backed HTTP MCP should be discovered");
        let candidate = discovery.candidate.unwrap();
        assert_eq!(candidate.transport_kind, McpServerTransportKind::Http);
        assert_eq!(
            candidate.url.as_deref(),
            Some("https://stitch.googleapis.com/mcp")
        );
        assert_eq!(candidate.secret_references.len(), 1);
        assert_eq!(
            candidate.secret_references[0].secret_kind,
            ProviderSecretKind::Header
        );
        assert_eq!(candidate.secret_references[0].lookup_key, "Authorization");
        assert_eq!(
            candidate.secret_references[0].target,
            McpSecretTarget::Header
        );

        let result = service
            .import_mcp_servers(McpServerImportRequest {
                selections: vec![McpServerImportSelection {
                    discovery_id: discovery.discovery_id,
                    source_agent_id: codex_agent,
                    candidate,
                    enable_agent_ids: Vec::new(),
                }],
            })
            .unwrap();
        let imported = result.imported.first().unwrap();
        assert_eq!(imported.display_name, "stitch");
        assert_eq!(imported.secret_references.len(), 1);
        assert_eq!(imported.secret_references[0].lookup_key, "Authorization");
        assert_eq!(
            imported.secret_references[0].redacted_hint,
            "present in native config; configure in Vibex"
        );
        assert!(!format!("{imported:?}").contains("should-not-be-stored"));
    }

    #[test]
    fn skill_prompt_validation_and_preview_are_provider_free() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex skill target".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let invalid_skill = service
            .validate_skill(SkillValidateRequest {
                skill_id: None,
                candidate: Some(SkillCreateRequest {
                    display_name: "Broken manual skill".to_string(),
                    source_kind: SkillSourceKind::Manual,
                    status: SkillStatus::Enabled,
                    scope_kind: SkillScopeKind::Global,
                    project_id: None,
                    workspace_id: None,
                    source_uri: None,
                    description: None,
                    tags: Vec::new(),
                    content_preview: None,
                    body: None,
                    provider_matrix: Vec::new(),
                }),
            })
            .unwrap();
        assert_eq!(invalid_skill.status, SkillValidationStatus::Fail);
        assert_eq!(invalid_skill.code, "skill_manual_content_missing");

        let skill = service
            .create_skill(SkillCreateRequest {
                display_name: "Rust quality guide".to_string(),
                source_kind: SkillSourceKind::Manual,
                status: SkillStatus::Enabled,
                scope_kind: SkillScopeKind::Workspace,
                project_id: None,
                workspace_id: None,
                source_uri: None,
                description: Some("Prefer package-scoped cargo checks.".to_string()),
                tags: vec!["rust".to_string()],
                content_preview: Some("cargo test -p vibex-db skill".to_string()),
                body: Some("cargo test -p vibex-db skill".to_string()),
                provider_matrix: vec![SkillProviderMatrix {
                    provider_kind: ProviderKind::Codex,
                    enabled: true,
                    updated_at_ms: unix_timestamp_ms(),
                }],
            })
            .unwrap();
        let valid_skill = service
            .validate_skill(SkillValidateRequest {
                skill_id: Some(skill.id),
                candidate: None,
            })
            .unwrap();
        assert_eq!(valid_skill.status, SkillValidationStatus::Pass);
        assert!(
            valid_skill
                .diagnostics
                .iter()
                .any(|entry| entry.key == "noNetworkOrNativeWrite")
        );

        let invalid_prompt = service
            .validate_prompt(PromptValidateRequest {
                prompt_id: None,
                candidate: Some(PromptCreateRequest {
                    display_name: "Empty body".to_string(),
                    kind: PromptKind::ReusablePrompt,
                    status: PromptStatus::Enabled,
                    scope_kind: PromptScopeKind::User,
                    project_id: None,
                    workspace_id: None,
                    body: " ".to_string(),
                    description: None,
                    tags: Vec::new(),
                }),
            })
            .unwrap();
        assert_eq!(invalid_prompt.status, PromptValidationStatus::Fail);
        assert_eq!(invalid_prompt.code, "prompt_body_empty");

        let prompt = service
            .create_prompt(PromptCreateRequest {
                display_name: "Release digest".to_string(),
                kind: PromptKind::ReusablePrompt,
                status: PromptStatus::Enabled,
                scope_kind: PromptScopeKind::User,
                project_id: None,
                workspace_id: None,
                body: "Summarize changes and residual risks.".to_string(),
                description: Some("Reusable release prompt".to_string()),
                tags: vec!["release".to_string()],
            })
            .unwrap();
        let valid_prompt = service
            .validate_prompt(PromptValidateRequest {
                prompt_id: Some(prompt.id),
                candidate: None,
            })
            .unwrap();
        assert_eq!(valid_prompt.status, PromptValidationStatus::Pass);

        let preview = service
            .preview_injection(ProviderInjectionPreviewRequest {
                provider_profile_id: profile.id,
                project_id: None,
                workspace_id: None,
                session_id: None,
                persist: false,
            })
            .unwrap();
        assert!(
            preview
                .skills
                .iter()
                .any(|entry| entry.contains("Skill: Rust quality guide"))
        );
        assert!(
            preview
                .skills
                .iter()
                .any(|entry| entry.contains("Prompt: Release digest"))
        );
    }

    #[test]
    fn skill_discovery_import_is_read_only_and_enables_source_agent() {
        let _env_lock = env_mutex().lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        let agents_home = dir.path().join("agents-home");
        let skill_dir = agents_home.join("skills").join("rust-quality");
        fs::create_dir_all(&skill_dir).unwrap();
        let manifest = "---\nname: Rust Quality\ndescription: Keep checks scoped.\n---\n# Rust Quality\nRun cargo checks.";
        let manifest_path = skill_dir.join("SKILL.md");
        fs::write(&manifest_path, manifest).unwrap();
        let _guard = EnvVarGuard::set("AGENTS_HOME", &agents_home);
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let claude_agent = AgentId::parse("claude").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: claude_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "skillsDir": agents_home.join("skills") })),
                program_preference: None,
            })
            .unwrap();

        let discovered = service
            .discover_skill_sources(SkillDiscoverRequest {
                source_agent_id: None,
                workspace_id: None,
            })
            .unwrap();
        let source_path = manifest_path.display().to_string();
        let discovery = discovered
            .discoveries
            .into_iter()
            .find(|discovery| discovery.source_path == source_path)
            .expect("configured Skill source should be discovered");
        assert_eq!(discovery.source_agent_id, claude_agent);
        let result = service
            .import_skills(SkillImportRequest {
                selections: vec![SkillImportSelection {
                    discovery_id: discovery.discovery_id,
                    source_agent_id: claude_agent.clone(),
                    source_path: discovery.source_path,
                    display_name: discovery.display_name,
                    command_name: discovery.command_name,
                    description: discovery.description,
                    content_preview: discovery.content_preview,
                    body: discovery.body,
                    enable_agent_ids: Vec::new(),
                }],
            })
            .unwrap();

        assert_eq!(fs::read_to_string(manifest_path).unwrap(), manifest);
        assert_eq!(result.created_count, 1);
        let imported = result.imported.first().unwrap();
        assert_eq!(imported.agent_matrix.len(), 1);
        assert_eq!(imported.agent_matrix[0].agent_id, claude_agent);
        assert!(imported.agent_matrix[0].enabled);
    }

    #[test]
    fn hook_install_preview_is_preview_only_and_persisted() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let hook = service
            .create_hook(HookCreateRequest {
                display_name: "Terminal activity audit".to_string(),
                provider_kind: ProviderKind::Claude,
                event_kind: HookEventKind::TerminalActivity,
                status: HookStatus::Draft,
                command_preview: Some("vibex hook terminal-activity".to_string()),
                managed_marker: Some("VIBEX-MANAGED-HOOK:test".to_string()),
                description: Some("Preview-only hook intent".to_string()),
            })
            .unwrap();

        let preview = service
            .preview_hook_install(HookInstallPreviewRequest {
                hook_id: hook.id.clone(),
                target_path: Some("~/.claude/settings.json".to_string()),
            })
            .unwrap();
        assert_eq!(preview.hook_id, hook.id);
        assert_eq!(preview.marker, "VIBEX-MANAGED-HOOK:test");
        assert!(preview.redacted_preview.contains("preview only"));
        assert!(
            service
                .list_hooks()
                .unwrap()
                .iter()
                .any(|hook| hook.install_state == HookInstallState::PreviewOnly)
        );
    }

    #[test]
    fn no_longer_seeds_local_default_placeholders() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profiles = service.list_profiles().unwrap();

        // A per-kind placeholder used to be seeded so a caller always had an id. It
        // named a row with no address, no Key and no models, and every step that
        // received it had to know it was fake. Nothing creates one now, so the first
        // read of a fresh database finds no Providers at all — which is the truth.
        for kind in [ProviderKind::Codex, ProviderKind::Claude, ProviderKind::Acp] {
            assert!(
                profiles
                    .iter()
                    .all(|profile| profile.id.as_str() != kind.local_default_profile_id()),
                "{} must not be seeded",
                kind.local_default_profile_id()
            );
        }
    }

    #[test]
    fn model_provider_views_hide_internal_profiles_and_keep_user_profiles() {
        let _env_lock = env_mutex().lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let agent_id = AgentId::parse("opencode").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let runtime_profile = service
            .list_runtime_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| {
                profile.agent_id == agent_id
                    && provider_option_value(
                        &profile.provider_options,
                        INTERNAL_PROFILE_ROLE_OPTION_KEY,
                    )
                    .as_deref()
                        == Some(INTERNAL_AGENT_RUNTIME_PROFILE_ROLE)
            })
            .expect("enabling OpenCode should seed an internal runtime profile");
        let user_model_profile = service
            .create_agent_model_provider_profile(AgentModelProviderProfileCreateRequest {
                agent_id: agent_id.clone(),
                display_name: "OpenCode ACP".to_string(),
                account_alias: None,
                base_url: Some("https://relay.example.invalid/v1".to_string()),
                default_model: Some("user-model".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();
        assert_eq!(
            provider_option_value(
                &user_model_profile.provider_options,
                INTERNAL_PROFILE_ROLE_OPTION_KEY,
            ),
            None,
            "a user model-provider profile must not inherit the runtime-only role marker"
        );

        let legacy_config = service.get_agent_acp_runtime_config(&agent_id).unwrap();
        let legacy_runtime_profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "OpenCode ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(legacy_config),
            })
            .unwrap();
        assert_eq!(
            provider_option_value(
                &legacy_runtime_profile.provider_options,
                INTERNAL_PROFILE_ROLE_OPTION_KEY,
            ),
            None,
            "legacy seeded profiles predate the explicit role marker"
        );

        let user_acp_profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "My OpenCode runtime".to_string(),
                account_alias: None,
                preset_id: Some("opencode".to_string()),
                config: None,
            })
            .unwrap();
        let visible_ids = service
            .list_agent_model_provider_profiles(AgentModelProviderProfileListRequest {
                agent_id: agent_id.clone(),
                include_disabled: true,
            })
            .unwrap()
            .profiles
            .into_iter()
            .map(|entry| entry.profile.id)
            .collect::<HashSet<_>>();
        assert!(!visible_ids.contains(&runtime_profile.id));
        assert!(!visible_ids.contains(&legacy_runtime_profile.id));
        assert!(visible_ids.contains(&user_acp_profile.id));
        assert!(visible_ids.contains(&user_model_profile.id));
        assert_eq!(
            visible_ids,
            HashSet::from([user_acp_profile.id.clone(), user_model_profile.id.clone()])
        );

        let global_visible_ids = service
            .list_profiles()
            .unwrap()
            .into_iter()
            .map(|profile| profile.id)
            .collect::<HashSet<_>>();
        assert_eq!(global_visible_ids, visible_ids);

        let hidden_ids = HashSet::from([
            runtime_profile.id.clone(),
            legacy_runtime_profile.id.clone(),
        ]);
        assert!(
            service
                .list_health_summaries()
                .unwrap()
                .iter()
                .all(|summary| !hidden_ids.contains(&summary.profile.id))
        );
        assert!(
            service
                .list_capability_summaries()
                .unwrap()
                .iter()
                .all(|summary| !hidden_ids.contains(&summary.profile.id))
        );
        assert!(
            service
                .list_usage_summaries(ProviderUsageListRequest {
                    provider_profile_ids: None,
                    include_empty: true,
                })
                .unwrap()
                .iter()
                .all(|summary| !hidden_ids.contains(&summary.profile.id))
        );

        assert!(
            service
                .run_health_probes(ProviderRunHealthProbesRequest {
                    provider_profile_ids: Some(vec![runtime_profile.id.clone()]),
                    probe_kinds: Some(vec![ProviderHealthProbeKind::AuthStatus]),
                })
                .unwrap()
                .results
                .is_empty()
        );
        assert!(
            service
                .run_capability_probes(ProviderRunCapabilityProbesRequest {
                    provider_profile_ids: Some(vec![legacy_runtime_profile.id]),
                    force_refresh: true,
                })
                .unwrap()
                .results
                .is_empty()
        );
    }

    #[test]
    fn health_probe_is_provider_free_and_redacted() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex missing secret".to_string(),
                account_alias: None,
                base_url: Some("https://api.openai.invalid/v1".to_string()),
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: vec![placeholder_secret(
                    ProviderSecretKind::ApiKey,
                    "OPENAI_API_KEY",
                    "OpenAI API key",
                )],
            })
            .unwrap();

        let result = service
            .run_health_probes(ProviderRunHealthProbesRequest {
                provider_profile_ids: Some(vec![profile.id.clone()]),
                probe_kinds: Some(vec![ProviderHealthProbeKind::AuthStatus]),
            })
            .unwrap();

        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].status, ProviderHealthStatus::Fail);
        assert!(!format!("{result:?}").contains("sk-"));
        assert!(
            service
                .list_health_summaries()
                .unwrap()
                .iter()
                .any(|summary| {
                    summary.profile.id == profile.id
                        && summary.overall_status == ProviderHealthStatus::Fail
                })
        );
    }

    #[test]
    fn usage_summary_reads_separate_provider_usage_records() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let codex_profile = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex usage profile".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();
        let conn = service.open_connection().unwrap();
        let now = unix_timestamp_ms();
        ProviderUsageRepository::insert(
            &conn,
            &ProviderUsageRecord {
                usage_record_id: RequestId::new(),
                provider_profile_id: codex_profile.id.clone(),
                provider_kind: ProviderKind::Codex,
                source: "test".to_string(),
                unit: ProviderUsageUnit::Percent,
                label: "Codex quota".to_string(),
                used: Some(25.0),
                limit_value: Some(100.0),
                remaining: Some(75.0),
                window: Some(ProviderUsageWindow {
                    label: "daily".to_string(),
                    started_at_ms: None,
                    ends_at_ms: None,
                }),
                recorded_at_ms: now,
                metadata: Vec::new(),
            },
        )
        .unwrap();

        let summaries = service
            .list_usage_summaries(ProviderUsageListRequest {
                provider_profile_ids: Some(vec![codex_profile.id.clone()]),
                include_empty: true,
            })
            .unwrap();
        let summary = summaries
            .iter()
            .find(|summary| summary.profile.id == codex_profile.id)
            .expect("the user-created profile should remain visible in usage summaries");
        assert_eq!(summary.balances[0].label, "Codex quota");
        assert_eq!(summary.balances[0].remaining, Some(75.0));
    }

    #[test]
    fn failover_recommendation_is_advisory_only() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let source = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex source".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();
        let candidate = service
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: "Codex candidate".to_string(),
                account_alias: None,
                base_url: None,
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        let now = unix_timestamp_ms();
        for (profile, status) in [
            (&source, ProviderHealthStatus::Fail),
            (&candidate, ProviderHealthStatus::Pass),
        ] {
            ProviderHealthRepository::insert(
                &conn,
                &ProviderHealthProbeResult {
                    health_record_id: RequestId::new(),
                    provider_profile_id: profile.id.clone(),
                    provider_kind: profile.kind,
                    probe_kind: ProviderHealthProbeKind::AuthStatus,
                    status,
                    summary: "test signal".to_string(),
                    latency_ms: Some(0),
                    checked_at_ms: now,
                    expires_at_ms: Some(now + 60_000),
                    diagnostics: Vec::new(),
                },
            )
            .unwrap();
        }

        let recommendations = service
            .list_failover_recommendations(ProviderFailoverRecommendationRequest {
                provider_profile_ids: Some(vec![source.id.clone()]),
                max_candidates_per_profile: Some(1),
            })
            .unwrap();
        assert_eq!(
            recommendations[0].status,
            ProviderFailoverRecommendationStatus::Recommended
        );
        assert_eq!(
            recommendations[0]
                .candidate_profile
                .as_ref()
                .map(|profile| profile.id.clone()),
            Some(candidate.id)
        );
    }

    /// A draft is described to the fetch path exactly as a saved Profile is, so
    /// the Models it already configures can pin the protocol and a per-protocol
    /// address override still wins over the typed default URL.
    #[test]
    fn provider_draft_fetch_describes_the_editor_draft_as_a_profile() {
        let agent_id = AgentId::parse("deepseek-harness").unwrap();
        let draft = AgentModelProviderDraftFetchModelsRequest {
            agent_id: agent_id.clone(),
            base_url: "  https://gateway.example.invalid  ".to_string(),
            api_key: "draft-key".to_string(),
            configured_models: vec![ProviderConfiguredModel {
                id: "claude-draft".to_string(),
                display_name: None,
                enabled: true,
                wire_api: Some(vibex_core::ProviderModelWireApi::AnthropicMessages),
                capabilities: Default::default(),
            }],
            provider_options: Some(ProviderOptions {
                schema_version: 1,
                entries: vec![option_entry(
                    vibex_core::ProviderModelWireApi::AnthropicMessages
                        .protocol_base_url_option_key(),
                    "https://anthropic.example.invalid",
                )],
            }),
        };

        let profile = draft_provider_profile(&draft);

        assert_eq!(profile.agent_id, agent_id);
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://gateway.example.invalid"),
            "the typed address is trimmed like a saved one"
        );
        // The draft's own Model pins the protocol, and the override beside it
        // is the endpoint that protocol actually calls.
        assert_eq!(
            effective_profile_wire_api(&profile).unwrap(),
            Some(vibex_core::ProviderModelWireApi::AnthropicMessages)
        );
        assert_eq!(
            profile_protocol_base_url(
                &profile,
                vibex_core::ProviderModelWireApi::AnthropicMessages
            ),
            Some("https://anthropic.example.invalid")
        );
        assert_eq!(profile.default_model.as_deref(), Some("claude-draft"));
    }

    /// A blank draft key means "this endpoint authenticates nothing", not a
    /// validation failure: a local model server answers without a credential,
    /// and the request must leave without an empty `Authorization` header.
    #[test]
    fn a_draft_without_a_key_fetches_from_a_local_endpoint() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            while request
                .windows(4)
                .position(|part| part == b"\r\n\r\n")
                .is_none()
            {
                let bytes_read = stream.read(&mut buffer).unwrap_or(0);
                if bytes_read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..bytes_read]);
            }
            sender
                .send(String::from_utf8_lossy(&request).to_string())
                .ok();
            let body = r#"{"data":[{"id":"local-model"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
        });

        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let response = service
            .fetch_agent_model_provider_draft_models(AgentModelProviderDraftFetchModelsRequest {
                agent_id: AgentId::parse("deepseek-harness").unwrap(),
                base_url: format!("http://{address}/v1"),
                api_key: "   ".to_string(),
                configured_models: Vec::new(),
                provider_options: Some(ProviderOptions {
                    schema_version: 1,
                    entries: vec![option_entry(
                        "wireApi",
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                    )],
                }),
            })
            .expect("a keyless local endpoint should still list its models");

        assert_eq!(
            response
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["local-model"]
        );
        let request = receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the endpoint should have been asked");
        assert!(
            !request.to_ascii_lowercase().contains("authorization:"),
            "a blank key must not be sent as an empty credential: {request}"
        );
    }

    #[test]
    fn user_cli_compatibility_policy_gates_incompatible_versions_and_falls_back_to_managed() {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let bin_dir = dir.path().join("user-bin");
        write_fake_executable(&bin_dir, "kimi");
        let user_kimi = bin_dir.join(if cfg!(windows) { "kimi.cmd" } else { "kimi" });
        let _path_guard = EnvVarGuard::set("PATH", &bin_dir);

        let service = ProviderConfigService::new(&db_path);
        let agent_id = AgentId::parse("kimi").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(AgentProgramPreference::PreferUser),
            })
            .unwrap();

        // Record an incompatible probed user CLI version (< 1.0.0) without a managed copy.
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            AgentDiscoveryRepository::insert(
                &conn,
                &AgentDiscoveryRecord {
                    discovery_record_id: "disc-kimi-old".to_string(),
                    agent_id: agent_id.clone(),
                    cwd_scope: DEFAULT_AGENT_CWD_SCOPE.to_string(),
                    install_status: AgentInstallStatus::Installed,
                    config_status: AgentConfigStatus::Configured,
                    runtime_status: AgentRuntimeStatus::Ready,
                    binary_path: Some(user_kimi.to_string_lossy().into_owned()),
                    version: Some("0.8.2".to_string()),
                    native_config_paths: Vec::new(),
                    models: Vec::new(),
                    modes: vec!["default".to_string()],
                    diagnostics: Vec::new(),
                    discovered_at_ms: unix_timestamp_ms(),
                },
            )
            .unwrap();
        }

        let snapshot = service
            .list_agents_cached(AgentListRequest {
                include_disabled: true,
            })
            .unwrap()
            .agents
            .into_iter()
            .find(|agent| agent.id == agent_id)
            .expect("kimi snapshot");
        assert_eq!(snapshot.runtime_status, AgentRuntimeStatus::Unavailable);
        assert!(matches!(
            snapshot.resolved_origin,
            Some(ResolvedAgentProgramOrigin::Unavailable { ref reason })
                if reason.contains("0.8.2") && reason.contains("1.0.0")
        ));
        let launch_err = service.get_agent_acp_runtime_config(&agent_id).unwrap_err();
        assert_eq!(launch_err.code, "user_cli_version_incompatible");

        // Once a usable managed copy is installed, resolution transparently degrades to ManagedCopy.
        let managed_root = dir.path().join("managed/agents/kimi/2.11.0");
        std::fs::create_dir_all(&managed_root).unwrap();
        let managed_bin = managed_root.join("kimi");
        std::fs::write(&managed_bin, b"#!/bin/sh\n").unwrap();
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: agent_id.clone(),
                    registry_agent_id: "kimi".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Npm),
                        installed_version: Some("2.11.0".to_string()),
                        available_version: Some("2.11.0".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(unix_timestamp_ms()),
                        progress: None,
                    },
                    command: Some(AgentCommandConfig {
                        command: managed_bin.to_string_lossy().into_owned(),
                        args: vec!["acp".to_string()],
                    }),
                    install_root: Some(managed_root.to_string_lossy().into_owned()),
                    updated_at_ms: unix_timestamp_ms(),
                },
            )
            .unwrap();
        }

        let resolved = service.resolve_agent_program_for_agent(&agent_id).unwrap();
        assert!(matches!(
            resolved.origin,
            ResolvedAgentProgramOrigin::ManagedCopy { ref binary_path, .. }
                if binary_path == &managed_bin.to_string_lossy()
        ));
        let launch_cfg = service.get_agent_acp_runtime_config(&agent_id).unwrap();
        assert_eq!(launch_cfg.command, managed_bin.to_string_lossy());
    }

    #[test]
    fn get_acp_profile_config_for_launch_dynamically_follows_prefer_user_and_preserves_custom_commands()
     {
        let _env_lock = env_mutex().lock().unwrap();
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let empty_path_dir = dir.path().join("empty-bin");
        std::fs::create_dir_all(&empty_path_dir).unwrap();
        let managed_root = dir.path().join("managed/agents/opencode/1.0.0");
        std::fs::create_dir_all(&managed_root).unwrap();
        let managed_bin = managed_root.join("opencode");
        std::fs::write(&managed_bin, b"#!/bin/sh\n").unwrap();

        let service = ProviderConfigService::new(&db_path);
        let agent_id = AgentId::parse("opencode").unwrap();

        // Install managed copy while no user CLI is on PATH, and create a ProviderProfile under PreferUser.
        {
            let _path_guard = EnvVarGuard::set("PATH", &empty_path_dir);
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: agent_id.clone(),
                    registry_agent_id: "opencode".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Binary),
                        installed_version: Some("1.0.0".to_string()),
                        available_version: Some("1.0.0".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(unix_timestamp_ms()),
                        progress: None,
                    },
                    command: Some(AgentCommandConfig {
                        command: managed_bin.to_string_lossy().into_owned(),
                        args: vec!["acp".to_string()],
                    }),
                    install_root: Some(managed_root.to_string_lossy().into_owned()),
                    updated_at_ms: unix_timestamp_ms(),
                },
            )
            .unwrap();
            drop(conn);

            service
                .update_agent_config(AgentUpdateConfigRequest {
                    agent_id: agent_id.clone(),
                    added: Some(true),
                    enabled: Some(true),
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: None,
                    env: None,
                    params: None,
                    program_preference: Some(AgentProgramPreference::PreferUser),
                })
                .unwrap();
        }

        let managed_profile = {
            let _path_guard = EnvVarGuard::set("PATH", &empty_path_dir);
            service
                .create_acp_profile(vibex_core::AcpProviderProfileCreateRequest {
                    agent_id: Some(agent_id.clone()),
                    display_name: "Managed fallback profile".to_string(),
                    account_alias: None,
                    preset_id: None,
                    config: Some(AcpProviderConfig {
                        command: managed_bin.to_string_lossy().into_owned(),
                        args: vec!["acp".to_string()],
                        env: Vec::new(),
                        cwd_template: Some("{workspaceRoot}".to_string()),
                        process_strategy: AcpProcessStrategy::default(),
                        terminal_tools: false,
                        terminal_auth: false,
                        models: Vec::new(),
                        modes: Vec::new(),
                        features: default_acp_preset_features(),
                        disabled_tools: Vec::new(),
                    }),
                })
                .unwrap()
        };

        // An explicit custom wrapper profile must never be hijacked by dynamic resolution.
        let custom_wrapper = dir.path().join("my-custom-acp-wrapper");
        std::fs::write(&custom_wrapper, b"#!/bin/sh\n").unwrap();
        let custom_profile = service
            .create_acp_profile(vibex_core::AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "Custom wrapper profile".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: custom_wrapper.to_string_lossy().into_owned(),
                    args: vec!["--serve".to_string()],
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: AcpProcessStrategy::default(),
                    terminal_tools: false,
                    terminal_auth: false,
                    models: Vec::new(),
                    modes: Vec::new(),
                    features: default_acp_preset_features(),
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();

        // Later, the user installs a local `opencode` CLI on PATH without manually re-saving the profile.
        let user_bin_dir = dir.path().join("user-bin");
        write_fake_executable(&user_bin_dir, "opencode");
        let user_opencode = user_bin_dir.join(if cfg!(windows) {
            "opencode.cmd"
        } else {
            "opencode"
        });
        let _path_guard = EnvVarGuard::set("PATH", &user_bin_dir);

        let dynamic_launch = service
            .get_acp_profile_config_for_launch(managed_profile.id.clone())
            .unwrap();
        assert_eq!(dynamic_launch.command, user_opencode.to_string_lossy());
        assert_eq!(dynamic_launch.args, vec!["acp".to_string()]);

        let custom_launch = service
            .get_acp_profile_config_for_launch(custom_profile.id.clone())
            .unwrap();
        assert_eq!(custom_launch.command, custom_wrapper.to_string_lossy());
        assert_eq!(custom_launch.args, vec!["--serve".to_string()]);

        // Switching preference to PreferManaged immediately resolves back to managed_bin on launch.
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id,
                added: None,
                enabled: None,
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(AgentProgramPreference::PreferManaged),
            })
            .unwrap();
        let managed_launch = service
            .get_acp_profile_config_for_launch(managed_profile.id)
            .unwrap();
        assert_eq!(managed_launch.command, managed_bin.to_string_lossy());
    }
}

#[cfg(test)]
mod shared_provider_probe_tests {
    use super::*;
    use std::io::Read;
    use tempfile::tempdir;

    /// Fetching or testing a shared Provider builds its probe Profile first;
    /// an invalid internal Agent id failed every such request up front.
    #[test]
    fn a_shared_provider_probe_profile_builds() {
        let profile = vibex_core::ModelProviderProfile {
            display_name: "Probe".to_string(),
            ..Default::default()
        };
        let probe = shared_provider_probe_profile(&profile).expect("probe profile builds");
        assert_eq!(probe.agent_id.as_str(), "provider-probe");
    }

    fn shared_profile_with_endpoint(url: &str) -> vibex_core::ModelProviderProfile {
        vibex_core::ModelProviderProfile {
            display_name: "Undeclared".to_string(),
            endpoints: vec![vibex_core::ModelProviderEndpoint {
                id: "api".to_string(),
                kind: vibex_core::ModelProviderEndpointKind::Api,
                url: url.to_string(),
                wire_protocol_id: None,
            }],
            configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                id: "relay-model".to_string(),
                display_name: None,
                enabled: true,
                metadata: Vec::new(),
                capabilities: Default::default(),
            }],
            default_model_id: Some("relay-model".to_string()),
            ..Default::default()
        }
    }

    /// Serves a model list at `/models` and answers anything else with `404`,
    /// recording the paths it was asked for.
    fn spawn_shared_provider_server() -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                while request
                    .windows(4)
                    .position(|part| part == b"\r\n\r\n")
                    .is_none()
                {
                    let bytes_read = stream.read(&mut buffer).unwrap_or(0);
                    if bytes_read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..bytes_read]);
                }
                let request_line = String::from_utf8_lossy(&request)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                sender.send(request_line.clone()).ok();
                let (status, body) =
                    if request_line.contains("/v1/models ") || request_line.contains(" /models ") {
                        (
                            "200 OK",
                            r#"{"data":[{"id":"relay-model"},{"id":"second-model"}]}"#,
                        )
                    } else {
                        ("404 Not Found", r#"{"error":"no such route"}"#)
                    };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
            }
        });
        (format!("http://{address}"), receiver)
    }

    #[test]
    fn an_undeclared_shared_provider_fetches_models_instead_of_refusing() {
        let (base_url, requested) = spawn_shared_provider_server();
        let profile = shared_profile_with_endpoint(&base_url);

        let (models, diagnostics) = fetch_models_resolving_protocol(
            &shared_provider_probe_profile(&profile).expect("probe profile builds"),
            Some("relay-key"),
        )
        .expect("a Provider that names no protocol should still be able to list its models");

        assert!(models.contains(&"relay-model".to_string()));
        assert!(
            requested
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("the endpoint should have been asked")
                .ends_with("HTTP/1.1"),
            "the first candidate is the Chat Completions surface"
        );
        assert_eq!(
            diagnostics
                .iter()
                .find(|diagnostic| diagnostic.key == "wireProtocolId")
                .map(|diagnostic| diagnostic.value.as_str()),
            Some(vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS)
        );
    }

    /// A record that names its protocol never pays for the walk: one request,
    /// and the declared endpoint is the one asked.
    #[test]
    fn a_declared_shared_provider_asks_only_the_declared_protocol() {
        let (base_url, requested) = spawn_shared_provider_server();
        let mut profile = shared_profile_with_endpoint(&base_url);
        profile.endpoints[0].wire_protocol_id =
            Some(vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string());

        let (models, diagnostics) = fetch_models_resolving_protocol(
            &shared_provider_probe_profile(&profile).expect("probe profile builds"),
            Some("relay-key"),
        )
        .expect("declared fetch");
        assert!(models.contains(&"relay-model".to_string()));
        let line = requested
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the endpoint should have been asked");
        assert!(
            line.contains("/v1/models ") || line.contains(" /models "),
            "the declared protocol's own list route is used: {line}"
        );
        assert_eq!(
            diagnostics
                .iter()
                .find(|diagnostic| diagnostic.key == "wireProtocolId")
                .map(|diagnostic| diagnostic.value.as_str()),
            Some(vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES)
        );
    }

    /// The probe carries the endpoint's protocol into the v1 shape the fetch
    /// path reads, so a declared record does not look protocol-less there.
    #[test]
    fn the_probe_pins_the_protocol_the_endpoint_declares() {
        let mut profile = shared_profile_with_endpoint("https://relay.example.invalid/v1");
        profile.endpoints[0].wire_protocol_id =
            Some(vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string());
        let probe = shared_provider_probe_profile(&profile).expect("probe profile builds");
        assert_eq!(
            effective_profile_wire_api(&probe).unwrap(),
            Some(vibex_core::ProviderModelWireApi::OpenaiResponses)
        );
    }

    /// The real entry point, on a persisted record: a shared Provider with a
    /// Key, one address, and no declared protocol fetches its list instead of
    /// refusing with `agent_model_provider_protocol_missing`.
    #[test]
    fn a_persisted_shared_provider_without_a_protocol_fetches_its_models() {
        let (base_url, _requested) = spawn_shared_provider_server();
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let created = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Undeclared relay".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: base_url,
                    wire_protocol_id: None,
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: Vec::new(),
                default_model_id: None,
                headers: Vec::new(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();
        service
            .add_model_provider_credential(vibex_core::AddModelProviderCredentialRequest {
                model_provider_profile_id: created.id.clone(),
                display_name: None,
                value: "sk-relay-key".to_string(),
            })
            .unwrap();

        let response = service
            .fetch_model_provider_profile_models(vibex_core::ModelProviderFetchModelsRequest {
                model_provider_profile_id: created.id,
            })
            .expect("a saved shared Provider without a protocol still lists its models");
        assert_eq!(
            response
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["relay-model", "second-model"]
        );
        assert!(
            response
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "wireProtocolId"),
            "the response says which protocol answered"
        );
    }

    /// A Provider created from a local preset stores no credential. Its saved
    /// "Fetch models" must ask without one instead of reporting a missing key.
    #[test]
    fn a_persisted_keyless_shared_provider_fetches_its_models() {
        let (base_url, _requested) = spawn_shared_provider_server();
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let created = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Local models".to_string(),
                vendor_hint: Some("lmstudio".to_string()),
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: base_url,
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: Vec::new(),
                default_model_id: None,
                headers: Vec::new(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();

        let response = service
            .fetch_model_provider_profile_models(vibex_core::ModelProviderFetchModelsRequest {
                model_provider_profile_id: created.id,
            })
            .expect("a saved keyless Provider should still list its models");
        assert_eq!(
            response
                .models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["relay-model", "second-model"]
        );
    }

    /// A host that never answered cannot answer the next protocol either, so
    /// the walk ends on a transport failure instead of retrying four times.
    #[test]
    fn an_unreachable_host_ends_the_protocol_walk() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let profile = shared_profile_with_endpoint(&format!("http://{address}"));

        let error = fetch_models_resolving_protocol(
            &shared_provider_probe_profile(&profile).expect("probe profile builds"),
            Some("relay-key"),
        )
        .expect_err("a host with nothing listening cannot list models");
        assert_eq!(
            error.code, "agent_model_provider_model_fetch_transport_failed",
            "the failure names the transport, not the protocol"
        );
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "attemptedWireProtocols"),
            "the error says which protocols were tried"
        );
    }

    /// A relay that only speaks Anthropic answers the bearer request with
    /// `401`, which is still worth walking past: the protocols do not share
    /// an auth header, so the next one can succeed where this one was refused.
    #[test]
    fn an_unauthorized_answer_does_not_end_the_protocol_walk() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                while request
                    .windows(4)
                    .position(|part| part == b"\r\n\r\n")
                    .is_none()
                {
                    let bytes_read = stream.read(&mut buffer).unwrap_or(0);
                    if bytes_read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..bytes_read]);
                }
                let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                sender.send(text.contains("x-api-key")).ok();
                let (status, body) = if text.contains("x-api-key") {
                    ("200 OK", r#"{"data":[{"id":"claude-relay"}]}"#)
                } else {
                    ("401 Unauthorized", r#"{"error":"wrong auth header"}"#)
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
            }
        });
        let profile = shared_profile_with_endpoint(&format!("http://{address}"));

        let (models, diagnostics) = fetch_models_resolving_protocol(
            &shared_provider_probe_profile(&profile).expect("probe profile builds"),
            Some("relay-key"),
        )
        .expect("the walk should reach the protocol whose auth header is accepted");
        assert_eq!(models, vec!["claude-relay".to_string()]);
        assert_eq!(
            diagnostics
                .iter()
                .find(|diagnostic| diagnostic.key == "wireProtocolId")
                .map(|diagnostic| diagnostic.value.as_str()),
            Some(vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES)
        );
        assert!(
            receiver.try_iter().any(|accepted| accepted),
            "the Anthropic request is the one the endpoint accepted"
        );
    }

    #[test]
    fn binding_multi_protocol_shared_provider_to_opencode_honors_per_model_wire_api() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let created = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Magpie".to_string(),
                vendor_hint: None,
                endpoints: vec![
                    vibex_core::ModelProviderEndpoint {
                        id: "openai".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "http://127.0.0.1:3425/v1".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
                        ),
                    },
                    vibex_core::ModelProviderEndpoint {
                        id: "google".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "http://127.0.0.1:3425/v1beta".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI.to_string(),
                        ),
                    },
                ],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![
                    vibex_core::ModelProviderCatalogEntry {
                        id: "gpt-5".to_string(),
                        display_name: None,
                        enabled: true,
                        metadata: vec![vibex_core::ProviderBindingMetadata {
                            key: "wireApi".to_string(),
                            value: vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
                        }],
                        capabilities: Default::default(),
                    },
                    vibex_core::ModelProviderCatalogEntry {
                        id: "remote-magpie/agentrouter-gemini/gemini-4-neon".to_string(),
                        display_name: None,
                        enabled: true,
                        metadata: vec![vibex_core::ProviderBindingMetadata {
                            key: "wireApi".to_string(),
                            value: vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI.to_string(),
                        }],
                        capabilities: Default::default(),
                    },
                ],
                default_model_id: Some(
                    "remote-magpie/agentrouter-gemini/gemini-4-neon".to_string(),
                ),
                headers: Vec::new(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();

        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: ProviderProfileId::new(),
                model_provider_profile_id: Some(created.id),
                agent_id: vibex_core::AgentId::parse("opencode").unwrap(),
                make_default: false,
            })
            .unwrap();

        let gpt = bound
            .configured_models
            .iter()
            .find(|model| model.id == "gpt-5")
            .unwrap();
        let gemini = bound
            .configured_models
            .iter()
            .find(|model| model.id == "remote-magpie/agentrouter-gemini/gemini-4-neon")
            .unwrap();
        assert_eq!(
            gpt.wire_api,
            Some(vibex_core::ProviderModelWireApi::OpenaiResponses)
        );
        assert_eq!(
            gemini.wire_api,
            Some(vibex_core::ProviderModelWireApi::GoogleGenerativeAi)
        );
    }

    #[test]
    fn reconcile_agent_acp_runtime_preserves_custom_command_and_honors_program_preference() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let service = ProviderConfigService::new(&db_path);
        let agent_id = AgentId::parse("opencode").unwrap();

        let custom_bin = dir.path().join("my-custom-opencode");
        std::fs::write(&custom_bin, b"#!/bin/sh\n").unwrap();
        let managed_root = dir.path().join("managed/agents/opencode/1.0.0");
        std::fs::create_dir_all(&managed_root).unwrap();
        let managed_bin = managed_root.join("opencode");
        std::fs::write(&managed_bin, b"#!/bin/sh\n").unwrap();

        // Install a managed copy in DB.
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: agent_id.clone(),
                    registry_agent_id: "opencode".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Binary),
                        installed_version: Some("1.0.0".to_string()),
                        available_version: Some("1.0.0".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(vibex_core::unix_timestamp_ms()),
                        progress: None,
                    },
                    command: Some(AgentCommandConfig {
                        command: managed_bin.to_string_lossy().into_owned(),
                        args: vec!["acp".to_string()],
                    }),
                    install_root: Some(managed_root.to_string_lossy().into_owned()),
                    updated_at_ms: vibex_core::unix_timestamp_ms(),
                },
            )
            .unwrap();
        }

        // Setting an explicit custom command switches preference to CustomCommand and is preserved.
        let snapshot = service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: Some(AgentCommandConfig {
                    command: custom_bin.to_string_lossy().into_owned(),
                    args: vec!["--custom".to_string()],
                }),
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::CustomCommand),
            })
            .unwrap();
        assert_eq!(
            snapshot.program_preference,
            vibex_core::AgentProgramPreference::CustomCommand
        );
        let custom_runtime = service.get_agent_acp_runtime_config(&agent_id).unwrap();
        assert_eq!(custom_runtime.command, custom_bin.to_string_lossy());
        assert_eq!(custom_runtime.args, vec!["--custom".to_string()]);

        // Switching to PreferManaged switches runtime to managed copy.
        let managed_snapshot = service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: None,
                enabled: None,
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::PreferManaged),
            })
            .unwrap();
        assert_eq!(
            managed_snapshot.program_preference,
            vibex_core::AgentProgramPreference::PreferManaged
        );
        assert!(matches!(
            managed_snapshot.resolved_origin,
            Some(vibex_core::ResolvedAgentProgramOrigin::ManagedCopy { .. })
        ));
        let managed_runtime = service.get_agent_acp_runtime_config(&agent_id).unwrap();
        assert_eq!(managed_runtime.command, managed_bin.to_string_lossy());
        assert_eq!(managed_runtime.args, vec!["acp".to_string()]);
    }

    #[test]
    fn scan_local_builtin_agent_candidates_discovers_unadded_and_skips_removed_or_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let service = ProviderConfigService::new(db_path);
        let claude = AgentId::parse("claude").unwrap();
        let codex = AgentId::parse("codex").unwrap();
        let gemini = AgentId::parse("gemini").unwrap();

        let resolver = |name: &str| match name {
            "claude" => Some("/opt/homebrew/bin/claude".to_string()),
            "codex" => Some("/opt/homebrew/bin/codex".to_string()),
            "gemini" => Some("/opt/homebrew/bin/gemini".to_string()),
            _ => None,
        };

        // Fresh DB: all 3 detected as eligible_for_auto_add without mutating DB.
        let initial = service
            .scan_local_builtin_agent_candidates_with_resolver(resolver)
            .unwrap();
        let found_ids: HashSet<&str> = initial.iter().map(|c| c.agent_id.as_str()).collect();
        assert!(found_ids.contains("claude"));
        assert!(found_ids.contains("codex"));
        assert!(found_ids.contains("gemini"));
        assert!(
            initial
                .iter()
                .all(|c| !c.already_added && c.eligible_for_auto_add)
        );

        // Auto-register claude -> added + enabled + PreferUser.
        let registered = service
            .auto_register_discovered_builtin_agent(&claude)
            .unwrap()
            .expect("unadded builtin agent should auto-register");
        assert!(registered.added);
        assert!(registered.enabled);
        assert_eq!(
            registered.program_preference,
            AgentProgramPreference::PreferUser
        );

        // Second auto-register is a no-op.
        assert!(
            service
                .auto_register_discovered_builtin_agent(&claude)
                .unwrap()
                .is_none()
        );

        // User explicitly removes codex (added = false -> deleted_at_ms set).
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex.clone(),
                added: Some(false),
                enabled: None,
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        // User adds and explicitly disables gemini.
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: gemini.clone(),
                added: Some(true),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();

        let rescanned = service
            .scan_local_builtin_agent_candidates_with_resolver(resolver)
            .unwrap();
        assert!(
            rescanned
                .iter()
                .any(|c| c.agent_id == claude && c.already_added && !c.eligible_for_auto_add)
        );
        assert!(
            !rescanned.iter().any(|c| c.agent_id == codex),
            "removed agent must not appear as auto-add candidate"
        );
        assert!(
            !rescanned.iter().any(|c| c.agent_id == gemini),
            "disabled agent must not appear as auto-add candidate"
        );
        assert!(
            service
                .auto_register_discovered_builtin_agent(&codex)
                .unwrap()
                .is_none(),
            "auto_register must never resurrect a removed agent"
        );
        assert!(
            service
                .auto_register_discovered_builtin_agent(&gemini)
                .unwrap()
                .is_none(),
            "auto_register must never re-enable a disabled agent"
        );
    }

    #[test]
    fn live_managed_install_progress_is_shared_across_clones_and_overlaid_on_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let writer = ProviderConfigService::new(&db_path);
        let reader = writer.clone();
        let omp = AgentId::parse("omp").unwrap();

        let started_at_ms = unix_timestamp_ms() - 4_000;
        let progress = AgentManagedInstallProgress {
            stage: vibex_core::AgentManagedInstallStage::DownloadingPackage,
            activity: Some(vibex_core::AgentManagedInstallActivity::DownloadingPackage),
            percent: Some(38),
            downloaded_bytes: Some(19 * 1024 * 1024),
            total_bytes: Some(50 * 1024 * 1024),
            started_at_ms,
            updated_at_ms: started_at_ms + 4_000,
        };
        writer.set_managed_install_progress(&omp, progress.clone());

        let agents = reader
            .list_agents_cached(AgentListRequest {
                include_disabled: true,
            })
            .unwrap()
            .agents;
        let entry = agents
            .iter()
            .find(|agent| agent.id == omp)
            .expect("omp should appear in cached agent list");
        assert_eq!(
            entry.managed_install.status,
            AgentManagedInstallStatus::Installing
        );
        assert_eq!(entry.managed_install.progress, Some(progress));

        writer.clear_managed_install_progress(&omp);
        assert!(reader.managed_install_progress(&omp).is_none());
        let cleared = reader
            .list_agents_cached(AgentListRequest {
                include_disabled: true,
            })
            .unwrap()
            .agents;
        let entry = cleared
            .iter()
            .find(|agent| agent.id == omp)
            .expect("omp should still appear after clearing progress");
        assert!(entry.managed_install.progress.is_none());
    }

    #[test]
    fn managed_install_progress_recovers_from_poisoned_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let omp = AgentId::parse("omp").unwrap();

        let poison_target = Arc::clone(&service.managed_install_progress);
        let _ = std::thread::spawn(move || {
            let _guard = poison_target.lock().unwrap();
            panic!("intentional managed_install_progress poison");
        })
        .join();
        assert!(service.managed_install_progress.is_poisoned());

        let started_at_ms = unix_timestamp_ms();
        let progress = AgentManagedInstallProgress {
            stage: vibex_core::AgentManagedInstallStage::DownloadingPackage,
            activity: Some(vibex_core::AgentManagedInstallActivity::DownloadingPackage),
            percent: Some(50),
            downloaded_bytes: Some(10),
            total_bytes: Some(20),
            started_at_ms,
            updated_at_ms: started_at_ms,
        };
        service.set_managed_install_progress(&omp, progress.clone());
        assert_eq!(
            service.managed_install_progress(&omp),
            Some(progress.clone())
        );
        assert_eq!(
            service.all_managed_install_progress().get(&omp),
            Some(&progress)
        );
        service.clear_managed_install_progress(&omp);
        assert!(service.managed_install_progress(&omp).is_none());
        assert!(service.all_managed_install_progress().is_empty());
    }

    #[cfg(unix)]
    fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let path = dir.join(name);
        fs::write(&path, body).expect("write test script");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod test script");
        path
    }

    #[cfg(unix)]
    #[test]
    fn probe_cli_version_drains_large_output_without_pipe_deadlock() {
        let dir = tempdir().unwrap();
        let trailing_version_script = write_executable_script(
            dir.path(),
            "large-banner-then-version.sh",
            "#!/bin/sh\n\
             line='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'\n\
             i=0\n\
             while [ \"$i\" -lt 1400 ]; do\n\
               printf '%s\\n' \"$line\"\n\
               printf '%s\\n' \"$line\" >&2\n\
               i=$((i + 1))\n\
             done\n\
             printf 'fake-cli 1.2.3\\n'\n",
        );

        let started = Instant::now();
        let version =
            probe_cli_version(&trailing_version_script).expect("large banner probe should succeed");
        assert_eq!(version, "1.2.3");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "probe must not block on full stdout/stderr pipe buffers"
        );

        let leading_version_script = write_executable_script(
            dir.path(),
            "version-then-large-noise.sh",
            "#!/bin/sh\n\
             printf 'fake-cli 4.5.6\\n'\n\
             line='bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'\n\
             i=0\n\
             while [ \"$i\" -lt 1400 ]; do\n\
               printf '%s\\n' \"$line\"\n\
               i=$((i + 1))\n\
             done\n",
        );

        let started = Instant::now();
        let version = probe_cli_version(&leading_version_script)
            .expect("leading version followed by large output should succeed");
        assert_eq!(version, "4.5.6");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn probe_cli_version_kills_and_reaps_process_group_on_timeout() {
        let dir = tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let script = write_executable_script(
            dir.path(),
            "hang-with-grandchild.sh",
            &format!(
                "#!/bin/sh\n\
                 sleep 30 &\n\
                 printf '%s' \"$!\" > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\n\
                 wait\n",
                pid = pid_file.display()
            ),
        );

        let started = Instant::now();
        let err = probe_cli_version(&script).expect_err("hanging CLI probe must time out");
        assert_eq!(err, "agent_version_probe_timeout");
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "timeout probe must return promptly after killing the process group"
        );

        let grandchild_pid = fs::read_to_string(&pid_file)
            .expect("grandchild pid should be recorded before timeout")
            .trim()
            .to_string();
        assert!(!grandchild_pid.is_empty());

        let reap_deadline = Instant::now() + Duration::from_secs(2);
        let mut grandchild_dead = false;
        while Instant::now() < reap_deadline {
            let status = Command::new("kill")
                .args(["-0", &grandchild_pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run kill -0");
            if !status.success() {
                grandchild_dead = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            grandchild_dead,
            "background sleep grandchild {grandchild_pid} survived process-group timeout kill"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as an isolated subprocess by probe_cli_version AppImage sanitization tests"]
    fn probe_cli_version_appimage_sanitization_helper() {
        let Some(mode) = env::var_os("VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_TEST") else {
            return;
        };
        let script = PathBuf::from(
            env::var_os("VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_SCRIPT")
                .expect("VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_SCRIPT"),
        );
        let command = build_cli_version_probe_command(&script);
        let envs = command.get_envs().collect::<BTreeMap<_, _>>();
        assert_eq!(
            envs.get(std::ffi::OsStr::new("APPIMAGE")),
            Some(&None),
            "APPIMAGE must be removed"
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("APPDIR")),
            Some(&None),
            "APPDIR must be removed"
        );
        if mode == "with-appdir" {
            assert_eq!(
                envs.get(std::ffi::OsStr::new("LD_LIBRARY_PATH")),
                Some(&Some(std::ffi::OsStr::new("/usr/lib"))),
                "mount-local LD_LIBRARY_PATH must be stripped while preserving host paths"
            );
            assert_eq!(
                envs.get(std::ffi::OsStr::new("PYTHONHOME")),
                Some(&None),
                "mount-local PYTHONHOME must be removed"
            );
            assert_eq!(
                probe_cli_version(&script).expect("probe with appdir"),
                "2.3.4"
            );
        } else if mode == "appimage-only" {
            assert_eq!(
                envs.get(std::ffi::OsStr::new("LD_LIBRARY_PATH")),
                Some(&None),
                "LD_LIBRARY_PATH must be removed when APPIMAGE is set without APPDIR"
            );
            assert_eq!(
                probe_cli_version(&script).expect("probe appimage-only"),
                "3.4.5"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn probe_cli_version_sanitizes_appimage_environment() {
        let dir = tempdir().unwrap();
        let with_appdir_script = write_executable_script(
            dir.path(),
            "check-appimage-with-appdir.sh",
            "#!/bin/sh\n\
             if [ -n \"${APPIMAGE:-}\" ] || [ -n \"${APPDIR:-}\" ]; then\n\
               echo 'leaked APPIMAGE/APPDIR' >&2\n\
               exit 1\n\
             fi\n\
             case \"${LD_LIBRARY_PATH:-}\" in\n\
               */opt/vibex-test-mount*) echo 'leaked mount LD_LIBRARY_PATH' >&2; exit 1 ;;\n\
             esac\n\
             if [ -n \"${PYTHONHOME:-}\" ]; then\n\
               echo 'leaked PYTHONHOME' >&2\n\
               exit 1\n\
             fi\n\
             printf 'fake-cli 2.3.4\\n'\n",
        );
        let output = Command::new(env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "shared_provider_probe_tests::probe_cli_version_appimage_sanitization_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_TEST", "with-appdir")
            .env(
                "VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_SCRIPT",
                &with_appdir_script,
            )
            .env("APPDIR", "/opt/vibex-test-mount")
            .env("APPIMAGE", "/opt/vibex-test.AppImage")
            .env("LD_LIBRARY_PATH", "/opt/vibex-test-mount/usr/lib:/usr/lib")
            .env("PYTHONHOME", "/opt/vibex-test-mount/usr")
            .output()
            .expect("run with-appdir sanitization helper");
        assert!(
            output.status.success(),
            "with-appdir helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let appimage_only_script = write_executable_script(
            dir.path(),
            "check-appimage-only.sh",
            "#!/bin/sh\n\
             if [ -n \"${APPIMAGE:-}\" ] || [ -n \"${APPDIR:-}\" ] || [ -n \"${LD_LIBRARY_PATH:-}\" ]; then\n\
               echo 'leaked AppImage vars' >&2\n\
               exit 1\n\
             fi\n\
             printf 'fake-cli 3.4.5\\n'\n",
        );
        let output = Command::new(env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "shared_provider_probe_tests::probe_cli_version_appimage_sanitization_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_TEST", "appimage-only")
            .env(
                "VIBEX_CONFIG_SWITCH_APPIMAGE_PROBE_SCRIPT",
                &appimage_only_script,
            )
            .env_remove("APPDIR")
            .env("APPIMAGE", "/opt/vibex-test.AppImage")
            .env("LD_LIBRARY_PATH", "/opt/vibex-test-mount/usr/lib")
            .output()
            .expect("run appimage-only sanitization helper");
        assert!(
            output.status.success(),
            "appimage-only helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn fetch_models_from_endpoints_rejects_oversized_2xx_response_bodies() {
        // 1. Upfront Content-Length rejection (> 16 MiB)
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let oversized_len = MAX_PROVIDER_MODEL_LIST_RESPONSE_BYTES + 1;
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut req = [0u8; 2048];
            let _ = stream.read(&mut req);
            let header = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {oversized_len}\r\nconnection: close\r\n\r\n"
            );
            let _ = std::io::Write::write_all(&mut stream, header.as_bytes());
        });

        let client = provider_probe_http_client().expect("pooled provider probe client");
        let err =
            fetch_models_from_endpoints(&client, &[format!("http://{address}/models")], |r| r)
                .expect_err("2xx response advertising >16 MiB must be rejected");
        assert_eq!(err.code, "agent_model_provider_model_fetch_body_failed");
        let _ = server.join();

        // 2. Streaming body without Content-Length exceeding max_bytes
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut req = [0u8; 2048];
            let _ = stream.read(&mut req);
            let header =
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n";
            let _ = std::io::Write::write_all(&mut stream, header.as_bytes());
            let chunk = vec![b'a'; 64 * 1024];
            for _ in 0..((MAX_PROVIDER_MODEL_LIST_RESPONSE_BYTES / chunk.len()) + 2) {
                if std::io::Write::write_all(&mut stream, &chunk).is_err() {
                    break;
                }
            }
        });

        let err =
            fetch_models_from_endpoints(&client, &[format!("http://{address}/models")], |r| r)
                .expect_err(
                    "streaming 2xx response >16 MiB without Content-Length must be rejected",
                );
        assert_eq!(err.code, "agent_model_provider_model_fetch_body_failed");
        let _ = server.join();
    }

    #[test]
    fn provider_probe_bounds_non_2xx_diagnostic_error_bodies() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let large_body = format!(
                "{}{}",
                "E".repeat(MAX_PROVIDER_PROBE_ERROR_BODY_BYTES),
                "TAIL"
            );
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut req = [0u8; 2048];
                let _ = stream.read(&mut req);
                let header = format!(
                    "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    large_body.len()
                );
                let _ = std::io::Write::write_all(&mut stream, header.as_bytes());
                let _ = std::io::Write::write_all(&mut stream, large_body.as_bytes());
            }
        });

        let client = provider_probe_http_client().expect("pooled provider probe client");
        let endpoint = format!("http://{address}/v1/models");

        // Direct bounded helper truncates strictly at 64 KiB.
        let resp = client.get(&endpoint).send().expect("500 response");
        let bounded = read_bounded_provider_error_body(resp, MAX_PROVIDER_PROBE_ERROR_BODY_BYTES);
        assert_eq!(bounded.len(), MAX_PROVIDER_PROBE_ERROR_BODY_BYTES);
        assert!(!bounded.contains("TAIL"));

        let fetch_err =
            fetch_models_from_endpoints(&client, std::slice::from_ref(&endpoint), |r| r)
                .expect_err("500 must fail model fetch");
        assert_eq!(
            fetch_err.code,
            "agent_model_provider_model_fetch_http_failed"
        );

        let get_outcome =
            probe_get_json(&client, std::slice::from_ref(&endpoint), |r| r, "ok", "ok")
                .expect("probe_get_json returns outcome");
        assert!(!get_outcome.passed);
        assert_eq!(get_outcome.code, "agent_model_provider_api_request_failed");

        let post_outcome = probe_post_json(
            &client,
            &[endpoint],
            serde_json::json!({"ping": true}),
            |r| r,
            "ok",
            "ok",
        )
        .expect("probe_post_json returns outcome");
        assert!(!post_outcome.passed);
        assert_eq!(post_outcome.code, "agent_model_provider_api_request_failed");
        let _ = server.join();
    }

    #[test]
    fn probe_model_provider_endpoints_reuses_client_and_preserves_invalid_proxy_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut req = [0u8; 2048];
                let _ = stream.read(&mut req);
                let resp = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";
                let _ = std::io::Write::write_all(&mut stream, resp.as_bytes());
            }
        });

        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let created = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Multi-endpoint".to_string(),
                vendor_hint: None,
                endpoints: vec![
                    vibex_core::ModelProviderEndpoint {
                        id: "ep1".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: format!("http://{address}/one"),
                        wire_protocol_id: None,
                    },
                    vibex_core::ModelProviderEndpoint {
                        id: "ep2".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: format!("http://{address}/two"),
                        wire_protocol_id: None,
                    },
                ],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: Vec::new(),
                default_model_id: None,
                headers: Vec::new(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();
        let with_cred = service
            .add_model_provider_credential(vibex_core::AddModelProviderCredentialRequest {
                model_provider_profile_id: created.id.clone(),
                display_name: None,
                value: "sk-test".to_string(),
            })
            .unwrap();
        let credential_id = with_cred.credentials[0].id.clone();

        // Valid no-proxy probe hits both endpoints using the pooled client.
        let ok_resp = service
            .probe_model_provider_endpoints(vibex_core::ModelProviderEndpointProbeRequest {
                model_provider_profile_id: created.id.clone(),
                credential_id: credential_id.clone(),
            })
            .expect("probe endpoints without proxy");
        assert_eq!(ok_resp.probes.len(), 2);
        assert!(
            ok_resp
                .probes
                .iter()
                .all(|probe| probe.status == AgentModelProviderTestStatus::Pass
                    && probe.message == "HTTP 200"
                    && probe.latency_ms.is_some())
        );
        let _ = server.join();

        // Invalid per-Key proxy URL fails every endpoint with latency_ms: None and exact message.
        let mut updated = service
            .list_model_provider_profiles()
            .unwrap()
            .into_iter()
            .find(|p| p.id == created.id)
            .unwrap();
        let expected_revision = updated.revision;
        updated.credentials[0].proxy_url = Some("://not-a-valid-proxy".to_string());
        service
            .update_model_provider_profile(vibex_core::ModelProviderProfileUpdateRequest {
                profile: updated,
                expected_revision,
            })
            .unwrap();

        let bad_proxy_resp = service
            .probe_model_provider_endpoints(vibex_core::ModelProviderEndpointProbeRequest {
                model_provider_profile_id: created.id,
                credential_id,
            })
            .expect("probe endpoints with invalid proxy");
        assert_eq!(bad_proxy_resp.probes.len(), 2);
        assert!(bad_proxy_resp.probes.iter().all(|probe| {
            probe.status == AgentModelProviderTestStatus::Fail
                && probe.latency_ms.is_none()
                && probe.message == "the per-Key proxy URL is not usable"
        }));
    }

    #[test]
    fn discover_mcp_sources_skips_oversized_and_directories_while_allowing_dotfile_symlinks() {
        let dir = tempdir().unwrap();

        // Direct bounded reader behavior: rejects directories and >4 MiB files, allows valid symlinks.
        let sub_dir = dir.path().join("as-dir");
        fs::create_dir(&sub_dir).unwrap();
        assert_eq!(
            read_bounded_mcp_config_utf8(&sub_dir, MAX_MCP_DISCOVERY_CONFIG_BYTES),
            None
        );

        let oversized_path = dir.path().join("oversized.toml");
        let oversized_file = fs::File::create(&oversized_path).unwrap();
        oversized_file
            .set_len((MAX_MCP_DISCOVERY_CONFIG_BYTES as u64) + 1)
            .unwrap();
        drop(oversized_file);
        assert_eq!(
            read_bounded_mcp_config_utf8(&oversized_path, MAX_MCP_DISCOVERY_CONFIG_BYTES),
            None
        );

        let valid_target = dir.path().join("real-config.toml");
        let native_config = r#"
[mcp_servers.symlinked]
command = "mcp-symlinked"
args = ["--ok"]
"#;
        fs::write(&valid_target, native_config).unwrap();
        assert_eq!(
            read_bounded_mcp_config_utf8(&valid_target, MAX_MCP_DISCOVERY_CONFIG_BYTES).as_deref(),
            Some(native_config)
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let dotfile_link = dir.path().join("linked-config.toml");
            symlink(&valid_target, &dotfile_link).unwrap();
            assert_eq!(
                read_bounded_mcp_config_utf8(&dotfile_link, MAX_MCP_DISCOVERY_CONFIG_BYTES)
                    .as_deref(),
                Some(native_config)
            );
        }

        // End-to-end discover_mcp_sources_for_agent with an oversized config.toml records
        // mcpSourceUnreadable and yields no discovery for that oversized path.
        let codex_oversized_home = dir.path().join("codex-oversized");
        fs::create_dir_all(&codex_oversized_home).unwrap();
        let huge_codex_cfg = codex_oversized_home.join("config.toml");
        let huge_f = fs::File::create(&huge_codex_cfg).unwrap();
        huge_f
            .set_len((MAX_MCP_DISCOVERY_CONFIG_BYTES as u64) + 1)
            .unwrap();
        drop(huge_f);

        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let codex_agent = AgentId::parse("codex").unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": codex_oversized_home })),
                program_preference: None,
            })
            .unwrap();

        let response = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: Some(codex_agent.clone()),
            })
            .unwrap();
        let huge_path_str = huge_codex_cfg.to_string_lossy().to_string();
        assert!(
            response
                .discoveries
                .iter()
                .all(|d| d.source_path != huge_path_str),
            "oversized MCP config must not produce discoveries"
        );
        assert!(
            response
                .diagnostics
                .iter()
                .any(|diag| diag.key == "mcpSourceUnreadable" && diag.value == huge_path_str),
            "oversized MCP config should report mcpSourceUnreadable, got: {:?}",
            response.diagnostics
        );

        // End-to-end with a directory at config.toml skips cleanly without panicking.
        let codex_dir_home = dir.path().join("codex-dir");
        fs::create_dir_all(codex_dir_home.join("config.toml")).unwrap();
        service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: codex_agent.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: Some(serde_json::json!({ "mcpConfigDir": codex_dir_home })),
                program_preference: None,
            })
            .unwrap();
        let dir_response = service
            .discover_mcp_sources(McpServerDiscoverRequest {
                source_agent_id: Some(codex_agent),
            })
            .unwrap();
        let dir_cfg_str = codex_dir_home
            .join("config.toml")
            .to_string_lossy()
            .to_string();
        assert!(
            dir_response
                .discoveries
                .iter()
                .all(|d| d.source_path != dir_cfg_str)
        );
    }

    #[test]
    fn provider_probe_http_client_redirect_policy_blocks_cross_origin_scheme_and_hop_limit() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        // Pure policy assertions for secret-bearing provider probes.
        let origin_https = reqwest::Url::parse("https://API.Example.com:443/v1/models").unwrap();
        let same_https = reqwest::Url::parse("https://api.example.com/v2/models").unwrap();
        assert!(
            provider_secret_probe_redirect_allowed(
                std::slice::from_ref(&origin_https),
                &same_https
            )
            .is_ok()
        );
        // 5 hops allowed, 6th refused.
        let five_hops = vec![origin_https.clone(); 5];
        assert!(provider_secret_probe_redirect_allowed(&five_hops, &same_https).is_ok());
        let six_hops = vec![origin_https.clone(); 6];
        assert!(provider_secret_probe_redirect_allowed(&six_hops, &same_https).is_err());

        for disallowed in [
            "http://api.example.com/v1/models",
            "https://api.example.com:8443/v1/models",
            "https://evil.example.com/v1/models",
            "ftp://api.example.com/v1/models",
            "file:///etc/passwd",
        ] {
            let target = reqwest::Url::parse(disallowed).unwrap();
            assert!(
                provider_secret_probe_redirect_allowed(
                    std::slice::from_ref(&origin_https),
                    &target
                )
                .is_err(),
                "secret probe policy must refuse redirect to {disallowed}"
            );
        }

        // Foreign server that must receive 0 hits on cross-origin redirect.
        let foreign_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        foreign_listener.set_nonblocking(true).unwrap();
        let foreign_addr = foreign_listener.local_addr().unwrap();
        let foreign_hits = Arc::new(AtomicUsize::new(0));
        let stop_foreign = Arc::new(AtomicBool::new(false));
        let foreign_hits_task = Arc::clone(&foreign_hits);
        let stop_foreign_task = Arc::clone(&stop_foreign);
        let foreign_thread = std::thread::spawn(move || {
            while !stop_foreign_task.load(Ordering::Acquire) {
                match foreign_listener.accept() {
                    Ok((mut stream, _)) => {
                        foreign_hits_task.fetch_add(1, Ordering::SeqCst);
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        let _ = std::io::Write::write_all(
                            &mut stream,
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                        );
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        // Origin server serving same-origin redirect, cross-origin redirect, scheme-change redirect,
        // 5-hop chain (succeeds), and 6-hop chain (fails).
        let origin_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        origin_listener.set_nonblocking(true).unwrap();
        let origin_addr = origin_listener.local_addr().unwrap();
        let stop_origin = Arc::new(AtomicBool::new(false));
        let stop_origin_task = Arc::clone(&stop_origin);
        let origin_thread = std::thread::spawn(move || {
            while !stop_origin_task.load(Ordering::Acquire) {
                match origin_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 2048];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let response = if path == "/a" {
                            "HTTP/1.1 302 Found\r\nlocation: /b\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                        } else if path == "/b" {
                            let body = r#"{"data":[{"id":"gpt-5"}]}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        } else if path == "/cross-origin" {
                            format!(
                                "HTTP/1.1 302 Found\r\nlocation: http://{foreign_addr}/steal\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            )
                        } else if path == "/scheme-change" {
                            format!(
                                "HTTP/1.1 302 Found\r\nlocation: https://{origin_addr}/b\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            )
                        } else if let Some(hop_str) = path.strip_prefix("/hop/") {
                            let hop: usize = hop_str.parse().unwrap_or(0);
                            if hop < 6 {
                                format!(
                                    "HTTP/1.1 302 Found\r\nlocation: /hop/{}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                                    hop + 1
                                )
                            } else {
                                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".to_string()
                            }
                        } else {
                            "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                        };
                        let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let client = provider_probe_http_client().expect("pooled provider probe client");

        // 1. Same-origin redirect succeeds.
        let same_origin_resp = client
            .get(format!("http://{origin_addr}/a"))
            .header("x-api-key", "sk-secret")
            .send()
            .expect("same-origin redirect should succeed");
        assert_eq!(same_origin_resp.status(), reqwest::StatusCode::OK);

        // 2. Cross-origin redirect is refused and never hits the foreign server.
        let cross_err = client
            .get(format!("http://{origin_addr}/cross-origin"))
            .header("x-api-key", "sk-secret")
            .header("x-goog-api-key", "goog-secret")
            .header("authorization", "Bearer secret-token")
            .send()
            .expect_err("cross-origin redirect must be refused");
        assert!(
            cross_err.is_redirect(),
            "expected redirect error, got: {cross_err}"
        );
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            foreign_hits.load(Ordering::SeqCst),
            0,
            "foreign redirect target must receive 0 hits"
        );

        // 3. Scheme-changing redirect is refused.
        let scheme_err = client
            .get(format!("http://{origin_addr}/scheme-change"))
            .header("x-api-key", "sk-secret")
            .send()
            .expect_err("scheme-changing redirect must be refused");
        assert!(
            scheme_err.is_redirect(),
            "expected redirect error for scheme change, got: {scheme_err}"
        );

        // 4. Exactly 5 hops (/hop/1 -> /hop/6) succeeds, while 6 hops (/hop/0 -> /hop/6) is refused.
        let five_hop_resp = client
            .get(format!("http://{origin_addr}/hop/1"))
            .send()
            .expect("5 same-origin redirect hops should succeed");
        assert_eq!(five_hop_resp.status(), reqwest::StatusCode::OK);

        let six_hop_err = client
            .get(format!("http://{origin_addr}/hop/0"))
            .send()
            .expect_err(">5 redirect hops must be refused");
        assert!(
            six_hop_err.is_redirect(),
            "expected redirect error for >5 hops, got: {six_hop_err}"
        );

        stop_origin.store(true, Ordering::Release);
        stop_foreign.store(true, Ordering::Release);
        let _ = origin_thread.join();
        let _ = foreign_thread.join();
    }

    #[test]
    fn provider_endpoint_probe_redirect_policy_blocks_ssrf_downgrades_and_excess_hops() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        // Pure policy assertions.
        let local_origin = reqwest::Url::parse("http://127.0.0.1:11434/a").unwrap();
        let local_same = reqwest::Url::parse("http://127.0.0.1:11434/b").unwrap();
        assert!(
            provider_endpoint_probe_redirect_allowed(
                std::slice::from_ref(&local_origin),
                &local_same
            )
            .is_ok()
        );

        let public_https = reqwest::Url::parse("https://api.example.com/v1").unwrap();
        let public_https_other = reqwest::Url::parse("https://api-v2.example.com/v1").unwrap();
        assert!(
            provider_endpoint_probe_redirect_allowed(
                std::slice::from_ref(&public_https),
                &public_https_other
            )
            .is_ok()
        );

        // HTTPS -> HTTP downgrade refused (same-origin and cross-origin).
        for downgraded in [
            "http://api.example.com/v1",
            "http://api-v2.example.com/v1",
            "http://169.254.169.254/latest/meta-data",
        ] {
            let target = reqwest::Url::parse(downgraded).unwrap();
            assert!(
                provider_endpoint_probe_redirect_allowed(
                    std::slice::from_ref(&public_https),
                    &target
                )
                .is_err(),
                "HTTPS->HTTP downgrade must be refused: {downgraded}"
            );
        }

        // Cross-origin local/private/SSRF hosts refused from both public and local origins.
        for ssrf_target in [
            "https://127.0.0.1/admin",
            "https://10.0.0.1/internal",
            "https://172.16.0.1/internal",
            "https://192.168.1.1/internal",
            "https://169.254.169.254/latest/meta-data",
            "https://100.64.0.1/cgnat",
            "https://198.18.0.1/bench",
            "https://0.0.0.1/zero",
            "https://224.0.0.1/multicast",
            "https://240.0.0.1/reserved",
            "https://255.255.255.255/broadcast",
            "https://[::1]/loopback",
            "https://[::]/unspecified",
            "https://[fc00::1]/ula",
            "https://[fe80::1]/link-local",
            "https://[ff02::1]/multicast",
            "https://[::ffff:169.254.169.254]/mapped-link-local",
            "https://[::ffff:127.0.0.1]/mapped-loopback",
            "https://localhost/admin",
            "https://api.localhost/admin",
            "https://host.local/v1",
            "https://metadata.google.internal/computeMetadata",
            "https://router.home.arpa/",
            "https://intranet/v1",
        ] {
            let target = reqwest::Url::parse(ssrf_target).unwrap();
            assert!(
                provider_endpoint_probe_redirect_allowed(
                    std::slice::from_ref(&public_https),
                    &target
                )
                .is_err(),
                "public->local/private redirect must be refused: {ssrf_target}"
            );
        }
        assert!(
            provider_endpoint_probe_redirect_allowed(
                std::slice::from_ref(&local_origin),
                &reqwest::Url::parse("http://127.0.0.1:9999/other").unwrap()
            )
            .is_err(),
            "cross-origin local->other-local-port redirect must be refused"
        );
        assert!(
            provider_endpoint_probe_redirect_allowed(
                std::slice::from_ref(&local_origin),
                &reqwest::Url::parse("http://169.254.169.254/latest/meta-data").unwrap()
            )
            .is_err()
        );
        assert!(
            provider_endpoint_probe_redirect_allowed(
                std::slice::from_ref(&local_origin),
                &reqwest::Url::parse("http://host.local/v1").unwrap()
            )
            .is_err()
        );
        assert!(
            provider_endpoint_probe_redirect_allowed(
                std::slice::from_ref(&public_https),
                &reqwest::Url::parse("file:///etc/passwd").unwrap()
            )
            .is_err()
        );

        // Hop limit: 5 allowed, 6 refused.
        let five = vec![public_https.clone(); 5];
        assert!(provider_endpoint_probe_redirect_allowed(&five, &public_https_other).is_ok());
        let six = vec![public_https.clone(); 6];
        assert!(provider_endpoint_probe_redirect_allowed(&six, &public_https_other).is_err());

        // Live test with shared_endpoint_probe_http_client().
        let foreign_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        foreign_listener.set_nonblocking(true).unwrap();
        let foreign_addr = foreign_listener.local_addr().unwrap();
        let foreign_hits = Arc::new(AtomicUsize::new(0));
        let stop_foreign = Arc::new(AtomicBool::new(false));
        let foreign_hits_task = Arc::clone(&foreign_hits);
        let stop_foreign_task = Arc::clone(&stop_foreign);
        let foreign_thread = std::thread::spawn(move || {
            while !stop_foreign_task.load(Ordering::Acquire) {
                match foreign_listener.accept() {
                    Ok((mut stream, _)) => {
                        foreign_hits_task.fetch_add(1, Ordering::SeqCst);
                        let mut buf = [0u8; 512];
                        let _ = stream.read(&mut buf);
                        let _ = std::io::Write::write_all(
                            &mut stream,
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                        );
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let origin_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        origin_listener.set_nonblocking(true).unwrap();
        let origin_addr = origin_listener.local_addr().unwrap();
        let stop_origin = Arc::new(AtomicBool::new(false));
        let stop_origin_task = Arc::clone(&stop_origin);
        let origin_thread = std::thread::spawn(move || {
            while !stop_origin_task.load(Ordering::Acquire) {
                match origin_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 2048];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let response = if path == "/a" {
                            "HTTP/1.1 302 Found\r\nlocation: /b\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                        } else if path == "/b" {
                            "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
                                .to_string()
                        } else if path == "/to-local-other" {
                            format!(
                                "HTTP/1.1 302 Found\r\nlocation: http://{foreign_addr}/secret\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            )
                        } else if path == "/to-imds" {
                            "HTTP/1.1 302 Found\r\nlocation: http://169.254.169.254/latest/meta-data\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                        } else if path == "/to-mdns" {
                            "HTTP/1.1 302 Found\r\nlocation: http://host.local/v1\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                        } else if let Some(hop_str) = path.strip_prefix("/hop/") {
                            let hop: usize = hop_str.parse().unwrap_or(0);
                            if hop < 6 {
                                format!(
                                    "HTTP/1.1 302 Found\r\nlocation: /hop/{}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                                    hop + 1
                                )
                            } else {
                                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".to_string()
                            }
                        } else {
                            "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                        };
                        let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let client =
            shared_endpoint_probe_http_client().expect("shared endpoint probe HTTP client");

        // Same-origin local redirect works.
        let ok = client
            .get(format!("http://{origin_addr}/a"))
            .send()
            .expect("same-origin local redirect should succeed");
        assert_eq!(ok.status(), reqwest::StatusCode::OK);

        // Cross-origin local/private redirects fail before connecting.
        for path in ["/to-local-other", "/to-imds", "/to-mdns"] {
            let err = client
                .get(format!("http://{origin_addr}{path}"))
                .send()
                .expect_err(&format!("redirect at {path} must be refused"));
            assert!(
                err.is_redirect(),
                "expected redirect error for {path}, got: {err}"
            );
        }
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            foreign_hits.load(Ordering::SeqCst),
            0,
            "cross-origin local target must receive 0 hits"
        );

        // >5 hops refused.
        let too_many = client
            .get(format!("http://{origin_addr}/hop/0"))
            .send()
            .expect_err(">5 redirect hops must be refused");
        assert!(too_many.is_redirect());

        stop_origin.store(true, Ordering::Release);
        stop_foreign.store(true, Ordering::Release);
        let _ = origin_thread.join();
        let _ = foreign_thread.join();
    }
}
